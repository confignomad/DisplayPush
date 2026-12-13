// Fonts for theme items: the app's standard one, those installed in Windows,
// and files the user adds.
//
// Added files are copied to %APPDATA%\DisplayPush\fonts. Fonts installed in
// Windows are read from where they are and never copied. A theme only holds a
// font's name, so exporting a theme never hands out someone else's font.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use egui::{FontData, FontDefinitions, FontFamily, FontId};
use ttf_parser::{name_id, Face};

use crate::settings;

/// Inside the app's data folder.
pub const FOLDER: &str = "fonts";
const MAX_FILE_BYTES: u64 = 30_000_000;

/// One font file. A family's regular and bold are separate files.
struct Style {
    family: String,
    bold: bool,
    data: Vec<u8>,
}

static LIBRARY: Mutex<Vec<Style>> = Mutex::new(Vec::new());
/// Goes up when the library changes, so each egui context knows to reload.
static CHANGES: AtomicU64 = AtomicU64::new(1);

fn library() -> MutexGuard<'static, Vec<Style>> {
    LIBRARY.lock().unwrap()
}

/// The family names that can be picked, in order.
pub fn families() -> Vec<String> {
    let mut names: Vec<String> = library().iter().map(|s| s.family.clone()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// Whether the family has regular and bold to choose between.
pub fn has_both(family: &str) -> bool {
    let library = library();
    let has = |bold| library.iter().any(|s| s.family == family && s.bold == bold);
    has(true) && has(false)
}

pub fn is_missing(family: &str) -> bool {
    !family.is_empty() && !library().iter().any(|s| s.family == family)
}

/// A font that's installed in Windows.
pub struct Installed {
    pub family: String,
    /// Its regular and bold files, or just one of them.
    pub files: Vec<PathBuf>,
}

/// The fonts installed in Windows, in order. Read once.
pub fn installed() -> &'static [Installed] {
    static LIST: LazyLock<Vec<Installed>> = LazyLock::new(|| {
        let mut list: Vec<Installed> = Vec::new();
        for (family, file) in installed_files() {
            match list.iter_mut().find(|i| i.family == family) {
                Some(found) => found.files.push(file),
                None => list.push(Installed { family, files: vec![file] }),
            }
        }
        list.sort_by_key(|i| i.family.to_lowercase());
        list
    });
    &LIST
}

#[cfg(windows)]
fn installed_files() -> Vec<(String, PathBuf)> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    let folder = PathBuf::from(windows).join("Fonts");
    let mut out = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let path = r"Software\Microsoft\Windows NT\CurrentVersion\Fonts";
        let Ok(key) = winreg::RegKey::predef(root).open_subkey(path) else { continue };
        for (name, _) in key.enum_values().flatten() {
            let Ok(file) = key.get_value::<String, _>(&name) else { continue };
            // Fonts installed for one user have a full path, which join keeps.
            let file = folder.join(file);
            let kind = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            // Some installers leave entries behind with a wrong file name.
            if matches!(kind.as_str(), "ttf" | "otf") && file.is_file() {
                out.push((family_of(&name), file));
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn installed_files() -> Vec<(String, PathBuf)> {
    Vec::new()
}

/// "Arial Bold Italic (TrueType)" is the bold one of "Arial Italic".
fn family_of(registered: &str) -> String {
    let name = registered.rsplit_once(" (").map_or(registered, |(name, _)| name);
    match name.strip_suffix(" Bold Italic") {
        Some(family) => format!("{family} Italic"),
        None => name.strip_suffix(" Bold").unwrap_or(name).into(),
    }
}

/// Loads any of `families` that are installed in Windows but not here yet.
/// They aren't copied, so this is needed on every start and import.
pub fn use_installed<'a>(families: impl Iterator<Item = &'a str>) {
    for family in families {
        if !is_missing(family) {
            continue;
        }
        for file in installed().iter().filter(|i| i.family == family).flat_map(|i| &i.files) {
            match read(file) {
                Ok(style) => keep(style),
                Err(e) => eprintln!("Skipped a font: {e}"),
            }
        }
    }
}

/// Loads everything added before. Damaged files are skipped.
pub fn load_added(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else { return };
    for path in files.flatten().map(|f| f.path()) {
        match read(&path) {
            Ok(style) => keep(style),
            Err(e) => eprintln!("Skipped a font: {e}"),
        }
    }
}

/// Adds a font file and returns its family name. It's copied into `folder`,
/// unless it's installed in Windows.
pub fn add(folder: &Path, path: &Path) -> Result<String, String> {
    let style = read(path)?;
    let family = style.family.clone();
    if is_installed(path) {
        keep(style);
        return Ok(family);
    }
    let safe: String =
        style.family.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let weight = if style.bold { "Bold" } else { "Regular" };
    let file = folder.join(format!("{} {weight}.ttf", safe.trim()));
    settings::write_file(&file, &style.data).map_err(|e| format!("Couldn't keep the font: {e}"))?;
    keep(style);
    Ok(family)
}

fn is_installed(path: &Path) -> bool {
    installed().iter().flat_map(|i| &i.files).any(|f| f.as_os_str().eq_ignore_ascii_case(path))
}

fn keep(style: Style) {
    let mut library = library();
    library.retain(|s| (&s.family, s.bold) != (&style.family, style.bold));
    library.push(style);
    CHANGES.fetch_add(1, Ordering::Relaxed);
}

fn read(path: &Path) -> Result<Style, String> {
    let shown = path.file_name().unwrap_or_default().to_string_lossy();
    let size = std::fs::metadata(path).map_err(|e| format!("Can't open {shown}: {e}"))?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{shown} is too big. Fonts can be up to 30 MB."));
    }
    let data = std::fs::read(path).map_err(|e| format!("Can't read {shown}: {e}"))?;
    let (family, bold) =
        describe(&data).ok_or_else(|| format!("{shown} isn't a font DisplayPush can use."))?;
    let family = if family.is_empty() {
        path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    } else {
        family
    };
    Ok(Style { family, bold, data })
}

/// The family name inside a TTF or OTF file, and whether it's the bold one.
fn describe(data: &[u8]) -> Option<(String, bool)> {
    let face = Face::parse(data, 0).ok()?;
    // Fonts made of pictures or with no letters would draw nothing.
    let digit = face.glyph_index('0')?;
    face.glyph_bounding_box(digit)?;
    // This name groups only regular, italic, bold and bold italic. Other
    // weights, such as "Barlow Light", have names of their own.
    let name = face
        .names()
        .into_iter()
        .filter(|n| n.name_id == name_id::FAMILY)
        .find_map(|n| n.to_string())
        .unwrap_or_default();
    let mut name = crate::panel::tidy(&name);
    if face.is_italic() && !name.is_empty() {
        name += " Italic";
    }
    Some((name, face.is_bold()))
}

fn key(family: &str, bold: bool) -> String {
    format!("{family}|{}", if bold { "bold" } else { "regular" })
}

/// Gives `ctx` the current fonts. New ones work from its next frame.
pub fn sync(ctx: &egui::Context) {
    let changes = CHANGES.load(Ordering::Relaxed);
    let id = egui::Id::new("font library");
    if ctx.data(|d| d.get_temp::<u64>(id)).unwrap_or(0) == changes {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, changes));
    let mut all = FontDefinitions::default();
    let standard = all.families[&FontFamily::Proportional].clone();
    for style in library().iter() {
        let key = key(&style.family, style.bold);
        all.font_data.insert(key.clone(), FontData { font: style.data.clone().into(), ..FontData::from_static(&[]) });
        // Characters the font doesn't have come from the standard one.
        let order = std::iter::once(key.clone()).chain(standard.iter().cloned()).collect();
        all.families.insert(FontFamily::Name(Arc::from(key)), order);
    }
    ctx.set_fonts(all);
}

/// The font to draw with: the other weight if this one isn't there, and the
/// standard font if the family isn't.
pub fn font_id(ctx: &egui::Context, family: &str, bold: bool, size: f32) -> FontId {
    if !family.is_empty() {
        // egui panics on a family it doesn't have, so check first.
        let ready = ctx.fonts(|f| f.families());
        for bold in [bold, !bold] {
            let name = FontFamily::Name(Arc::from(key(family, bold)));
            if ready.contains(&name) {
                return FontId::new(size, name);
            }
        }
    }
    FontId::proportional(size)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A real font to test with: the code font that comes with egui.
    pub fn sample() -> Vec<u8> {
        FontDefinitions::default().font_data["Hack"].font.to_vec()
    }

    #[test]
    fn added_fonts_are_kept_and_bad_files_refused() {
        let dir = std::env::temp_dir().join("displaypush-font-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("some font.ttf");
        std::fs::write(&file, sample()).unwrap();
        let kept = dir.join("fonts");
        assert_eq!(add(&kept, &file).unwrap(), "Hack");
        assert!(kept.join("Hack Regular.ttf").is_file());
        assert!(families().contains(&"Hack".into()) && !is_missing("Hack"));
        assert!(!has_both("Hack") && is_missing("Nope") && !is_missing(""));
        load_added(&kept); // again, as on the next start
        assert_eq!(families().iter().filter(|f| *f == "Hack").count(), 1);

        std::fs::write(&file, b"not a font").unwrap();
        assert!(add(&kept, &file).unwrap_err().contains("isn't a font"));
        let mut cut = sample();
        cut.truncate(2000);
        std::fs::write(&file, cut).unwrap();
        assert!(add(&kept, &file).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn installed_fonts_are_grouped_by_family() {
        assert_eq!(family_of("Arial (TrueType)"), "Arial");
        assert_eq!(family_of("Arial Bold (TrueType)"), "Arial");
        assert_eq!(family_of("Arial Bold Italic (TrueType)"), "Arial Italic");
        assert_eq!(family_of("Segoe UI Semibold (TrueType)"), "Segoe UI Semibold");
        #[cfg(windows)]
        {
            let arial = installed().iter().find(|i| i.family == "Arial").unwrap();
            assert_eq!(arial.files.len(), 2);
            assert!(installed().iter().flat_map(|i| &i.files).all(|f| f.is_file()));
            for file in &arial.files {
                assert_eq!(read(file).unwrap().family, "Arial");
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_fonts_are_used_without_a_copy() {
        let dir = std::env::temp_dir().join("displaypush-installed-font-test");
        let _ = std::fs::remove_dir_all(&dir);
        // Picked in the editor.
        let file = &installed().iter().find(|i| i.family == "Arial").unwrap().files[0];
        assert_eq!(add(&dir, file).unwrap(), "Arial");
        assert!(!is_missing("Arial"));
        // Needed by a saved or imported theme.
        assert!(is_missing("Verdana"));
        use_installed(["Verdana", "Nope", ""].into_iter());
        assert!(!is_missing("Verdana") && has_both("Verdana") && is_missing("Nope"));
        assert!(!dir.exists(), "nothing is copied");
    }

    #[test]
    fn unknown_fonts_draw_with_the_standard_one() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            assert_eq!(font_id(ctx, "Nope", true, 12.0), FontId::proportional(12.0));
        });
    }
}

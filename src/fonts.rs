// Fonts for theme items: the app's standard one, some that come with it, and
// files the user adds.
//
// Added files are copied to %APPDATA%\DisplayPush\fonts. A theme only holds a
// font's name, so exporting a theme never hands out someone else's font.

use std::borrow::Cow;
use std::path::Path;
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
    data: Cow<'static, [u8]>,
}

macro_rules! font {
    ($file:literal) => {
        include_bytes!(concat!("../assets/fonts/", $file)).as_slice()
    };
}

macro_rules! license {
    ($file:literal) => {
        include_str!(concat!("../assets/fonts/", $file, "-OFL.txt"))
    };
}

/// Fonts that come with the app, all under the SIL Open Font License 1.1.
/// Where each came from: assets/fonts/README.md
const BUILT_IN: [(&str, bool, &[u8]); 12] = [
    ("Barlow", false, font!("Barlow-Regular.ttf")),
    ("Barlow", true, font!("Barlow-Bold.ttf")),
    ("Bebas Neue", false, font!("BebasNeue-Regular.ttf")),
    ("Chakra Petch", false, font!("ChakraPetch-Regular.ttf")),
    ("Chakra Petch", true, font!("ChakraPetch-Bold.ttf")),
    ("DSEG7 Classic", false, font!("DSEG7Classic-Regular.ttf")),
    ("DSEG7 Classic", true, font!("DSEG7Classic-Bold.ttf")),
    ("IBM Plex Mono", false, font!("IBMPlexMono-Regular.ttf")),
    ("IBM Plex Mono", true, font!("IBMPlexMono-Bold.ttf")),
    ("Rajdhani", false, font!("Rajdhani-Regular.ttf")),
    ("Rajdhani", true, font!("Rajdhani-Bold.ttf")),
    ("Share Tech Mono", false, font!("ShareTechMono-Regular.ttf")),
];

/// The license has to come with every copy of the fonts, so About shows these.
pub const LICENSES: [(&str, &str); 7] = [
    ("Barlow", license!("Barlow")),
    ("Bebas Neue", license!("BebasNeue")),
    ("Chakra Petch", license!("ChakraPetch")),
    ("DSEG7 Classic", license!("DSEG7Classic")),
    ("IBM Plex Mono", license!("IBMPlexMono")),
    ("Rajdhani", license!("Rajdhani")),
    ("Share Tech Mono", license!("ShareTechMono")),
];

static LIBRARY: LazyLock<Mutex<Vec<Style>>> = LazyLock::new(|| {
    let style = |(family, bold, data): (&str, bool, &'static [u8])| Style {
        family: family.into(),
        bold,
        data: Cow::Borrowed(data),
    };
    Mutex::new(BUILT_IN.map(style).into())
});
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

/// Copies a font file into `folder` and returns its family name.
pub fn add(folder: &Path, path: &Path) -> Result<String, String> {
    let style = read(path)?;
    let safe: String =
        style.family.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let weight = if style.bold { "Bold" } else { "Regular" };
    let file = folder.join(format!("{} {weight}.ttf", safe.trim()));
    settings::write_file(&file, &style.data).map_err(|e| format!("Couldn't keep the font: {e}"))?;
    let family = style.family.clone();
    keep(style);
    Ok(family)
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
    Ok(Style { family, bold, data: Cow::Owned(data) })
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
        all.font_data.insert(key.clone(), FontData { font: style.data.clone(), ..FontData::from_static(&[]) });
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
    fn built_in_fonts_match_their_names_and_licenses() {
        for (family, bold, data) in BUILT_IN {
            assert_eq!(describe(data), Some((family.to_string(), bold)));
            let (_, license) = LICENSES.iter().find(|(f, _)| *f == family).unwrap();
            assert!(license.contains("SIL OPEN FONT LICENSE Version 1.1"), "{family}");
            let face = Face::parse(data, 0).unwrap();
            for c in "0123456789:-".chars() {
                assert!(face.glyph_index(c).is_some(), "{family} has no {c}");
            }
        }
        assert!(has_both("Barlow") && !has_both("Bebas Neue"));
    }

    #[test]
    fn unknown_fonts_draw_with_the_standard_one() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            assert_eq!(font_id(ctx, "Nope", true, 12.0), FontId::proportional(12.0));
        });
    }
}

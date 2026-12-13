// Themes as JSON: one theme with its picture in a `.displaypush` file for
// sharing, and the list of the user's own themes in `themes.json`.
//
// The format is described in docs/panel-format.md. Files can come from anyone,
// so everything read here is checked and nothing in them is ever run.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;

use egui::Color32;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::clip::{self, Clip};
use crate::layout::{self, Align, Classic, Item, Kind, Levels, Paint, Source, TimeStyle};
use crate::picture::{self, BackImage, Fade, Picture};
use crate::{settings, ThemeEntry};

pub const EXTENSION: &str = "displaypush";
const FORMAT: &str = "displaypush-panel";
const LIST_FORMAT: &str = "displaypush-themes";
/// 1 had a fixed set of things to show. 2 has a list of items.
const VERSION: u32 = 2;
const PANEL_JSON: &str = "panel.json";
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 256 * 1024;
const MAX_PICTURE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ENTRIES: usize = 50;
/// The background and picture items together.
const MAX_PICTURES: usize = 20;
const VIDEO: &str = "video.mp4";
const MAX_TEXT: usize = 60;

#[derive(Serialize, Deserialize)]
struct PanelFile {
    format: String,
    version: u32,
    #[serde(flatten)]
    panel: Panel,
}

#[derive(Serialize, Deserialize)]
struct ThemeList {
    format: String,
    version: u32,
    themes: Vec<Panel>,
}

#[derive(Serialize, Deserialize)]
struct Panel {
    name: String,
    /// `#RRGGBB`
    background: String,
    foreground: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background_fade: Option<PanelFade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture: Option<Placed>,
    /// Bottom layer first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<Vec<PanelItem>>,
    /// Version 1 only.
    #[serde(default, skip_serializing)]
    label: String,
    /// Version 1 only.
    #[serde(default, skip_serializing)]
    show: Show,
}

#[derive(Serialize, Deserialize)]
struct PanelFade {
    to: String,
    /// From the center out, rather than from top to bottom.
    #[serde(default)]
    outward: bool,
}

#[derive(Serialize, Deserialize)]
struct PanelLevels {
    colors: [String; 3],
    limits: [f32; 2],
}

#[derive(Serialize, Deserialize)]
struct PanelItem {
    #[serde(flatten)]
    kind: PanelKind,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    size: f32,
    #[serde(default = "full")]
    opacity: u8,
    /// Left out to follow the theme's foreground color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    /// With `color`: what it changes to along a ring or bar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fade_to: Option<String>,
    /// Instead of `color`: colors that follow the reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    levels: Option<PanelLevels>,
    /// A font's family name. Never the font itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    font: String,
    #[serde(default, skip_serializing_if = "is_default")]
    bold: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    align: Align,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn read_color(text: &str) -> Result<Color32, String> {
    text.strip_prefix('#')
        .and_then(crate::parse_hex_color)
        .ok_or_else(|| format!("{text:?} isn't a color like #1A2B3C"))
}

fn write_color(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

fn full() -> u8 {
    100
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PanelKind {
    Text {
        text: String,
    },
    Value {
        source: Source,
        #[serde(default)]
        before: String,
    },
    Time {
        style: TimeStyle,
    },
    Ring {
        source: Source,
    },
    Bar {
        source: Source,
    },
    Ticks,
    Image {
        file: String,
    },
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Show {
    cpu_ring: bool,
    cpu_percent: bool,
    cpu_temperature: bool,
    ram: bool,
    clock: bool,
    ticks: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Placed {
    file: String,
    zoom: f32,
    x: f32,
    y: f32,
    rotate: f32,
    darken: u8,
    /// Plays instead of the picture, which is a still from it.
    #[serde(skip_serializing_if = "Option::is_none")]
    video: Option<String>,
}

impl Default for Placed {
    fn default() -> Self {
        Self { file: String::new(), zoom: 1.0, x: 0.0, y: 0.0, rotate: 0.0, darken: 0, video: None }
    }
}

impl Panel {
    fn take_video(&mut self) -> Option<String> {
        self.picture.as_mut()?.video.take()
    }

    fn from_theme(t: &ThemeEntry) -> Self {
        Self {
            name: t.name.clone(),
            background: write_color(t.back),
            foreground: write_color(t.front),
            background_fade: t
                .fade
                .map(|f| PanelFade { to: write_color(f.to), outward: f.outward }),
            picture: t.image.as_ref().map(|i| Placed {
                file: i.picture.file.clone(),
                zoom: i.zoom,
                x: i.x,
                y: i.y,
                rotate: i.rotate,
                darken: i.darken,
                video: i.clip.as_ref().map(|c| c.file.clone()),
            }),
            items: Some(t.items.iter().map(PanelItem::from_item).collect()),
            label: String::new(),
            show: Show::default(),
        }
    }

    fn into_theme(
        self,
        mut load: impl FnMut(&str) -> Result<Arc<Picture>, String>,
    ) -> Result<ThemeEntry, String> {
        let limit = picture::MAX_OFFSET;
        let image = match self.picture {
            Some(p) => Some(BackImage {
                picture: load(&p.file)?,
                clip: None, // added by the caller, which knows where it is
                zoom: p.zoom.clamp(*picture::ZOOM_RANGE.start(), *picture::ZOOM_RANGE.end()),
                x: p.x.clamp(-limit, limit),
                y: p.y.clamp(-limit, limit),
                rotate: p.rotate.clamp(-180.0, 180.0),
                darken: p.darken.min(picture::MAX_DARKEN),
            }),
            None => None,
        };
        let items = match self.items {
            Some(list) if list.len() > layout::MAX_ITEMS => {
                return Err(format!("it has more than {} items.", layout::MAX_ITEMS));
            }
            Some(list) => {
                list.into_iter().map(|i| i.into_item(&mut load)).collect::<Result<_, _>>()?
            }
            None => Classic {
                ring: self.show.cpu_ring,
                percent: self.show.cpu_percent,
                temperature: self.show.cpu_temperature,
                ram: self.show.ram,
                clock: self.show.clock,
                ticks: self.show.ticks,
                label: self.label,
            }
            .items(),
        };
        Ok(ThemeEntry {
            name: self.name,
            front: read_color(&self.foreground)?,
            back: read_color(&self.background)?,
            fade: match self.background_fade {
                Some(f) => Some(Fade { to: read_color(&f.to)?, outward: f.outward }),
                None => None,
            },
            image,
            items,
            custom: true,
        })
    }
}

impl PanelItem {
    fn from_item(item: &Item) -> Self {
        let kind = match &item.kind {
            Kind::Text(text) => PanelKind::Text { text: text.clone() },
            Kind::Value { source, before } => {
                PanelKind::Value { source: *source, before: before.clone() }
            }
            Kind::Time(style) => PanelKind::Time { style: *style },
            Kind::Ring(source) => PanelKind::Ring { source: *source },
            Kind::Bar(source) => PanelKind::Bar { source: *source },
            Kind::Ticks => PanelKind::Ticks,
            Kind::Image(picture) => PanelKind::Image { file: picture.file.clone() },
        };
        let (color, fade_to, levels) = match item.paint {
            Paint::Theme => (None, None, None),
            Paint::Plain(color) => (Some(color), None, None),
            Paint::Fade(from, to) => (Some(from), Some(to), None),
            Paint::Levels(levels) => (None, None, Some(levels)),
        };
        Self {
            kind,
            x: item.x,
            y: item.y,
            size: item.size,
            opacity: item.opacity,
            color: color.map(write_color),
            fade_to: fade_to.map(write_color),
            levels: levels
                .map(|l| PanelLevels { colors: l.colors.map(write_color), limits: l.limits }),
            font: item.font.clone(),
            bold: item.bold,
            align: item.align,
        }
    }

    fn into_item(
        self,
        load: &mut impl FnMut(&str) -> Result<Arc<Picture>, String>,
    ) -> Result<Item, String> {
        let kind = match self.kind {
            PanelKind::Text { text } => Kind::Text(clean(&text)),
            PanelKind::Value { source, before } => Kind::Value { source, before: clean(&before) },
            PanelKind::Time { style } => Kind::Time(style),
            PanelKind::Ring { source } => Kind::Ring(source),
            PanelKind::Bar { source } => Kind::Bar(source),
            PanelKind::Ticks => Kind::Ticks,
            PanelKind::Image { file } => Kind::Image(load(&file)?),
        };
        let paint = match (self.levels, self.color, self.fade_to) {
            (Some(PanelLevels { colors: [a, b, c], limits: [warm, hot] }), _, _) => {
                let colors = [read_color(&a)?, read_color(&b)?, read_color(&c)?];
                let warm = warm.clamp(0.0, layout::MAX_LIMIT);
                let hot = hot.clamp(warm, layout::MAX_LIMIT);
                Paint::Levels(Levels { colors, limits: [warm, hot] })
            }
            (None, Some(from), Some(to)) => Paint::Fade(read_color(&from)?, read_color(&to)?),
            (None, Some(color), None) => Paint::Plain(read_color(&color)?),
            (None, None, _) => Paint::Theme,
        };
        let limit = layout::MAX_OFFSET;
        Ok(Item {
            kind,
            x: self.x.clamp(-limit, limit),
            y: self.y.clamp(-limit, limit),
            size: self.size.clamp(*layout::SIZE_RANGE.start(), *layout::SIZE_RANGE.end()),
            opacity: self.opacity.min(100),
            paint,
            font: tidy(&self.font),
            bold: self.bold,
            align: self.align,
        })
    }
}

fn check_version(found: u32) -> Result<(), String> {
    if found > VERSION {
        return Err(String::from(
            "it was made by a newer version of DisplayPush. Update the app first.",
        ));
    }
    Ok(())
}

/// Saves one theme and its picture as a `.displaypush` file.
pub fn export(path: &Path, theme: &ThemeEntry) -> Result<(), String> {
    let mut panel = Panel::from_theme(theme);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let failed = |e: String| format!("Couldn't export {:?}: {e}", theme.name);
    // Each picture goes in once, even if several items use it.
    let mut names: HashMap<&str, String> = HashMap::new();
    for picture in theme.pictures() {
        if names.contains_key(picture.file.as_str()) {
            continue;
        }
        if picture.is_missing() {
            return Err(failed("one of its pictures is missing. Choose it again first.".into()));
        }
        if names.len() == MAX_PICTURES {
            return Err(failed(format!("it has more than {MAX_PICTURES} pictures.")));
        }
        let kind = picture.file.rsplit('.').next().unwrap_or("jpg");
        let name = format!("picture-{}.{kind}", names.len() + 1);
        zip.start_file(name.as_str(), options).map_err(|e| failed(e.to_string()))?;
        zip.write_all(picture.bytes()).map_err(|e| failed(e.to_string()))?;
        names.insert(&picture.file, name);
    }
    if let Some(clip) = theme.clip() {
        if clip.is_missing() {
            return Err(failed("its video is missing. Choose it again first.".into()));
        }
        zip.start_file(VIDEO, options).map_err(|e| failed(e.to_string()))?;
        zip.write_all(clip.bytes()).map_err(|e| failed(e.to_string()))?;
        panel.picture.iter_mut().for_each(|p| p.video = Some(VIDEO.into()));
    }
    let items = panel.items.iter_mut().flatten().filter_map(|i| match &mut i.kind {
        PanelKind::Image { file } => Some(file),
        _ => None,
    });
    for file in items.chain(panel.picture.as_mut().map(|p| &mut p.file)) {
        *file = names[file.as_str()].clone();
    }
    let file = PanelFile { format: FORMAT.into(), version: VERSION, panel };
    let json = serde_json::to_string_pretty(&file).map_err(|e| failed(e.to_string()))?;
    zip.start_file(PANEL_JSON, options).map_err(|e| failed(e.to_string()))?;
    zip.write_all(json.as_bytes()).map_err(|e| failed(e.to_string()))?;
    let data = zip.finish().map_err(|e| failed(e.to_string()))?.into_inner();
    settings::write_file(path, data).map_err(|e| failed(e.to_string()))
}

/// Reads a `.displaypush` file. Nothing is saved or unpacked to disk.
pub fn import(path: &Path) -> Result<ThemeEntry, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: String| format!("Can't import {name}: {e}");
    let size = std::fs::metadata(path).map_err(|e| failed(e.to_string()))?.len();
    if size > MAX_FILE_BYTES {
        return Err(failed(format!("it's over {} MB.", MAX_FILE_BYTES / 1024 / 1024)));
    }
    let data = std::fs::read(path).map_err(|e| failed(e.to_string()))?;
    let mut theme = import_bytes(data).map_err(failed)?;
    theme.name = tidy(&theme.name);
    if theme.name.is_empty() {
        theme.name = String::from("Imported theme");
    }
    Ok(theme)
}

fn import_bytes(data: Vec<u8>) -> Result<ThemeEntry, String> {
    let mut zip = ZipArchive::new(Cursor::new(data))
        .map_err(|_| String::from("it's damaged or isn't a DisplayPush theme."))?;
    if zip.len() > MAX_ENTRIES {
        return Err(String::from("it holds too many files to be a theme."));
    }
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(|_| String::from("it's damaged."))?;
        if !entry.name().is_ok_and(|n| is_safe_path(&n)) {
            return Err(String::from("it holds an unsafe file path."));
        }
    }
    let json = read_entry(&mut zip, PANEL_JSON, MAX_JSON_BYTES)?;
    // Check the version first: a newer file may not fit the fields below.
    let raw: serde_json::Value =
        serde_json::from_slice(&json).map_err(|e| format!("its {PANEL_JSON} is damaged ({e})."))?;
    if raw["format"] != FORMAT {
        return Err(String::from("it isn't a DisplayPush theme."));
    }
    check_version(raw["version"].as_u64().unwrap_or(0).try_into().unwrap_or(u32::MAX))?;
    let mut file: PanelFile =
        serde_json::from_value(raw).map_err(|e| format!("its {PANEL_JSON} is damaged ({e})."))?;
    let clip = match file.panel.take_video() {
        Some(name) if name != VIDEO => {
            return Err(format!("{name:?} isn't an allowed video name."));
        }
        Some(_) => {
            let bytes = read_entry(&mut zip, VIDEO, clip::MAX_BYTES)?;
            let clip = Clip::from_bytes(bytes).map_err(|e| format!("its video can't be used: {e}"))?;
            Some(Arc::new(clip))
        }
        None => None,
    };
    let mut loaded: HashMap<String, Arc<Picture>> = HashMap::new();
    let mut theme = file.panel.into_theme(|name| {
        if let Some(picture) = loaded.get(name) {
            return Ok(picture.clone());
        }
        if !is_picture_name(name) {
            return Err(format!("{name:?} isn't an allowed picture name."));
        }
        if loaded.len() == MAX_PICTURES {
            return Err(format!("it has more than {MAX_PICTURES} pictures."));
        }
        let bytes = read_entry(&mut zip, name, MAX_PICTURE_BYTES)?;
        let picture = Picture::from_file_bytes(bytes)
            .map_err(|e| format!("its picture can't be used: {e}"))?;
        let picture = Arc::new(picture);
        loaded.insert(name.into(), picture.clone());
        Ok(picture)
    })?;
    if let Some(image) = &mut theme.image {
        image.clip = clip;
    }
    Ok(theme)
}

/// `picture.jpg` (version 1) or `picture-1.jpg`, and the same with `.png`.
fn is_picture_name(name: &str) -> bool {
    let Some((name, "jpg" | "png")) = name.split_once('.') else { return false };
    let Some(rest) = name.strip_prefix("picture") else { return false };
    let number = rest.strip_prefix('-').unwrap_or_default();
    rest.is_empty()
        || (1..=3).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit())
}

/// Plain names, with or without folders, that can't lead anywhere else.
fn is_safe_path(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && !name.starts_with('/')
        && name.split('/').all(|part| part != "..")
}

fn read_entry(
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let entry =
        zip.by_name(name).map_err(|e| format!("{name} is missing or can't be read ({e})."))?;
    let mut out = Vec::new();
    // Count what really comes out: the size a file claims can be false.
    entry
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("{name} is damaged ({e})."))?;
    if out.len() as u64 > limit {
        return Err(format!("{name} is too big."));
    }
    Ok(out)
}

/// One short line, without control characters.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

pub fn tidy(text: &str) -> String {
    clean(text).trim().into()
}

/// `name`, or `name (2)` and so on if it's taken.
pub fn free_name(name: &str, themes: &[ThemeEntry]) -> String {
    let taken = |n: &str| themes.iter().any(|t| t.name.trim() == n.trim());
    if !taken(name) {
        return name.into();
    }
    (2..).map(|n| format!("{name} ({n})")).find(|n| !taken(n)).unwrap()
}

/// A file name Windows accepts.
pub fn file_name(theme: &str) -> String {
    let safe: String = theme
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c })
        .collect();
    let safe = safe.trim_matches([' ', '.']);
    format!("{}.{EXTENSION}", if safe.is_empty() { "theme" } else { safe })
}

/// Saves the user's own themes, pictures first, so the list never names a
/// picture that isn't there.
pub fn save_list(path: &Path, themes: &[ThemeEntry]) -> std::io::Result<()> {
    let folder = picture::folder_for(path);
    for picture in themes.iter().flat_map(ThemeEntry::pictures) {
        picture.save(&folder)?;
    }
    for clip in themes.iter().filter_map(ThemeEntry::clip) {
        clip.save(&folder)?;
    }
    let list = ThemeList {
        format: LIST_FORMAT.into(),
        version: VERSION,
        themes: themes.iter().map(Panel::from_theme).collect(),
    };
    settings::write_file(path, serde_json::to_string_pretty(&list)?)
}

/// Loads the user's own themes. Themes saved by earlier versions are converted
/// once, and the old file is kept with `.backup` on its name. The second value
/// says what went wrong, if anything did.
pub fn load_list(path: &Path) -> (Vec<ThemeEntry>, Option<String>) {
    let old = path.with_file_name("themes.txt");
    if path.exists() {
        return match read_list(path) {
            Ok((themes, VERSION)) => (themes, None),
            Ok((themes, version)) => {
                let backup = path.with_file_name(format!("themes.json.v{version}.backup"));
                let result = std::fs::copy(path, backup).and_then(|_| save_list(path, &themes));
                (themes, convert_error(result))
            }
            Err(e) => {
                // Saving would overwrite it, so keep a copy to repair by hand.
                let copy = path.with_file_name("themes.json.damaged");
                let kept = match std::fs::copy(path, &copy) {
                    Ok(_) => format!("A copy was kept as {}.", copy.display()),
                    Err(e) => format!("It couldn't be copied either: {e}"),
                };
                (Vec::new(), Some(format!("Couldn't read your themes: {e}. {kept}")))
            }
        };
    }
    if !old.is_file() {
        return (Vec::new(), None);
    }
    let themes = crate::load_custom_themes(&old);
    let result = save_list(path, &themes)
        .and_then(|()| std::fs::rename(&old, path.with_file_name("themes.txt.backup")));
    (themes, convert_error(result))
}

fn convert_error(result: std::io::Result<()>) -> Option<String> {
    result.err().map(|e| format!("Couldn't convert your saved themes: {e}"))
}

fn read_list(path: &Path) -> Result<(Vec<ThemeEntry>, u32), String> {
    let text = std::fs::read(path).map_err(|e| e.to_string())?;
    let list: ThemeList = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    check_version(list.version)?;
    let folder = picture::folder_for(path);
    let themes: Result<_, String> = list
        .themes
        .into_iter()
        .map(|mut p| {
            let clip = p.take_video().map(|file| Arc::new(Clip::load(&folder, &file)));
            let mut theme = p.into_theme(|file| Ok(Arc::new(Picture::load(&folder, file))))?;
            if let Some(image) = &mut theme.image {
                image.clip = clip;
            }
            Ok(theme)
        })
        .collect();
    Ok((themes?, list.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("displaypush-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn photo_theme(dir: &Path) -> ThemeEntry {
        let photo = dir.join("photo.png");
        image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([x as u8, y as u8, 77]))
            .save(&photo)
            .unwrap();
        let mut t = crate::editor::EditDraft::new_blank().theme;
        t.name = "Fan: \"hot\"".into();
        t.items =
            Classic { ram: true, ticks: false, label: "My PC".into(), ..Default::default() }
                .items();
        t.image = Some(BackImage {
            zoom: 1.75,
            x: -0.2,
            y: 0.1,
            rotate: -90.0,
            darken: 35,
            ..BackImage::new(Arc::new(Picture::import(&photo).unwrap()))
        });
        std::fs::remove_file(&photo).unwrap();
        t
    }

    fn json(t: &ThemeEntry) -> String {
        serde_json::to_string(&Panel::from_theme(t)).unwrap()
    }

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        std::fs::write(path, zip.finish().unwrap().into_inner()).unwrap();
    }

    #[test]
    fn exported_theme_comes_back_the_same() {
        let dir = temp("export");
        let theme = photo_theme(&dir);
        let path = dir.join(file_name(&theme.name));
        export(&path, &theme).unwrap();
        let back = import(&path).unwrap();
        // The JSON holds every setting, and the picture is named after its contents.
        assert_eq!(json(&back), json(&theme));
        assert!(
            back.image.unwrap().picture.bytes() == theme.image.as_ref().unwrap().picture.bytes()
        );

        // Every kind of item, and the same picture used twice plus another one.
        let mut full = theme.clone();
        let picture = full.image.as_ref().unwrap().picture.clone();
        full.fade = Some(Fade { to: Color32::from_rgb(9, 8, 7), outward: true });
        let mut paints = [
            Paint::Theme,
            Paint::Plain(Color32::from_rgb(1, 2, 3)),
            Paint::Fade(Color32::from_rgb(1, 2, 3), Color32::from_rgb(4, 5, 6)),
            Paint::Levels(Levels { limits: [45.5, 70.0], ..Default::default() }),
        ]
        .into_iter()
        .cycle();
        let other = dir.join("other.png");
        image::RgbaImage::from_pixel(30, 60, image::Rgba([1, 2, 3, 99])).save(&other).unwrap();
        let other = Arc::new(Picture::import(&other).unwrap());
        for kind in [
            Kind::Time(TimeStyle::Hours12),
            Kind::Time(TimeStyle::Date),
            Kind::Bar(Source::CpuTemperature),
            Kind::Ring(Source::Ram),
            Kind::Ticks,
            Kind::Image(picture),
            Kind::Image(other),
        ] {
            full.items.push(Item {
                kind,
                x: -0.31,
                y: 0.123,
                size: 0.456,
                opacity: 42,
                paint: paints.next().unwrap(),
                font: "Some Font".into(),
                bold: true,
                align: Align::Right,
            });
        }
        export(&path, &full).unwrap();
        let back = import(&path).unwrap();
        assert!(back == full);
        assert_eq!(ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap().len(), 3);
        let list = dir.join("themes.json");
        save_list(&list, std::slice::from_ref(&back)).unwrap();
        let (again, problem) = load_list(&list);
        assert!(problem.is_none() && again == [full]);
        assert!(again[0].pictures().all(|p| !p.is_missing()));

        let plain = crate::built_in_themes().remove(3);
        export(&path, &plain).unwrap();
        assert_eq!(json(&import(&path).unwrap()), json(&plain));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn video_themes_are_kept_shared_and_cleaned_up() {
        let dir = temp("video");
        let mut theme = photo_theme(&dir);
        let clip = Arc::new(crate::clip::tests::test_clip(1.0));
        theme.image.as_mut().unwrap().clip = Some(clip.clone());

        let path = dir.join("shared.displaypush");
        export(&path, &theme).unwrap();
        let back = import(&path).unwrap();
        assert!(back == theme);
        assert_eq!(back.clip().unwrap().bytes(), clip.bytes());

        let list = dir.join("themes.json");
        save_list(&list, std::slice::from_ref(&theme)).unwrap();
        let folder = picture::folder_for(&list);
        let kept = folder.join(&clip.file);
        assert_eq!(std::fs::read(&kept).unwrap(), clip.bytes());
        let (read, _) = read_list(&list).unwrap();
        assert!(read[0] == theme && !read[0].clip().unwrap().is_missing());

        picture::remove_if_unused(&folder, &clip.file, &read).unwrap();
        assert!(kept.exists(), "still in use");
        // Without its video the theme keeps the still, but can't be shared.
        std::fs::remove_file(&kept).unwrap();
        let (read, _) = read_list(&list).unwrap();
        assert!(read[0].clip().unwrap().is_missing() && read[0].image.is_some());
        assert!(export(&path, &read[0]).unwrap_err().contains("video"));

        clip.save(&folder).unwrap();
        picture::remove_if_unused(&folder, &clip.file, &[]).unwrap();
        assert!(!kept.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_unsafe_and_huge_files_are_refused() {
        let dir = temp("refuse");
        let path = dir.join("bad.displaypush");
        let why = |part: &str| {
            let e = import(&path).err().unwrap_or_else(|| panic!("accepted, wanted {part:?}"));
            assert!(e.contains(part), "wanted {part:?}, got {e:?}");
        };
        let good = r##"{"format":"displaypush-panel","version":1,"name":"A","background":"#000000","foreground":"#FFFFFF"}"##;
        zip_of(&path, &[("panel.json", good.as_bytes())]);
        assert!(import(&path).is_ok(), "the shortest valid file");

        std::fs::write(&path, "hello").unwrap();
        why("damaged or isn't");
        zip_of(&path, &[("readme.txt", b"x")]);
        why("panel.json is missing");
        for name in ["../evil.json", "..\\evil.json", "/evil.json", "C:/evil.json", "a/../../b"] {
            // Put the name straight into the bytes, as the writer tidies names up.
            let stand_in = "Q".repeat(name.len());
            zip_of(&path, &[("panel.json", good.as_bytes()), (&stand_in, b"x")]);
            let mut bytes = std::fs::read(&path).unwrap();
            let spots: Vec<usize> = (0..bytes.len() - name.len())
                .filter(|i| bytes[*i..].starts_with(stand_in.as_bytes()))
                .collect();
            assert_eq!(spots.len(), 2, "once by the data and once in the list");
            for at in spots {
                bytes[at..at + name.len()].copy_from_slice(name.as_bytes());
            }
            std::fs::write(&path, &bytes).unwrap();
            why("unsafe file path");
        }
        zip_of(&path, &[("panel.json", b"{}")]);
        why("isn't a DisplayPush theme");
        zip_of(&path, &[("panel.json", good.replace(":1,", ":9,").as_bytes())]);
        why("newer version");
        zip_of(&path, &[("panel.json", good.replace("#FFFFFF", "#é1234").as_bytes())]);
        why("isn't a color");
        let items = |list: &str| good.replace('}', &format!(r#","items":[{list}]}}"#));
        zip_of(&path, &[("panel.json", items(r#"{"kind":"rocket","size":1}"#).as_bytes())]);
        why("damaged");
        let many = vec![r#"{"kind":"ticks","size":1}"#; 101].join(",");
        zip_of(&path, &[("panel.json", items(&many).as_bytes())]);
        why("more than 100 items");
        let sneaky = items(r#"{"kind":"image","size":1,"file":"picture-1/../../x.png"}"#);
        zip_of(&path, &[("panel.json", sneaky.as_bytes())]);
        why("isn't an allowed picture name");
        zip_of(&path, &[("panel.json", &vec![b' '; 5_000_000])]);
        why("too big");
        zip_of(&path, &[("panel.json", &good.as_bytes()[..40])]);
        why("damaged");

        let with = |file: &str| {
            good.replace('}', &format!(r#","picture":{{"file":"{file}"}}}}"#))
        };
        zip_of(&path, &[("panel.json", with("../../secret.png").as_bytes())]);
        why("isn't an allowed picture name");
        zip_of(&path, &[("panel.json", with("picture.png").as_bytes())]);
        why("picture.png is missing");
        zip_of(&path, &[("panel.json", with("picture.png").as_bytes()), ("picture.png", b"no")]);
        why("picture can't be used");
        zip_of(
            &path,
            &[
                ("panel.json", with("picture.png").as_bytes()),
                ("picture.png", &vec![0; 60_000_000]),
            ],
        );
        why("too big");

        // Half of a real file.
        export(&path, &photo_theme(&dir)).unwrap();
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        why("damaged");
        // One changed byte inside the picture fails the ZIP's checksum.
        let mut flipped = whole.clone();
        flipped[whole.len() / 4] ^= 0xff;
        std::fs::write(&path, &flipped).unwrap();
        why("damaged");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn odd_values_are_brought_into_range() {
        let dir = temp("range");
        let path = dir.join("odd.displaypush");
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(20, 20).write_to(&mut png, image::ImageOutputFormat::Png).unwrap();
        let text = r##"{"format":"displaypush-panel","version":1,"name":"\n\t","background":"#000000",
            "foreground":"#FFFFFF","extra":"ignored",
            "items":[{"kind":"text","text":"a\nb ","x":-7,"size":1e9,"opacity":200}],
            "picture":{"file":"picture.png","zoom":1e30,"x":-9,"rotate":999,"darken":255}}"##;
        zip_of(&path, &[("panel.json", text.as_bytes()), ("picture.png", &png.into_inner())]);
        let t = import(&path).unwrap();
        assert_eq!(t.name, "Imported theme");
        let i = t.image.unwrap();
        assert_eq!((i.zoom, i.x, i.rotate, i.darken), (5.0, -2.5, 180.0, picture::MAX_DARKEN));
        let i = &t.items[0];
        assert_eq!((i.x, i.y, i.size, i.opacity), (-0.6, 0.0, 1.5, 100));
        assert!(i.kind == Kind::Text("ab ".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_themes_are_converted_once_with_a_backup() {
        let dir = temp("convert");
        let (old, new) = (dir.join("themes.txt"), dir.join("themes.json"));
        let theme = photo_theme(&dir);
        let i = theme.image.as_ref().unwrap();
        i.picture.save(&picture::folder_for(&old)).unwrap();
        // As written by the version before this one, and by the first version.
        let text = format!(
            "displaypush-themes v1\n\
             theme\tPhoto\t101820\tFFB347\t111001\tMy PC\t{}\t1.75\t-0.2\t0.1\t-90\t35\n\
             theme\tPlain\t000000\tFF0000\t10111\tX\n",
            i.picture.file
        );
        std::fs::write(&old, &text).unwrap();
        let (themes, problem) = load_list(&new);
        assert_eq!((themes.len(), problem), (2, None));
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(dir.join("themes.txt.backup")).unwrap(), text);
        let (again, problem) = load_list(&new);
        assert_eq!(problem, None);
        assert_eq!(json(&again[0]), json(&ThemeEntry { name: "Photo".into(), ..theme }));
        assert!(!again[0].image.as_ref().unwrap().picture.is_missing());
        assert!(again[1].image.is_none() && again[1].items.len() == 5);
        assert_eq!(again[1].front, Color32::from_rgb(255, 0, 0));

        // The format with a fixed set of things to show.
        let v1 = r##"{"format":"displaypush-themes","version":1,"themes":[{"name":"V1",
            "background":"#101820","foreground":"#00F5E7","label":"CPU","show":{"cpu_ring":true,
            "cpu_percent":true,"cpu_temperature":true,"ram":true,"clock":true,"ticks":true}}]}"##;
        std::fs::write(&new, v1).unwrap();
        let (themes, problem) = load_list(&new);
        assert_eq!(problem, None);
        let all = Classic { ram: true, clock: true, ..Default::default() };
        assert!(themes[0].items == all.items());
        assert_eq!(std::fs::read_to_string(dir.join("themes.json.v1.backup")).unwrap(), v1);
        assert!(load_list(&new).0 == themes);

        // A damaged list is reported and kept.
        std::fs::write(&new, "{ oops").unwrap();
        let (none, problem) = load_list(&new);
        assert!(none.is_empty() && problem.unwrap().contains("themes.json.damaged"));
        assert_eq!(std::fs::read_to_string(dir.join("themes.json.damaged")).unwrap(), "{ oops");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_stay_unique_and_fit_windows() {
        let mut themes = vec![crate::built_in_themes().remove(0)];
        themes[0].name = "Fan".into();
        assert_eq!(free_name("Other", &themes), "Other");
        themes.push(themes[0].clone());
        themes[1].name = "Fan (2)".into();
        assert_eq!(free_name("Fan", &themes), "Fan (3)");
        assert_eq!(file_name("a/b: c?"), "a-b- c-.displaypush");
        assert_eq!(file_name(" .. "), "theme.displaypush");
    }
}

// Background pictures: reading PNG and JPG files, keeping a copy with the
// user's themes, and placing them behind the readings.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage, TextureHandle, TextureId, TextureOptions, Vec2};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};

use rayon::prelude::*;

use crate::clip::{self, Clip};
use crate::serial::{HEIGHT, WIDTH};
use crate::{settings, ThemeEntry};

const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_PIXELS: u64 = 120_000_000;
/// The kept copy is at most this big, which leaves room to zoom in.
const MAX_SIDE: u32 = 2048;
const JPEG_QUALITY: u8 = 92;
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.2..=5.0;
pub const MAX_OFFSET: f32 = 2.5;
pub const MAX_DARKEN: u8 = 90;
/// Placed pictures not drawn for this many frames are dropped from memory.
const KEEP_FRAMES: u64 = 120;

/// A theme's background picture and where it sits.
#[derive(Clone, PartialEq)]
pub struct BackImage {
    pub picture: Arc<Picture>,
    /// Plays in place of the picture, which is a still from it.
    pub clip: Option<Arc<Clip>>,
    /// 1 fills the screen with the picture's shorter side.
    pub zoom: f32,
    /// Distance from the center, in screen widths.
    pub x: f32,
    pub y: f32,
    /// Clockwise degrees, -180 to 180.
    pub rotate: f32,
    /// Percent, 0 to `MAX_DARKEN`.
    pub darken: u8,
}

impl BackImage {
    pub fn new(picture: Arc<Picture>) -> Self {
        Self { picture, clip: None, zoom: 1.0, x: 0.0, y: 0.0, rotate: 0.0, darken: 0 }
    }
}

pub struct Picture {
    /// Name inside the themes' `images` folder.
    pub file: String,
    /// The kept copy. Empty if it couldn't be read.
    bytes: Vec<u8>,
    /// Full size first, then each half the size of the one before. Colors are
    /// premultiplied by alpha.
    levels: Vec<RgbaImage>,
}

/// Kept copies are named after their contents.
impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
    }
}

impl Picture {
    /// Reads a file the user picked and makes the copy to keep. The copy holds
    /// only pixels, so a photo's location and camera details are left out.
    pub fn import(path: &Path) -> Result<Self, String> {
        Self::copy_of(read(path)?)
    }

    /// For a picture that came inside a theme file. Keeps the same bytes when
    /// they already fit, so a theme comes back exactly as it was.
    pub fn from_file_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let img = decode(&bytes)?;
        let turned = exif_orientation(&bytes).is_some_and(|o| o != 1);
        if turned || img.width().max(img.height()) > MAX_SIDE {
            return Self::copy_of(upright(img, &bytes));
        }
        let kind = if bytes.starts_with(b"\x89PNG") { "png" } else { "jpg" };
        Self::from_bytes(kept_name(&bytes, kind), bytes)
    }

    pub fn copy_of(img: DynamicImage) -> Result<Self, String> {
        let img = if img.width().max(img.height()) > MAX_SIDE {
            img.resize(MAX_SIDE, MAX_SIDE, FilterType::CatmullRom)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        let mut bytes = Vec::new();
        let (kind, result) = if rgba.pixels().any(|p| p[3] < 255) {
            let out = std::io::Cursor::new(&mut bytes);
            ("png", rgba.write_to(&mut { out }, image::ImageOutputFormat::Png))
        } else {
            let rgb = DynamicImage::ImageRgba8(rgba).to_rgb8();
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
            ("jpg", encoder.encode_image(&rgb))
        };
        result.map_err(|e| format!("Can't copy the picture: {e}"))?;
        Self::from_bytes(kept_name(&bytes, kind), bytes)
    }

    fn from_bytes(file: String, bytes: Vec<u8>) -> Result<Self, String> {
        let mut full = decode(&bytes)?.to_rgba8();
        for p in full.pixels_mut() {
            for c in 0..3 {
                p[c] = (u16::from(p[c]) * u16::from(p[3]) / 255) as u8;
            }
        }
        let mut levels = vec![full];
        while let Some(last) = levels.last().filter(|l| l.width().max(l.height()) > 64) {
            let (w, h) = ((last.width() / 2).max(1), (last.height() / 2).max(1));
            levels.push(image::imageops::resize(last, w, h, FilterType::Triangle));
        }
        Ok(Self { file, bytes, levels })
    }

    /// Loads the kept copy. If it's missing or damaged the theme still works,
    /// just without its picture.
    pub fn load(folder: &Path, file: &str) -> Self {
        is_kept_name(file)
            .then(|| std::fs::read(folder.join(file)).ok())
            .flatten()
            .and_then(|bytes| Self::from_bytes(file.into(), bytes).ok())
            .unwrap_or_else(|| Self { file: file.into(), bytes: Vec::new(), levels: Vec::new() })
    }

    /// Stands in where there's no picture yet.
    pub fn none() -> Self {
        Self { file: String::new(), bytes: Vec::new(), levels: Vec::new() }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn height_per_width(&self) -> f32 {
        self.levels.first().map_or(1.0, |l| l.height() as f32 / l.width() as f32)
    }

    /// The whole picture at an exact size.
    fn sized(&self, w: u32, h: u32) -> Option<ColorImage> {
        // The smallest copy that's still big enough.
        let big = |l: &&RgbaImage| l.width() >= w && l.height() >= h;
        let from = self.levels.iter().rev().find(big).or(self.levels.first())?;
        let out = image::imageops::resize(from, w, h, FilterType::Triangle);
        let [w, h] = [w as usize, h as usize];
        Some(ColorImage::from_rgba_premultiplied([w, h], out.as_raw()))
    }

    pub fn is_missing(&self) -> bool {
        self.levels.is_empty()
    }

    /// Writes the kept copy if it isn't there yet.
    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        let path = folder.join(&self.file);
        if self.bytes.is_empty() || !is_kept_name(&self.file) || path.exists() {
            return Ok(());
        }
        settings::write_file(&path, &self.bytes)
    }
}

pub fn folder_for(themes_file: &Path) -> PathBuf {
    themes_file.with_file_name("images")
}

pub fn kept_name(bytes: &[u8], kind: &str) -> String {
    let mut hash = std::hash::DefaultHasher::new();
    bytes.hash(&mut hash);
    format!("{:016x}.{kind}", hash.finish())
}

/// Only names this app makes: 16 hex digits and a known ending. Keeps an
/// edited themes file from pointing at anything outside the folder.
pub fn is_kept_name(file: &str) -> bool {
    file.split_once('.').is_some_and(|(name, kind)| {
        name.len() == 16
            && name.bytes().all(|b| b.is_ascii_hexdigit())
            && matches!(kind, "png" | "jpg" | "mp4")
    })
}

/// Deletes a kept copy once no theme uses it.
pub fn remove_if_unused(folder: &Path, file: &str, themes: &[ThemeEntry]) -> std::io::Result<()> {
    let used = themes.iter().flat_map(ThemeEntry::files).any(|f| f == file);
    let path = folder.join(file);
    if used || !is_kept_name(file) || !path.is_file() {
        return Ok(());
    }
    std::fs::remove_file(path)
}

/// Reads a PNG or JPG the right way up.
pub fn read(path: &Path) -> Result<DynamicImage, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let size = std::fs::metadata(path).map_err(|e| format!("Can't open {name}: {e}"))?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!(
            "{name} is too big ({} MB). The limit is {} MB.",
            size / 1024 / 1024,
            MAX_FILE_BYTES / 1024 / 1024
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Can't open {name}: {e}"))?;
    let img = decode(&bytes).map_err(|e| format!("Can't use {name}: {e}"))?;
    Ok(upright(img, &bytes))
}

/// Phones often store photos sideways with a note saying how to turn them.
fn upright(img: DynamicImage, bytes: &[u8]) -> DynamicImage {
    match exif_orientation(bytes).unwrap_or(1) {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let reader = || {
        image::io::Reader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())
    };
    if !matches!(
        reader()?.format(),
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
    ) {
        return Err(String::from("it isn't a PNG or JPG picture."));
    }
    let damaged = |e: image::ImageError| format!("the file is damaged or unsupported ({e}).");
    // Check the size before making room for the pixels.
    let (w, h) = reader()?.into_dimensions().map_err(damaged)?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!(
            "it's too large ({w}×{h}). The limit is {} megapixels.",
            MAX_PIXELS / 1_000_000
        ));
    }
    reader()?.decode().map_err(damaged)
}

/// The turning note from a JPEG, 1 to 8.
fn exif_orientation(bytes: &[u8]) -> Option<u16> {
    let mut at = 2; // after the JPEG start marker
    let exif = loop {
        let head = bytes.get(at..at + 4)?;
        if head[0] != 0xff || head[1] == 0xda {
            return None; // not a JPEG, or the pixels start here
        }
        let len = u16::from_be_bytes([head[2], head[3]]) as usize;
        let body = bytes.get(at + 4..at + 2 + len)?;
        if head[1] == 0xe1 && body.starts_with(b"Exif\0\0") {
            break &body[6..];
        }
        at += 2 + len;
    };
    let little = exif.starts_with(b"II");
    let u16_at = |i: usize| {
        let b = exif.get(i..i.checked_add(2)?)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let start = exif.get(4..8)?.try_into().ok()?;
    let start = if little { u32::from_le_bytes(start) } else { u32::from_be_bytes(start) } as usize;
    (0..usize::from(u16_at(start)?))
        .map(|i| start + 2 + i * 12)
        .find(|entry| u16_at(*entry) == Some(0x0112))
        .and_then(|entry| u16_at(entry + 8))
}

/// A background that changes from the theme's color to another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fade {
    pub to: Color32,
    /// From the center out, rather than from top to bottom.
    pub outward: bool,
}

/// `a` at 0, `b` at 1.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let part = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(part(a.r(), b.r()), part(a.g(), b.g()), part(a.b(), b.b()))
}

/// What's behind the picture.
pub fn backdrop(back: Color32, fade: Option<Fade>) -> ColorImage {
    let mut out = ColorImage::new([WIDTH, HEIGHT], back);
    let Some(fade) = fade else { return out };
    for (i, pixel) in out.pixels.iter_mut().enumerate() {
        let along = |at: usize, size: usize| (at as f32 + 0.5) / size as f32;
        let (x, y) = (along(i % WIDTH, WIDTH), along(i / WIDTH, HEIGHT));
        let t = if fade.outward { (x - 0.5).hypot(y - 0.5) * 2.0 } else { y };
        *pixel = mix(back, fade.to, t.min(1.0));
    }
    out
}

/// A picture as it sits on the screen, over the backdrop in `out`. `levels`
/// is the full size, then each half the size of the one before.
pub fn place(levels: &[RgbaImage], image: &BackImage, out: ColorImage) -> ColorImage {
    let quarters = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
    place_with(&quarters, levels, image, out)
}

/// Four times less work than `place`, with slightly rougher edges. For moving
/// previews.
pub fn place_quickly(frame: &RgbaImage, image: &BackImage, out: ColorImage) -> ColorImage {
    place_with(&[(0.5, 0.5)], std::slice::from_ref(frame), image, out)
}

/// `points` are the spots inside each screen pixel to look at.
fn place_with(
    points: &[(f32, f32)],
    levels: &[RgbaImage],
    image: &BackImage,
    mut out: ColorImage,
) -> ColorImage {
    let Some(full) = levels.first() else { return out };
    let (fw, fh) = (full.width() as f32, full.height() as f32);
    // Picture pixels per screen pixel. Start from the copy closest in size, so
    // shrinking doesn't leave jagged edges.
    let step = fw.min(fh) / WIDTH as f32 / image.zoom;
    let pick = (step.max(1.0).log2() as usize).min(levels.len() - 1);
    let level = &levels[pick];
    let (lw, lh) = (level.width() as f32, level.height() as f32);
    let (sin, cos) = image.rotate.to_radians().sin_cos();
    let middle = (
        WIDTH as f32 * (0.5 + image.x),
        HEIGHT as f32 * (0.5 + image.y),
    );
    let light = 1.0 - f32::from(image.darken.min(MAX_DARKEN)) / 100.0;
    let draw = |i: usize, pixel: &mut Color32| {
        let (px, py) = ((i % WIDTH) as f32, (i / WIDTH) as f32);
        let mut sum = [0.0f32; 4];
        for (ox, oy) in points {
            let (dx, dy) = (px + ox - middle.0, py + oy - middle.1);
            let u = (dx * cos + dy * sin) * step / fw + 0.5;
            let v = (dy * cos - dx * sin) * step / fh + 0.5;
            if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                for (s, c) in sum.iter_mut().zip(sample(level, u * lw - 0.5, v * lh - 0.5)) {
                    *s += c / points.len() as f32;
                }
            }
        }
        let show = 1.0 - sum[3] / 255.0;
        let back = [pixel.r(), pixel.g(), pixel.b()].map(f32::from);
        let [r, g, b] = [0, 1, 2].map(|c| ((sum[c] + back[c] * show) * light).round() as u8);
        *pixel = Color32::from_rgb(r, g, b);
    };
    // Video does this many times a second, so share the work. Rayon reuses its
    // threads. New ones for every frame leaked memory: Windows' video parts
    // keep a little for each thread that ever started.
    let rows = HEIGHT / 16 * WIDTH;
    out.pixels.par_chunks_mut(rows).enumerate().for_each(|(n, part)| {
        for (i, pixel) in part.iter_mut().enumerate() {
            draw(n * rows + i, pixel);
        }
    });
    out
}

/// A smooth mix of the four nearest pixels.
fn sample(img: &RgbaImage, x: f32, y: f32) -> [f32; 4] {
    let (mx, my) = (img.width() - 1, img.height() - 1);
    let (x, y) = (x.clamp(0.0, mx as f32), y.clamp(0.0, my as f32));
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(mx), (y0 + 1).min(my));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let [a, b, c, d] = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| img.get_pixel(x, y).0);
    std::array::from_fn(|i| {
        let top = f32::from(a[i]) * (1.0 - fx) + f32::from(b[i]) * fx;
        let bottom = f32::from(c[i]) * (1.0 - fx) + f32::from(d[i]) * fx;
        top * (1.0 - fy) + bottom * fy
    })
}

type Key = (String, [u32; 4], u8, Color32, Option<Fade>);
type Cache = Arc<Mutex<HashMap<Key, (TextureHandle, u64)>>>;

/// The theme's picture or fading background, ready to draw. None if it's just
/// one color.
pub fn texture(ctx: &egui::Context, theme: &ThemeEntry) -> Option<TextureId> {
    if let Some(moving) = clip::playing(ctx, theme) {
        return Some(moving);
    }
    let image = theme.image.as_ref().filter(|i| !i.picture.is_missing());
    if image.is_none() && theme.fade.is_none() {
        return None;
    }
    let (file, placed, darken) = match image {
        Some(i) => {
            (i.picture.file.clone(), [i.zoom, i.x, i.y, i.rotate].map(f32::to_bits), i.darken)
        }
        None => (String::new(), [0; 4], 0),
    };
    cached(ctx, (file, placed, darken, theme.back, theme.fade), || {
        let under = backdrop(theme.back, theme.fade);
        Some(match image {
            Some(image) => place(&image.picture.levels, image, under),
            None => under,
        })
    })
}

/// One row of pixels from `from` on the left to `to` on the right.
pub fn fade_texture(ctx: &egui::Context, from: Color32, to: Color32) -> Option<TextureId> {
    const WIDE: usize = 256;
    let key = (String::new(), NOT_A_BACKGROUND, 0, from, Some(Fade { to, outward: false }));
    cached(ctx, key, || {
        let pixels = (0..WIDE).map(|x| mix(from, to, x as f32 / (WIDE - 1) as f32)).collect();
        Some(ColorImage { size: [WIDE, 1], pixels })
    })
}

/// No background has this last number, which would be its rotation.
const NOT_A_BACKGROUND: [u32; 4] = [0, 0, 0, u32::MAX];

/// A picture used as an item. `share` is its size in screen widths.
pub fn item_texture(ctx: &egui::Context, picture: &Picture, share: Vec2) -> Option<TextureId> {
    // Drawn at the real screen's size. Very tall or wide ones are stretched.
    let pixels = |v: f32| (v * WIDTH as f32).round().clamp(1.0, 1024.0) as u32;
    let (w, h) = (pixels(share.x), pixels(share.y));
    let size = [w, h, 0, NOT_A_BACKGROUND[3]];
    let key = (picture.file.clone(), size, 0, Color32::TRANSPARENT, None);
    cached(ctx, key, || picture.sized(w, h))
}

/// Making these takes a few milliseconds, so they're kept until they change.
fn cached(
    ctx: &egui::Context,
    key: Key,
    make: impl FnOnce() -> Option<ColorImage>,
) -> Option<TextureId> {
    let cache: Cache =
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Cache>(egui::Id::new("pictures")).clone());
    let now = ctx.frame_nr();
    let mut cache = cache.lock().unwrap();
    cache.retain(|_, (_, used)| now.saturating_sub(*used) < KEEP_FRAMES);
    if let Some((handle, used)) = cache.get_mut(&key) {
        *used = now;
        return Some(handle.id());
    }
    let handle = ctx.load_texture("picture", make()?, TextureOptions::LINEAR);
    let id = handle.id();
    cache.insert(key, (handle, now));
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACK: Color32 = Color32::from_rgb(10, 20, 30);

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("displaypush-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Left half red, right half blue.
    fn halves(dir: &Path, w: u32, h: u32) -> PathBuf {
        let path = dir.join("halves.png");
        RgbaImage::from_fn(w, h, |x, _| {
            image::Rgba(if x < w / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] })
        })
        .save(&path)
        .unwrap();
        path
    }

    fn is_red(c: Color32) -> bool {
        c.r() > 200 && c.b() < 60
    }
    fn is_blue(c: Color32) -> bool {
        c.b() > 200 && c.r() < 60
    }

    #[test]
    fn zoom_position_and_turning_place_the_picture() {
        let dir = temp("place");
        let mut image = BackImage::new(Arc::new(Picture::import(&halves(&dir, 800, 400)).unwrap()));
        let out = place(&image.picture.levels, &image, backdrop(BACK, None));
        assert!(is_red(out[(100, 240)]) && is_blue(out[(380, 240)]));
        assert!(is_red(out[(0, 0)]) && is_blue(out[(479, 479)]), "fills the corners");

        image.rotate = 90.0; // clockwise: the left half is now on top
        let out = place(&image.picture.levels, &image, backdrop(BACK, None));
        assert!(is_red(out[(240, 100)]) && is_blue(out[(240, 380)]));

        image.rotate = 0.0;
        image.x = 0.25; // moved right, so the middle line sits at 360
        let out = place(&image.picture.levels, &image, backdrop(BACK, None));
        assert!(is_red(out[(340, 240)]) && is_blue(out[(380, 240)]));

        image.x = 0.0;
        image.zoom = 0.5; // 480x240 in the middle
        let out = place(&image.picture.levels, &image, backdrop(BACK, None));
        assert_eq!(out[(240, 60)], BACK);
        assert!(is_red(out[(10, 240)]));

        image.zoom = 1.0;
        image.darken = 50;
        let red = place(&image.picture.levels, &image, backdrop(BACK, None))[(100, 240)].r();
        assert!((120..=130).contains(&red), "{red}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backgrounds_fade_down_or_outward() {
        let to = Color32::from_rgb(210, 20, 30);
        let down = backdrop(BACK, Some(Fade { to, outward: false }));
        assert_eq!((down[(5, 0)], down[(470, 479)]), (BACK, to));
        assert!(down[(5, 240)].r().abs_diff(110) < 2);
        let out = backdrop(BACK, Some(Fade { to, outward: true }));
        assert!(out[(240, 240)].r() < 13 && out[(0, 0)] == to);
        assert!(out[(360, 240)].r().abs_diff(110) < 2);
    }

    #[test]
    fn see_through_parts_show_the_background_color() {
        let dir = temp("alpha");
        let path = dir.join("clear.png");
        RgbaImage::from_pixel(50, 50, image::Rgba([255, 255, 255, 0])).save(&path).unwrap();
        let picture = Picture::import(&path).unwrap();
        assert!(picture.file.ends_with(".png"));
        let image = BackImage::new(Arc::new(picture));
        assert_eq!(place(&image.picture.levels, &image, backdrop(BACK, None))[(240, 240)], BACK);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn kept_copy_is_small_and_loads_without_the_original() {
        let dir = temp("keep");
        let original = halves(&dir, 3000, 1500);
        let picture = Picture::import(&original).unwrap();
        assert!(picture.file.ends_with(".jpg"));
        let folder = dir.join("images");
        picture.save(&folder).unwrap();
        std::fs::remove_file(&original).unwrap();
        let loaded = Picture::load(&folder, &picture.file);
        assert_eq!(loaded.levels[0].dimensions(), (2048, 1024));
        remove_if_unused(&folder, &picture.file, &[]).unwrap();
        assert!(Picture::load(&folder, &picture.file).is_missing());
        assert!(Picture::load(&folder, "..\\..\\secret.png").is_missing());
        assert!(!is_kept_name("../0123456789abcdef.png") && is_kept_name("0123456789abcdef.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_files_give_a_reason() {
        let dir = temp("bad");
        let path = dir.join("bad.jpg");
        std::fs::write(&path, "not a picture").unwrap();
        assert!(read(&path).unwrap_err().contains("isn't a PNG or JPG"));
        // A real start, then nothing.
        let good = std::fs::read(halves(&dir, 200, 200)).unwrap();
        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        assert!(read(&path).unwrap_err().contains("damaged"));
        // Claims to be 60000x60000.
        let mut huge = good.clone();
        huge[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        std::fs::write(&path, &huge).unwrap();
        assert!(read(&path).is_err());
        assert!(read(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sideways_phone_photos_are_turned() {
        let dir = temp("exif");
        let path = dir.join("phone.jpg");
        image::RgbImage::from_fn(80, 40, |x, _| {
            image::Rgb(if x < 40 { [255, 0, 0] } else { [0, 0, 255] })
        })
        .save(&path)
        .unwrap();
        let plain = std::fs::read(&path).unwrap();
        for big_endian in [true, false] {
            let n16 = |v: u16| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
            let n32 = |v: u32| if big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
            let mut exif = b"Exif\0\0".to_vec();
            exif.extend(if big_endian { b"MM" } else { b"II" });
            exif.extend(n16(42));
            exif.extend(n32(8));
            exif.extend(n16(1)); // one entry: orientation 6, turn clockwise
            exif.extend(n16(0x0112));
            exif.extend(n16(3));
            exif.extend(n32(1));
            exif.extend(n16(6));
            exif.extend([0; 6]);
            let mut turned = plain[..2].to_vec();
            turned.extend([0xff, 0xe1]);
            turned.extend((exif.len() as u16 + 2).to_be_bytes());
            turned.extend(&exif);
            turned.extend(&plain[2..]);
            std::fs::write(&path, &turned).unwrap();
            let img = read(&path).unwrap().to_rgb8();
            assert_eq!(img.dimensions(), (40, 80));
            assert!(img.get_pixel(20, 5)[0] > 200 && img.get_pixel(20, 75)[2] > 200);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

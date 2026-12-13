// Video behind the readings.
//
// A theme keeps a short clip, cut from the file the user picked, next to its
// pictures. Where it sits (zoom, position and so on) is part of the theme, so
// it can be changed later. The version for the screen is made from the clip
// with all of that applied, small enough for the screen's own storage.

use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, TextureHandle, TextureId, TextureOptions};
use image::{DynamicImage, RgbaImage};

use crate::media::{Reader, Source, Writer, FPS};
use crate::picture::{self, BackImage, Fade, Picture};
use crate::serial::{HEIGHT, WIDTH};
use crate::{render, settings, AppConfig, ThemeEntry};

pub const EXTENSIONS: [&str; 4] = ["mp4", "mov", "m4v", "gif"];
/// The longest part that can be used, in seconds.
pub const LONGEST: f64 = 15.0;
pub const SHORTEST: f64 = 0.5;
/// For a clip inside someone else's theme.
pub const MAX_BYTES: u64 = 30 * 1024 * 1024;
const CLIP_RATE: u32 = 5_000_000;
/// Tiny GIFs are enlarged to at least this.
const MIN_SIDE: u32 = 240;
/// Leaves some room under what the screen can store.
const SCREEN_BYTES: f64 = 950_000.0;
const SCREEN_RATE_MAX: f64 = 2_500_000.0;
/// Very short clips are repeated, so the screen starts over less often.
const SCREEN_SECONDS_MIN: f64 = 3.0;
/// Raise this when the screen version is made differently, so old ones on the
/// screen aren't used again.
const SCREEN_VERSION: u32 = 1;

pub struct Clip {
    /// Name inside the themes' `images` folder.
    pub file: String,
    /// None if the kept file couldn't be read.
    source: Option<Source>,
    /// The part to use. Kept clips use all of it.
    start: f64,
    pub seconds: f64,
}

/// Kept clips are named after their contents.
impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
    }
}

impl Clip {
    /// Part of a file the user is still choosing from. Never saved.
    pub fn part(path: &Path, start: f64, seconds: f64) -> Self {
        Self {
            file: format!("part of {} {start} {seconds}", path.display()),
            source: Some(Source::File(path.into())),
            start,
            seconds,
        }
    }

    /// Cuts the part out, as the clip to keep and a still picture from it.
    /// The clip holds only pictures: no sound, and no camera details.
    pub fn make(&self, progress: &mut dyn FnMut(f64)) -> Result<(Picture, Self), String> {
        let mut still = None;
        let mut writer: Option<Writer> = None;
        let _ = self.frames(&mut |i, count, image| {
            progress(i as f64 / count as f64);
            let image = even(image);
            let writer = match &mut writer {
                Some(w) => w,
                None => {
                    still = Some(Picture::copy_of(DynamicImage::ImageRgba8(image.clone()))?);
                    let (w, h) = image.dimensions();
                    writer.insert(Writer::new(w as usize, h as usize, CLIP_RATE)?)
                }
            };
            writer.add(image.as_raw())?;
            Ok(ControlFlow::Continue(()))
        })?;
        let (Some(still), Some(writer)) = (still, writer) else {
            return Err(String::from("there's no picture in it."));
        };
        Ok((still, Self::from_bytes(writer.finish()?)?))
    }

    /// For a clip that came inside a theme file, too.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let file = picture::kept_name(&bytes, "mp4");
        let source = Source::Bytes(bytes.into());
        let mut reader = Reader::open(&source)?;
        let seconds = reader.seconds();
        if reader.next()?.is_none() || seconds <= 0.0 {
            return Err(String::from("there's no picture in it."));
        }
        if seconds > LONGEST + 0.5 {
            return Err(format!("it's longer than {LONGEST:.0} seconds."));
        }
        Ok(Self { file, source: Some(source), start: 0.0, seconds })
    }

    /// Loads the kept clip. If it's missing or damaged the theme still works,
    /// with a still picture.
    pub fn load(folder: &Path, file: &str) -> Self {
        picture::is_kept_name(file)
            .then(|| std::fs::read(folder.join(file)).ok())
            .flatten()
            .and_then(|bytes| Self::from_bytes(bytes).ok())
            .map(|clip| Self { file: file.into(), ..clip })
            .unwrap_or_else(|| Self { file: file.into(), source: None, start: 0.0, seconds: 0.0 })
    }

    pub fn is_missing(&self) -> bool {
        self.source.is_none()
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.source {
            Some(Source::Bytes(bytes)) => bytes,
            _ => &[],
        }
    }

    /// Writes the kept clip if it isn't there yet.
    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        let path = folder.join(&self.file);
        if self.bytes().is_empty() || !picture::is_kept_name(&self.file) || path.exists() {
            return Ok(());
        }
        settings::write_file(&path, self.bytes())
    }

    /// Calls `each` with the picture for every 1/30 second of the part, how
    /// many there are, and its number.
    fn frames(
        &self,
        each: &mut dyn FnMut(usize, usize, &RgbaImage) -> Result<ControlFlow<()>, String>,
    ) -> Result<ControlFlow<()>, String> {
        let source = self.source.as_ref().ok_or("its video file is missing.")?;
        self.frames_from(&mut Reader::open(source)?, each)
    }

    /// `frames`, with this clip's file open already.
    fn frames_from(
        &self,
        reader: &mut Reader,
        each: &mut dyn FnMut(usize, usize, &RgbaImage) -> Result<ControlFlow<()>, String>,
    ) -> Result<ControlFlow<()>, String> {
        reader.seek(self.start)?;
        let count = ((self.seconds * FPS).round() as usize).max(1);
        let mut now = reader.next()?.ok_or("there's no picture at that point.")?;
        let mut next = reader.next()?;
        for i in 0..count {
            let time = self.start + i as f64 / FPS + 0.001;
            while let Some(frame) = next.take_if(|f| f.time <= time) {
                now = frame;
                next = reader.next()?;
            }
            if each(i, count, &now.image)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}

/// How long a file is, for choosing a part of it.
pub fn length_of(path: &Path) -> Result<f64, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: String| format!("Can't use {name}: {e}");
    let mut reader = Reader::open(&Source::File(path.into())).map_err(failed)?;
    match reader.next().map_err(failed)? {
        Some(_) => Ok(reader.seconds().max(1.0 / FPS)),
        None => Err(failed("there's no picture in it.".into())),
    }
}

/// The encoder wants even sides, and not too small ones.
fn even(image: &RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let grow = (f64::from(MIN_SIDE) / f64::from(w.min(h).max(1))).max(1.0);
    let side = |v: u32| (f64::from(v) * grow / 2.0).round().clamp(1.0, 2048.0) as u32 * 2;
    if (w, h) == (side(w), side(h)) {
        return image.clone();
    }
    image::imageops::resize(image, side(w), side(h), image::imageops::FilterType::Triangle)
}

/// A clip with everything that decides how it looks on the screen.
#[derive(Clone)]
pub struct ForScreen {
    image: BackImage,
    clip: Arc<Clip>,
    back: Color32,
    fade: Option<Fade>,
    rotate: i32,
    flip: u8,
}

impl PartialEq for ForScreen {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl ForScreen {
    /// None if the theme has no video that can be played.
    pub fn of(theme: &ThemeEntry, cfg: &AppConfig) -> Option<Self> {
        let image = theme.image.clone()?;
        let clip = image.clip.clone().filter(|c| !c.is_missing())?;
        let (back, fade) = (theme.back, theme.fade);
        Some(Self { image, clip, back, fade, rotate: cfg.rotate, flip: cfg.flip })
    }

    /// The same for versions that look the same.
    pub fn key(&self) -> String {
        let i = &self.image;
        let mut hash = std::hash::DefaultHasher::new();
        (SCREEN_VERSION, &self.clip.file, self.back, self.fade).hash(&mut hash);
        ([i.zoom, i.x, i.y, i.rotate].map(f32::to_bits), i.darken).hash(&mut hash);
        (self.rotate, self.flip).hash(&mut hash);
        format!("{:016x}", hash.finish())
    }

    /// Makes the MP4 for the screen. `progress` gets 0 to 1 and can stop it;
    /// then the result is None.
    pub fn make(
        &self,
        progress: &mut dyn FnMut(f64) -> ControlFlow<()>,
    ) -> Result<Option<Vec<u8>>, String> {
        let rounds = (SCREEN_SECONDS_MIN / self.clip.seconds).ceil().clamp(1.0, 10.0) as usize;
        let seconds = self.clip.seconds * rounds as f64;
        let mut rate = (SCREEN_BYTES * 8.0 * 0.92 / seconds).min(SCREEN_RATE_MAX);
        let backdrop = picture::backdrop(self.back, self.fade);
        for _ in 0..4 {
            let mut writer = Writer::new(WIDTH, HEIGHT, rate as u32)?;
            for round in 0..rounds {
                let flow = self.clip.frames(&mut |i, count, image| {
                    let placed = self.placed(image, &backdrop);
                    writer.add(&render::orient(&placed, self.rotate, self.flip).concat())?;
                    Ok(progress((round as f64 + i as f64 / count as f64) / rounds as f64))
                })?;
                if flow.is_break() {
                    return Ok(None);
                }
            }
            let bytes = writer.finish()?;
            if bytes.len() as f64 <= SCREEN_BYTES {
                return Ok(Some(bytes));
            }
            // The encoder only aims for a rate. Try a little lower.
            rate *= (SCREEN_BYTES / bytes.len() as f64 * 0.9).min(0.8);
        }
        Err(String::from("it doesn't fit on the screen. Use a shorter part."))
    }

    fn placed(&self, frame: &RgbaImage, backdrop: &ColorImage) -> Vec<[u8; 4]> {
        let placed = picture::place(std::slice::from_ref(frame), &self.image, backdrop.clone());
        placed.pixels.iter().map(|p| p.to_array()).collect()
    }
}

// ---- the moving preview

const PREVIEW_STEP: usize = 2; // every other frame: 15 a second
/// The player stops when nothing has asked for it this long.
const PREVIEW_STOPS: Duration = Duration::from_secs(1);

/// What the preview is playing. Only one video plays at a time.
#[derive(Default)]
struct Preview {
    wanted: Option<ForScreen>,
    asked: Option<Instant>,
    playing: bool,
    /// The clip a frame belongs to, so an old one is never shown for another.
    frame: Option<(Arc<Clip>, ColorImage)>,
    texture: Option<(Arc<Clip>, TextureHandle)>,
}

type Shared = Arc<Mutex<Preview>>;

fn preview(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::new("video preview")).clone())
}

/// Keeps `theme`'s video moving wherever the theme is drawn. Call it on every
/// repaint for as long as it should play.
pub fn animate(ctx: &egui::Context, theme: &ThemeEntry) {
    let Some(wanted) = ForScreen::of(theme, &AppConfig { rotate: 0, flip: 0, ..Default::default() })
    else {
        return;
    };
    let shared = preview(ctx);
    let mut p = shared.lock().unwrap();
    p.wanted = Some(wanted);
    p.asked = Some(Instant::now());
    if let Some((clip, frame)) = p.frame.take() {
        match &mut p.texture {
            Some((shown, texture)) => {
                texture.set(frame, TextureOptions::LINEAR);
                *shown = clip;
            }
            None => {
                let texture = ctx.load_texture("video", frame, TextureOptions::LINEAR);
                p.texture = Some((clip, texture));
            }
        }
    }
    if !p.playing {
        p.playing = true;
        let (shared, ctx) = (shared.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Opening a file is slow and Windows keeps some memory each time,
            // so the same one stays open between loops.
            let mut open = None;
            while play(&shared, &ctx, &mut open).is_continue() {}
        });
    }
}

/// The moving picture for this theme, if it's the one being played.
pub fn playing(ctx: &egui::Context, theme: &ThemeEntry) -> Option<TextureId> {
    let image = theme.image.as_ref()?;
    let clip = image.clip.as_ref()?;
    let shared = preview(ctx);
    let p = shared.lock().unwrap();
    let wanted = p.wanted.as_ref()?;
    let same = wanted.image == *image && wanted.back == theme.back && wanted.fade == theme.fade;
    let recent = p.asked.is_some_and(|t| t.elapsed() < PREVIEW_STOPS);
    let (shown, texture) = p.texture.as_ref()?;
    (same && recent && shown == clip).then(|| texture.id())
}

/// Plays the wanted clip once. `open` is the file from last time.
fn play(
    shared: &Shared,
    ctx: &egui::Context,
    open: &mut Option<(Source, Reader)>,
) -> ControlFlow<()> {
    let Some(clip) = shared.lock().unwrap().wanted.as_ref().map(|w| w.clip.clone()) else {
        shared.lock().unwrap().playing = false;
        return ControlFlow::Break(());
    };
    let start = Instant::now();
    let mut backdrop: Option<(Color32, Option<Fade>, ColorImage)> = None;
    let mut show = |i: usize, _: usize, image: &RgbaImage| {
        if i % PREVIEW_STEP != 0 {
            return Ok(ControlFlow::Continue(()));
        }
        let due = Duration::from_secs_f64(i as f64 / FPS);
        if let Some(early) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(early);
        }
        let wanted = {
            let p = shared.lock().unwrap();
            let idle = p.asked.is_none_or(|t| t.elapsed() > PREVIEW_STOPS);
            match &p.wanted {
                Some(w) if !idle && w.clip == clip => w.clone(),
                _ => return Ok(ControlFlow::Break(())),
            }
        };
        if !matches!(&backdrop, Some((back, fade, _)) if (*back, *fade) == (wanted.back, wanted.fade)) {
            let made = picture::backdrop(wanted.back, wanted.fade);
            backdrop = Some((wanted.back, wanted.fade, made));
        }
        let under = backdrop.as_ref().expect("just made").2.clone();
        let placed = picture::place_quickly(image, &wanted.image, under);
        shared.lock().unwrap().frame = Some((clip.clone(), placed));
        ctx.request_repaint();
        Ok(ControlFlow::Continue(()))
    };
    let result = (|| {
        let source = clip.source.as_ref().ok_or("its video file is missing.")?;
        let reader = match open {
            Some((from, reader)) if from == source => reader,
            _ => {
                *open = None; // close the old one first
                &mut open.insert((source.clone(), Reader::open(source)?)).1
            }
        };
        clip.frames_from(reader, &mut show)
    })();
    if result.is_err() {
        *open = None;
        // The still picture shows instead. Don't hammer a file that fails.
        std::thread::sleep(PREVIEW_STOPS);
    }
    let mut p = shared.lock().unwrap();
    if p.asked.is_none_or(|t| t.elapsed() > PREVIEW_STOPS) {
        p.playing = false;
        return ControlFlow::Break(());
    }
    ControlFlow::Continue(())
}

/// A file picked by the user, while they choose which part to use.
pub struct Choice {
    path: PathBuf,
    /// Of the whole file.
    pub total: f64,
    pub start: f64,
    pub seconds: f64,
}

impl Choice {
    pub fn new(path: PathBuf, total: f64) -> Self {
        Self { path, total, start: 0.0, seconds: total.min(10.0) }
    }

    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// The longest part this file allows.
    pub fn longest(&self) -> f64 {
        self.total.min(LONGEST)
    }

    /// Keeps the part inside the file.
    pub fn tidy(&mut self) {
        let shortest = SHORTEST.min(self.longest());
        self.seconds = self.seconds.clamp(shortest, self.longest());
        self.start = self.start.clamp(0.0, self.total - self.seconds);
    }

    pub fn part(&self) -> Clip {
        Clip::part(&self.path, self.start, self.seconds)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::media::tests::{check_corners, test_gif, test_video};

    pub fn test_clip(seconds: f64) -> Clip {
        Clip::from_bytes(test_video(640, 480, (seconds * FPS) as usize)).unwrap()
    }

    fn temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("displaypush-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn first_frame(bytes: Vec<u8>) -> (RgbaImage, f64) {
        let mut r = Reader::open(&Source::Bytes(bytes.into())).unwrap();
        (r.next().unwrap().unwrap().image, r.seconds())
    }

    #[test]
    fn a_part_is_cut_out_and_kept() {
        let path = temp("cut.mp4", &test_video(320, 240, 90));
        assert!((length_of(&path).unwrap() - 3.0).abs() < 0.05);
        let mut choice = Choice::new(path.clone(), 3.0);
        choice.start = 1.0;
        choice.seconds = 0.5;
        let (still, clip) = choice.part().make(&mut |_| {}).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!((clip.seconds - 0.5).abs() < 0.05, "{}", clip.seconds);
        assert!(!still.is_missing() && picture::is_kept_name(&clip.file));
        // The white square gets 6 brighter per frame; this part starts at 30.
        let (first, _) = first_frame(clip.bytes().to_vec());
        let bright = first.get_pixel(240, 180)[0];
        assert!((205..=235).contains(&bright), "{bright}");
    }

    fn memory_mb() -> f64 {
        use sysinfo::{get_current_pid, ProcessesToUpdate, System};
        let mut s = System::new().unwrap();
        let pid = get_current_pid().unwrap();
        s.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        s.process(pid).unwrap().memory() as f64 / 1e6
    }

    /// `cargo test --release memory_stays -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn memory_stays_level_while_looping() {
        let clip = Arc::new(test_clip(0.5));
        let report = |what: &str, work: &dyn Fn()| {
            work();
            let before = memory_mb();
            for _ in 0..40 {
                work();
            }
            let grown = memory_mb() - before;
            println!("{what}: {before:.0} MB, {grown:+.1} MB after 40 more");
        };
        report("play", &|| {
            let _ = clip.frames(&mut |_, _, _| Ok(ControlFlow::Continue(()))).unwrap();
        });
        report("play in new threads", &|| {
            let clip = clip.clone();
            let work = move || {
                let _ = clip.frames(&mut |_, _, _| Ok(ControlFlow::Continue(()))).unwrap();
            };
            std::thread::spawn(work).join().unwrap();
        });
        let image = BackImage::new(Arc::new(Picture::none()));
        let frame = RgbaImage::new(640, 480);
        report("place 15 frames", &|| {
            for _ in 0..15 {
                let under = picture::backdrop(Color32::BLACK, None);
                drop(picture::place_quickly(&frame, &image, under));
            }
        });
        report("play and place", &|| {
            let work = &mut |_, _, frame: &RgbaImage| {
                let under = picture::backdrop(Color32::BLACK, None);
                drop(picture::place_quickly(frame, &image, under));
                Ok(ControlFlow::Continue(()))
            };
            let _ = clip.frames(work).unwrap();
        });
        report("open", &|| drop(Reader::open(clip.source.as_ref().unwrap()).unwrap()));
        report("write", &|| drop(test_video(640, 480, 15)));
    }

    /// `cargo test --release preview_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preview_cost() {
        let clip = test_clip(5.0);
        let time = |what: &str, work: &mut dyn FnMut()| {
            let start = Instant::now();
            work();
            println!("{what}: {:.2} ms a frame", start.elapsed().as_secs_f64() * 1000.0 / 150.0);
        };
        time("read", &mut || {
            let _ = clip.frames(&mut |_, _, _| Ok(ControlFlow::Continue(()))).unwrap();
        });
        let still = Arc::new(Picture::copy_of(DynamicImage::new_rgb8(4, 4)).unwrap());
        let image = BackImage::new(still);
        let frame = RgbaImage::new(640, 480);
        let under = picture::backdrop(Color32::BLACK, None);
        time("place for the preview", &mut || {
            for _ in 0..150 {
                std::hint::black_box(picture::place_quickly(&frame, &image, under.clone()));
            }
        });
    }

    #[test]
    fn small_gifs_become_clips() {
        let path = temp("small.gif", &test_gif(50, 40, 5, 200));
        let (_, clip) = Clip::part(&path, 0.0, 1.0).make(&mut |_| {}).unwrap();
        std::fs::remove_file(path).unwrap();
        let (first, seconds) = first_frame(clip.bytes().to_vec());
        assert_eq!(first.dimensions(), (300, 240));
        check_corners(&first, (0.2, 0.2), (0.8, 0.2), (0.2, 0.8));
        assert!((seconds - 1.0).abs() < 0.05);
    }

    #[test]
    fn choices_stay_inside_the_file() {
        let mut c = Choice::new(PathBuf::from("x.mp4"), 40.0);
        c.start = 39.0;
        c.seconds = 99.0;
        c.tidy();
        assert_eq!((c.start, c.seconds), (25.0, LONGEST));
        let mut c = Choice::new(PathBuf::from("x.gif"), 0.2);
        c.tidy();
        assert_eq!((c.start, c.seconds), (0.0, 0.2));
    }

    #[test]
    fn the_screen_version_has_the_place_and_turn_applied_and_fits() {
        let clip = Arc::new(test_clip(1.0));
        let still = Arc::new(Picture::copy_of(DynamicImage::new_rgb8(4, 4)).unwrap());
        let image = BackImage { clip: Some(clip), ..BackImage::new(still) };
        let mut theme = crate::built_in_themes()[0].clone();
        theme.image = Some(image);
        let cfg = AppConfig { rotate: 90, flip: 0, ..Default::default() };
        let v = ForScreen::of(&theme, &cfg).unwrap();
        let bytes = v.make(&mut |_| ControlFlow::Continue(())).unwrap().unwrap();
        assert!(bytes.len() < crate::video::MAX_STORED);
        let (first, seconds) = first_frame(bytes);
        assert_eq!(first.dimensions(), (480, 480));
        // Turned a quarter clockwise, so red moves from top left to top right.
        check_corners(&first, (0.8, 0.2), (0.8, 0.8), (0.2, 0.2));
        assert!((seconds - 3.0).abs() < 0.1, "repeated to {seconds}");

        assert!(v.make(&mut |_| ControlFlow::Break(())).unwrap().is_none());
        assert_eq!(v.key(), ForScreen::of(&theme, &cfg).unwrap().key());
        theme.image.as_mut().unwrap().darken = 10;
        assert_ne!(v.key(), ForScreen::of(&theme, &cfg).unwrap().key());
    }

    #[test]
    fn long_noisy_clips_still_fit_the_screen() {
        // The worst case for an encoder: every pixel changes all the time.
        let mut writer = Writer::new(480, 480, 8_000_000).unwrap();
        let mut seed = 1u32;
        for _ in 0..(LONGEST * FPS) as usize {
            let noise: Vec<u8> = (0..480 * 480 * 4)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            writer.add(&noise).unwrap();
        }
        let clip = Arc::new(Clip::from_bytes(writer.finish().unwrap()).unwrap());
        let still = Arc::new(Picture::copy_of(DynamicImage::new_rgb8(4, 4)).unwrap());
        let mut theme = crate::built_in_themes()[0].clone();
        theme.image = Some(BackImage { clip: Some(clip), ..BackImage::new(still) });
        let v = ForScreen::of(&theme, &AppConfig::default()).unwrap();
        match v.make(&mut |_| ControlFlow::Continue(())) {
            Ok(bytes) => assert!(bytes.unwrap().len() as f64 <= SCREEN_BYTES),
            Err(e) => assert!(e.contains("shorter"), "{e}"),
        }
    }

    #[test]
    fn missing_clips_leave_the_still_picture() {
        let clip = Clip::load(Path::new("nowhere"), "0123456789abcdef.mp4");
        assert!(clip.is_missing() && clip.bytes().is_empty());
        assert!(Clip::load(Path::new("."), "../secret.mp4").is_missing());
        assert!(Clip::from_bytes(b"not a video".to_vec()).is_err());
    }
}

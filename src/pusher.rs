// Keeps the real screen up to date in the background.
//
// Two threads: one draws frames, one owns the COM port. They're joined by a
// short queue, so a slow or missing screen never freezes the window.

use std::ops::ControlFlow;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::clip::ForScreen;
use crate::render::Renderer;
use crate::sensors::Sensors;
use crate::serial::{self, crop, Connection, ScreenPort, HEIGHT, WIDTH};
use crate::{video, AppConfig, ThemeEntry};

/// One waiting frame is enough: more would only show older readings.
const FRAME_QUEUE_SIZE: usize = 1;
/// A full frame takes about 0.33 s to send, so once a second leaves headroom.
const FRAME_INTERVAL: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
const RETRY: Duration = Duration::from_secs(2);
/// With nothing new to send, ping this often, so the line is never quiet for
/// long. After about 3 seconds of quiet, and every 3 after that, the screen
/// misses whatever arrives in that moment (2 s to 2.95 s: no misses, 3 s: all
/// missed, with pictures and videos). After many misses it locked up until its
/// power was cut. Measured on the real screen, 2026-12-13.
const PING: Duration = Duration::from_secs(1);
/// A playing video that shows no new pictures this long has stopped.
const STALLED: Duration = Duration::from_secs(6);

/// Changes are looked for in squares this size.
const TILE: usize = 24;
/// With more than this percent changed, one full frame is about as quick.
const MOSTLY_CHANGED: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Port released, screen blanked.
    Off,
    /// A new frame every `FRAME_INTERVAL`.
    Live,
    /// Keeps the last live frame on the screen.
    Paused,
    /// One frame from Show once, kept on the screen.
    Single,
}

#[derive(Clone)]
pub struct Status {
    pub mode: Mode,
    /// Set while the COM port is open.
    pub link: Option<(ScreenPort, String)>,
    /// The newest frame has reached the screen.
    pub shown: bool,
    pub frames_sent: u64,
    /// How many of those only sent the parts that changed.
    pub partial_sent: u64,
    pub message: String,
    /// Making or storing a video, which takes a few seconds.
    pub preparing: bool,
}

struct Shared {
    status: Status,
    scene: Option<(ThemeEntry, AppConfig)>,
    draw_once: bool,
    /// Bumped by Stop and Show once, so frames queued before them are dropped.
    generation: u64,
    /// Key of a video that couldn't be played. Its still picture is shown.
    failed_video: Option<String>,
    /// The PC sleeps or the app quits, so the screen is switched off. `mode` keeps what to go back to.
    asleep: bool,
    /// It's really off now, or that failed. Either way, done trying.
    switched_off: bool,
}

impl Shared {
    fn is_on(&self) -> bool {
        self.status.mode != Mode::Off && !self.asleep
    }
}

#[derive(Clone)]
pub struct Pusher(Arc<Mutex<Shared>>);

#[derive(Clone, PartialEq)]
enum Frame {
    /// The whole picture, as RGB.
    Picture(Vec<u8>),
    /// What goes over a playing video, as RGBA.
    Over(ForScreen, Vec<u8>),
}

/// A video on the screen, and how it's doing.
struct Playing {
    updates: u32,
    /// The screen's picture count, and when it last changed.
    count: Option<usize>,
    moved: Instant,
}

impl Playing {
    fn check(&mut self, status: &str) -> Result<(), String> {
        let count = video::rendered(status);
        if count != self.count {
            self.count = count;
            self.moved = Instant::now();
        }
        if self.moved.elapsed() > STALLED {
            return Err(String::from("the video stopped"));
        }
        Ok(())
    }
}

impl Pusher {
    pub fn new(sensors: Sensors) -> Self {
        let pusher = Self(Arc::new(Mutex::new(Shared {
            status: Status {
                mode: Mode::Off,
                link: None,
                shown: false,
                frames_sent: 0,
                partial_sent: 0,
                message: String::from("The screen is off."),
                preparing: false,
            },
            scene: None,
            draw_once: false,
            generation: 0,
            failed_video: None,
            asleep: false,
            switched_off: false,
        })));
        let (tx, rx) = sync_channel(FRAME_QUEUE_SIZE);
        let draw = pusher.clone();
        std::thread::spawn(move || draw.draw_loop(tx, Renderer::new(), sensors));
        let send = pusher.clone();
        std::thread::spawn(move || send.send_loop(rx));
        pusher
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.lock().unwrap()
    }

    pub fn status(&self) -> Status {
        self.lock().status.clone()
    }

    /// The theme and settings to draw. The window calls this on every repaint.
    pub fn set_scene(&self, theme: &ThemeEntry, cfg: &AppConfig) {
        self.lock().scene = Some((theme.clone(), cfg.clone()));
    }

    pub fn start(&self) {
        let mut s = self.lock();
        s.status.mode = Mode::Live;
        s.draw_once = false;
        s.failed_video = None;
    }

    pub fn pause(&self) {
        self.lock().status.mode = Mode::Paused;
    }

    /// Sends the current theme once and leaves it up.
    pub fn upload(&self) {
        let mut s = self.lock();
        s.status.mode = Mode::Single;
        s.status.shown = false;
        s.draw_once = true;
        s.generation += 1;
        s.failed_video = None;
    }

    pub fn stop(&self) {
        let mut s = self.lock();
        s.status.mode = Mode::Off;
        s.status.shown = false;
        s.draw_once = false;
        s.generation += 1;
    }

    /// Stops and waits for the screen to go blank.
    #[cfg(test)]
    pub fn stop_and_wait(&self, limit: Duration) {
        self.stop();
        let start = Instant::now();
        while self.status().link.is_some() && start.elapsed() < limit {
            std::thread::sleep(TICK);
        }
    }

    /// The PC is about to sleep or shut down, or the app quits: switches the
    /// screen off and waits for it.
    pub fn sleep(&self, limit: Duration) {
        {
            let mut s = self.lock();
            s.asleep = true;
            s.switched_off = false;
            s.status.shown = false;
            s.draw_once = false;
            s.generation += 1;
        }
        let start = Instant::now();
        while !self.lock().switched_off && start.elapsed() < limit {
            std::thread::sleep(TICK);
        }
    }

    /// The PC is back, so the screen goes back to what it did.
    #[cfg(windows)]
    pub fn wake(&self) {
        let mut s = self.lock();
        if !s.asleep {
            return; // Windows can say it twice
        }
        s.asleep = false;
        // These two don't draw by themselves, and the screen is black now.
        s.draw_once = matches!(s.status.mode, Mode::Paused | Mode::Single);
    }

    #[cfg(all(windows, test))]
    pub fn is_asleep(&self) -> bool {
        self.lock().asleep
    }

    fn draw_loop(&self, tx: SyncSender<(u64, Frame)>, mut renderer: Renderer, sensors: Sensors) {
        let mut last: Option<Instant> = None;
        loop {
            std::thread::sleep(TICK);
            let (generation, theme, cfg, failed) = {
                let mut s = self.lock();
                let Some((theme, cfg)) = s.scene.clone() else { continue };
                let interval =
                    FRAME_INTERVAL + Duration::from_millis(cfg.extra_delay_ms as u64);
                let due = s.status.mode == Mode::Live
                    && !s.asleep
                    && s.status.link.is_some()
                    && last.is_none_or(|t| t.elapsed() >= interval);
                if !s.draw_once && !due {
                    continue;
                }
                s.draw_once = false;
                (s.generation, theme, cfg, s.failed_video.clone())
            };
            last = Some(Instant::now());
            let data = sensors.read();
            let video = ForScreen::of(&theme, &cfg).filter(|v| failed.as_ref() != Some(&v.key()));
            let frame = match video {
                Some(video) => Frame::Over(video, renderer.render_over(&theme, &cfg, &data)),
                None => Frame::Picture(renderer.render(&theme, &cfg, &data)),
            };
            // If the queue is full, the screen is behind, so skip this frame.
            let _ = tx.try_send((generation, frame));
        }
    }

    fn send_loop(&self, rx: Receiver<(u64, Frame)>) {
        let mut conn: Option<Connection> = None;
        let mut frame: Option<Frame> = None;
        let mut shown = false;
        // What the screen holds now, if known.
        let mut on_screen: Option<Frame> = None;
        let mut playing: Option<Playing> = None;
        let mut brightness_sent: Option<u8> = None;
        let mut last_io = Instant::now();
        loop {
            match rx.recv_timeout(TICK) {
                Ok((generation, new)) => {
                    let mut s = self.lock();
                    if generation == s.generation {
                        // Skip the transfer when nothing changed.
                        if frame.as_ref() != Some(&new) {
                            frame = Some(new);
                            shown = false;
                        }
                        s.status.shown = shown;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let (on, asleep, brightness) = {
                let s = self.lock();
                (s.is_on(), s.asleep, s.scene.as_ref().map(|(_, c)| c.brightness))
            };

            if !on {
                frame = None;
                shown = false;
                on_screen = None;
                if asleep {
                    if self.lock().switched_off {
                        continue;
                    }
                    playing = None;
                    let result = match conn.take() {
                        Some(c) => c.switch_off(),
                        // Without a theme, the window never opened.
                        None if brightness.is_some() => serial::switch_off(),
                        None => Ok(()),
                    };
                    let mut s = self.lock();
                    s.status.message = match result {
                        Ok(()) => String::from("The screen is switched off."),
                        Err(e) => format!("The screen couldn't be switched off: {e}"),
                    };
                    s.status.link = None;
                    s.switched_off = true;
                    continue;
                }
                if let Some(mut c) = conn.take() {
                    let stopped = match playing.take() {
                        Some(_) => c.stop_video(),
                        None => Ok(()),
                    };
                    let black = serial::solid(0, 0, 0);
                    let message = match stopped.and_then(|()| c.send_frame(&black)) {
                        Ok(_) => String::from("The screen is off, and other programs can use it."),
                        Err(e) => format!("Stopped, but the screen wasn't blanked: {e}"),
                    };
                    drop(c);
                    let mut s = self.lock();
                    s.status.message = message;
                    s.status.link = None;
                }
                continue;
            }

            let Some(c) = conn.as_mut() else {
                let result = serial::connect(&mut |line| self.lock().status.message = line);
                match result {
                    Ok(c) => {
                        let mut s = self.lock();
                        s.status.message = format!("Connected on {}.", c.info.port);
                        s.status.link = Some((c.info.clone(), c.reply.clone()));
                        conn = Some(c);
                        shown = false;
                        on_screen = None;
                        playing = None;
                        brightness_sent = None;
                    }
                    Err(e) => {
                        self.lock().status.message = format!("{e} Retrying...");
                        self.wait_while_on(RETRY);
                    }
                }
                continue;
            };

            let result = (|| {
                if let Some(level) = brightness.filter(|b| Some(*b) != brightness_sent) {
                    c.set_brightness(level)?;
                    brightness_sent = Some(level);
                    last_io = Instant::now();
                }
                if let Some(new) = frame.as_ref().filter(|_| !shown) {
                    let old = on_screen.take();
                    let partial = match new {
                        Frame::Picture(rgb) => {
                            if playing.take().is_some() {
                                c.stop_video()?;
                                let text = format!("Connected on {}.", c.info.port);
                                self.lock().status.message = text;
                            }
                            send_picture(c, old.as_ref(), rgb)?
                        }
                        Frame::Over(video, rgba) => match (&old, &mut playing) {
                            (Some(Frame::Over(shown, before)), Some(p)) if shown == video => {
                                let (bytes, status) = c.update_overlay(before, rgba, p.updates)?;
                                p.updates += u32::from(bytes > 0);
                                p.check(&status)?;
                                true
                            }
                            _ => {
                                playing = None;
                                if !self.start_video(c, video)? {
                                    // Failed or no longer wanted: wait for
                                    // the next frame.
                                    frame = None;
                                    last_io = Instant::now();
                                    return Ok(());
                                }
                                let count = video::rendered(&c.start_overlay(rgba)?);
                                playing = Some(Playing { updates: 0, count, moved: Instant::now() });
                                false
                            }
                        },
                    };
                    on_screen = Some(new.clone());
                    shown = true;
                    last_io = Instant::now();
                    let mut s = self.lock();
                    s.status.frames_sent += 1;
                    s.status.partial_sent += u64::from(partial);
                    if s.is_on() && !s.draw_once {
                        s.status.shown = true;
                    }
                } else if last_io.elapsed() >= PING {
                    let status = c.ping()?;
                    if let Some(p) = &mut playing {
                        p.check(&status)?;
                    }
                    last_io = Instant::now();
                }
                Ok::<_, String>(())
            })();
            if let Err(e) = result {
                conn = None;
                {
                    let mut s = self.lock();
                    s.status.link = None;
                    s.status.shown = false;
                    s.status.message = format!("Lost the screen: {e}. Retrying...");
                }
                self.wait_while_on(RETRY);
            }
        }
    }

    /// Puts the video on the screen, unless it's there already, and plays it.
    /// False if that didn't work or isn't wanted anymore. An error means the
    /// screen is gone.
    fn start_video(&self, c: &mut Connection, video: &ForScreen) -> Result<bool, String> {
        let note = |text: String| self.lock().status.message = text;
        let key = video.key();
        self.lock().status.preparing = true;
        let result = self.store_video(c, video, &key, &note).and_then(|name| {
            let Some(name) = name else { return Ok(false) };
            c.play_video(&name)?;
            // Give the player a moment before drawing on top.
            std::thread::sleep(Duration::from_millis(500));
            Ok(true)
        });
        self.lock().status.preparing = false;
        match result {
            Ok(true) => {
                note(format!("Connected on {}. The video is playing.", c.info.port));
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(e) => {
                c.ping()?;
                let mut s = self.lock();
                s.failed_video = Some(key);
                s.status.message = format!("Can't play the video, so its still picture is shown: {e}");
                // Show once draws only one frame, so ask for another.
                s.draw_once = s.status.mode == Mode::Single;
                Ok(false)
            }
        }
    }

    /// The name of the video on the screen. None if it's no longer wanted.
    fn store_video(
        &self,
        c: &mut Connection,
        video: &ForScreen,
        key: &str,
        note: &dyn Fn(String),
    ) -> Result<Option<String>, String> {
        // The name holds the size, so one that was cut short isn't used.
        let name = |size: usize| format!("{}{key}-{size}.mp4", video::OURS);
        let stored = c.stored_videos()?;
        if let Some((found, _)) = stored.iter().find(|(n, size)| *n == name(*size)) {
            return Ok(Some(found.clone()));
        }
        let wanted = || {
            let s = self.lock();
            let now = s.scene.as_ref().and_then(|(theme, cfg)| ForScreen::of(theme, cfg));
            s.is_on() && now.is_some_and(|v| v.key() == key)
        };
        let mut last_io = Instant::now();
        let made = video.make(&mut |part| {
            note(format!("Preparing the video… {:.0}%", part * 100.0));
            if last_io.elapsed() >= PING {
                // If this fails, the next command does too and reports it.
                let _ = c.ping();
                last_io = Instant::now();
            }
            if wanted() { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
        })?;
        let Some(bytes) = made.filter(|_| wanted()) else { return Ok(None) };
        note(String::from("Storing the video on the screen…"));
        c.stop_video()?;
        // Keep earlier ones while they fit, so going back to them is quick.
        let mut used: usize = stored.iter().map(|(_, size)| size).sum();
        for (old, size) in stored.iter().filter(|(n, _)| video::is_ours(n)) {
            if used + bytes.len() > video::MAX_STORED {
                c.delete_video(old)?;
                used -= size;
            }
        }
        let name = name(bytes.len());
        c.store_video(&name, &bytes)?;
        Ok(Some(name))
    }

    /// Sleeps, but returns early when Stop is pressed.
    fn wait_while_on(&self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time && self.lock().is_on() {
            std::thread::sleep(TICK);
        }
    }
}

/// True if only the changed parts had to be sent.
fn send_picture(c: &mut Connection, old: Option<&Frame>, rgb: &[u8]) -> Result<bool, String> {
    let areas = match old {
        Some(Frame::Picture(old)) => changed_areas(old, rgb),
        _ => None,
    };
    let Some(areas) = areas else {
        c.send_frame(rgb)?;
        return Ok(false);
    };
    for [x, y, w, h] in areas {
        c.update_rect(x, y, w, h, &crop(rgb, x, y, w, h))?;
    }
    Ok(true)
}

/// The parts that differ, as x, y, width, height. None if most of it changed.
fn changed_areas(old: &[u8], new: &[u8]) -> Option<Vec<[usize; 4]>> {
    let changed = |x: usize, y: usize| {
        (y..y + TILE).any(|row| {
            let at = (row * WIDTH + x) * 3;
            old[at..at + TILE * 3] != new[at..at + TILE * 3]
        })
    };
    let mut areas: Vec<[usize; 4]> = Vec::new();
    for y in (0..HEIGHT).step_by(TILE) {
        let mut x = 0;
        while x < WIDTH {
            let start = x;
            while x < WIDTH && changed(x, y) {
                x += TILE;
            }
            if x == start {
                x += TILE;
                continue;
            }
            // Same columns as the row above: make that area taller instead.
            let w = x - start;
            match areas.iter_mut().find(|a| a[0] == start && a[2] == w && a[1] + a[3] == y) {
                Some(above) => above[3] += TILE,
                None => areas.push([start, y, w, TILE]),
            }
        }
    }
    let total: usize = areas.iter().map(|a| a[2] * a[3]).sum();
    (total * 100 <= WIDTH * HEIGHT * MOSTLY_CHANGED).then_some(areas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_areas_cover_every_difference_and_little_else() {
        let old = serial::pattern();
        assert_eq!(changed_areas(&old, &old), Some(vec![]));
        let mut new = old.clone();
        for (x, y) in [(0, 0), (479, 479), (30, 100), (50, 100), (30, 130)] {
            new[(y * WIDTH + x) * 3] ^= 0xff;
        }
        let areas = changed_areas(&old, &new).unwrap();
        let mut screen = old.clone();
        for &[x, y, w, h] in &areas {
            let part = crop(&new, x, y, w, h);
            for row in 0..h {
                let at = ((y + row) * WIDTH + x) * 3;
                screen[at..at + w * 3].copy_from_slice(&part[row * w * 3..][..w * 3]);
            }
        }
        assert!(screen == new);
        assert!(areas.iter().map(|a| a[2] * a[3]).sum::<usize>() <= 5 * TILE * TILE);
        assert_eq!(changed_areas(&old, &serial::solid(1, 2, 3)), None);
    }

    /// Needs the real screen and 10 minutes:
    /// `cargo test --release idle -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn stays_connected_while_idle() {
        let p = Pusher::new(Sensors::start());
        p.set_scene(&crate::built_in_themes()[1], &AppConfig::default());
        p.upload();
        let start = Instant::now();
        while !p.status().shown {
            assert!(start.elapsed() < Duration::from_secs(20), "{}", p.status().message);
            std::thread::sleep(TICK);
        }
        let start = Instant::now();
        let mut minute = 0;
        while start.elapsed() < Duration::from_secs(600) {
            let s = p.status();
            let at = start.elapsed().as_secs();
            assert!(s.link.is_some(), "disconnected after {at}s: {}", s.message);
            assert_eq!(s.frames_sent, 1, "frame was sent again after {at}s");
            if at / 60 > minute {
                minute = at / 60;
                println!("{minute} min: still connected");
            }
            std::thread::sleep(TICK);
        }
        p.stop_and_wait(Duration::from_secs(5));
        println!("10 min idle: no disconnects. {}", p.status().message);
    }

    /// Asks for status after different quiet times, with a picture and then with
    /// a video, to find when the screen misses a question. Needs the real screen:
    /// `DP_THEME="My theme" cargo test --release quiet_gaps -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measures_quiet_gaps() {
        let var = |name: &str| std::env::var(name).ok();
        let folder = std::path::PathBuf::from(var("APPDATA").unwrap()).join("DisplayPush");
        let (themes, _) = crate::panel::load_list(&folder.join("themes.json"));
        let wanted = var("DP_THEME").expect("set DP_THEME");
        let theme = themes.into_iter().find(|t| t.name == wanted).expect("no such theme");
        let cfg = AppConfig::default();
        let data = Sensors::start().read();
        let p = Pusher::new(Sensors::start());
        p.lock().scene = Some((theme.clone(), cfg.clone()));
        p.lock().status.mode = Mode::Single; // "wanted", without drawing
        p.lock().asleep = false;
        let video = ForScreen::of(&theme, &cfg).expect("the theme has no video");
        let mut c = serial::connect(&mut |line| println!("{line}")).unwrap();
        c.set_brightness(cfg.brightness).unwrap();
        for with_video in [false, true] {
            if with_video {
                let name = p.store_video(&mut c, &video, &video.key(), &|_| {}).unwrap().unwrap();
                c.play_video(&name).unwrap();
                std::thread::sleep(Duration::from_millis(500));
                c.start_overlay(&Renderer::new().render_over(&theme, &cfg, &data)).unwrap();
            } else {
                c.send_frame(&Renderer::new().render(&theme, &cfg, &data)).unwrap();
            }
            for gap in [1000, 2700, 2800, 2900, 2950, 3000, 3050, 3100, 3200, 3500, 6000, 6050, 9000] {
                let mut missed = 0;
                for _ in 0..5 {
                    std::thread::sleep(Duration::from_millis(gap));
                    if c.ask_once(Duration::from_millis(500)).unwrap().is_empty() {
                        missed += 1;
                        let next = c.ask_once(Duration::from_millis(500)).unwrap();
                        assert!(!next.is_empty(), "missed two in a row");
                    }
                }
                println!("video: {with_video}, {gap} ms quiet: {missed} of 5 missed");
            }
        }
        c.switch_off().unwrap();
    }

    /// Needs the real screen and a lot of time. Shows one of your own themes
    /// and reports every minute. Fails if the connection drops even once. `DP_DELAY`
    /// is the extra delay in milliseconds:
    /// `DP_THEME="My theme" DP_MINUTES=120 cargo test --release for_hours -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn runs_for_hours() {
        let var = |name: &str| std::env::var(name).ok();
        let folder = std::path::PathBuf::from(var("APPDATA").unwrap()).join("DisplayPush");
        let (themes, _) = crate::panel::load_list(&folder.join("themes.json"));
        let wanted = var("DP_THEME").expect("set DP_THEME");
        let theme = themes.into_iter().find(|t| t.name == wanted).expect("no such theme");
        let minutes: u64 = var("DP_MINUTES").map_or(120, |m| m.parse().unwrap());
        let extra_delay_ms = var("DP_DELAY").map_or(0, |d| d.parse().unwrap());
        let cfg = AppConfig { extra_delay_ms, fahrenheit: true, ..AppConfig::default() };
        let p = Pusher::new(Sensors::start());
        p.set_scene(&theme, &cfg);
        p.start();
        let start = Instant::now();
        let (mut last, mut minute, mut lost, mut drops) = (String::new(), 0, None, 0);
        while start.elapsed() < Duration::from_secs(minutes * 60) {
            let s = p.status();
            let at = start.elapsed().as_secs();
            if s.message != last {
                last = s.message.clone();
                println!("{at:6}s {} updates: {last}", s.frames_sent);
            }
            if last.starts_with("Lost") {
                if lost.is_none() {
                    drops += 1;
                    println!("last exchanges:\n{}", serial::trace::recent());
                }
                lost.get_or_insert(Instant::now());
            } else if s.link.is_some() {
                lost = None;
            }
            assert!(lost.is_none_or(|t| t.elapsed().as_secs() < 120), "didn't come back");
            if at / 60 > minute {
                minute = at / 60;
                println!(
                    "{minute:4} min: {} updates, connected: {}, {}",
                    s.frames_sent,
                    s.link.is_some(),
                    serial::trace::minute()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        p.sleep(Duration::from_secs(5)); // switches the screen off
        assert_eq!(drops, 0, "the connection dropped");
    }

    /// Needs the real screen: `cargo test --release photo -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn photo_theme_sends_only_changes() {
        use crate::picture::{BackImage, Picture};
        let file = std::env::temp_dir().join("displaypush-photo-test.png");
        image::RgbImage::from_fn(960, 960, |x, y| {
            image::Rgb([(x / 4) as u8, (y / 4) as u8, ((x ^ y) / 4) as u8])
        })
        .save(&file)
        .unwrap();
        let picture = Picture::import(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let mut theme = crate::built_in_themes().remove(0);
        let all = crate::layout::Classic { ram: true, clock: true, ..Default::default() };
        theme.items = all.items();
        theme.image = Some(BackImage::new(Arc::new(picture)));
        let p = Pusher::new(Sensors::start());
        p.set_scene(&theme, &AppConfig::default());
        p.start();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(90) {
            std::thread::sleep(TICK);
            let s = p.status();
            assert!(s.link.is_some() || start.elapsed().as_secs() < 10, "{}", s.message);
        }
        let s = p.status();
        println!("{} updates, {} of them partial", s.frames_sent, s.partial_sent);
        assert_eq!(s.frames_sent - s.partial_sent, 1, "only the first is a full frame");
        assert!(s.partial_sent > 20);
        p.stop_and_wait(Duration::from_secs(5));
    }

    /// Needs the real screen: `cargo test --release plays_video -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn plays_video_on_the_real_screen() {
        use crate::clip::Clip;
        use crate::picture::{BackImage, Picture};
        // Detailed moving pictures, so the file gets close to the limit.
        let make = |seconds: usize, shift: u32| {
            let mut w = crate::media::Writer::new(640, 480, 5_000_000).unwrap();
            for i in 0..seconds as u32 * 30 {
                let image = image::RgbaImage::from_fn(640, 480, |x, y| {
                    let (a, b) = (x + i * 3 + shift, y + i);
                    image::Rgba([(a / 2) as u8, ((a ^ b) & 0xff) as u8, (b / 2) as u8, 255])
                });
                w.add(image.as_raw()).unwrap();
            }
            let clip = Clip::from_bytes(w.finish().unwrap()).unwrap();
            let still = Arc::new(Picture::none());
            let mut theme = crate::built_in_themes().remove(0);
            theme.image = Some(BackImage { clip: Some(Arc::new(clip)), ..BackImage::new(still) });
            theme
        };
        let (long, short) = (make(15, 0), make(4, 90));
        let plain = crate::built_in_themes().remove(1);
        let cfg = AppConfig::default();
        let p = Pusher::new(Sensors::start());
        let show = |what: &str, theme: &ThemeEntry| {
            let before = p.status().frames_sent;
            p.set_scene(theme, &cfg);
            p.start();
            let start = Instant::now();
            let mut last = String::new();
            loop {
                let s = p.status();
                if s.message != last {
                    last = s.message.clone();
                    if !last.contains('%') {
                        println!("  {:5.1}s {last}", start.elapsed().as_secs_f32());
                    }
                }
                assert!(!last.starts_with("Can't play") && !last.starts_with("Lost"), "{last}");
                let video = theme.image.is_none() || last.contains("is playing");
                if s.frames_sent > before && s.shown && video && !s.preparing {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(90), "{what}: {last}");
                std::thread::sleep(Duration::from_millis(20));
            }
            let took = start.elapsed().as_secs_f32();
            println!("{what}: shown after {took:.1}s");
            took
        };
        show("long clip", &long);
        let before = p.status();
        for _ in 0..300 {
            std::thread::sleep(TICK);
            let s = p.status();
            assert!(s.link.is_some(), "{}", s.message);
        }
        let s = p.status();
        println!("30 s of playing: {} updates", s.frames_sent - before.frames_sent);
        assert_eq!(s.frames_sent - s.partial_sent, 1, "only the first is a full one");
        // A playing video has to stop and switch off before the PC sleeps.
        #[cfg(windows)]
        {
            let start = Instant::now();
            p.sleep(Duration::from_millis(1800));
            println!("video switched off after {:.2}s", start.elapsed().as_secs_f32());
            assert_eq!(p.status().message, "The screen is switched off.", "not in time");
            std::thread::sleep(Duration::from_secs(6));
            p.wake();
            assert!(show("after sleep", &long) < 25.0, "must not be stored twice");
        }
        show("plain theme", &plain);
        assert!(show("long clip again", &long) < 6.0, "must not be stored twice");
        p.stop_and_wait(Duration::from_secs(10));
        println!("{}", p.status().message);
        assert!(show("after Stop", &long) < 12.0, "must not be stored twice");
        show("short clip", &short);
        std::thread::sleep(Duration::from_secs(10));
        show("plain theme", &plain);
        // Stop while one is being prepared.
        let other = make(15, 200);
        p.set_scene(&other, &cfg);
        std::thread::sleep(Duration::from_secs(2));
        let start = Instant::now();
        p.stop_and_wait(Duration::from_secs(20));
        println!("Stop while preparing took {:.1}s: {}", start.elapsed().as_secs_f32(), p.status().message);
        assert!(p.status().link.is_none());
    }

    /// Needs the real screen: `cargo test --release gif_for -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn loops_a_gif_for_ten_minutes() {
        use crate::{clip::Clip, picture::BackImage};
        let file = std::env::temp_dir().join("displaypush-loop-test.gif");
        std::fs::write(&file, crate::media::tests::test_gif(200, 200, 20, 100)).unwrap();
        let (still, clip) = Clip::part(&file, 0.0, 2.0).make(&mut |_| {}).unwrap();
        std::fs::remove_file(&file).unwrap();
        let mut theme = crate::built_in_themes().remove(0);
        let image = BackImage::new(Arc::new(still));
        theme.image = Some(BackImage { clip: Some(Arc::new(clip)), ..image });
        let p = Pusher::new(Sensors::start());
        p.set_scene(&theme, &AppConfig::default());
        p.start();
        let start = Instant::now();
        while !p.status().message.contains("is playing") {
            assert!(start.elapsed() < Duration::from_secs(60), "{}", p.status().message);
            std::thread::sleep(TICK);
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(600) {
            std::thread::sleep(TICK);
            let s = p.status();
            let at = start.elapsed().as_secs();
            assert!(s.link.is_some() && s.message.contains("is playing"), "{at}s: {}", s.message);
        }
        let s = p.status();
        println!("10 min: {} updates, {} full", s.frames_sent, s.frames_sent - s.partial_sent);
        assert_eq!(s.frames_sent - s.partial_sent, 1, "never started over");
        p.stop_and_wait(Duration::from_secs(10));
    }

    /// Needs the real screen: `cargo test --release drives -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn drives_the_real_screen() {
        let themes = crate::built_in_themes();
        let mut cfg = AppConfig::default();
        let p = Pusher::new(Sensors::start());
        let wait = |what: &str, done: &dyn Fn(&Status) -> bool| {
            let start = Instant::now();
            while !done(&p.status()) {
                let s = p.status();
                assert!(start.elapsed() < Duration::from_secs(30), "{what}: {}", s.message);
                std::thread::sleep(TICK);
            }
            println!("{what}: ok after {:.1}s", start.elapsed().as_secs_f32());
        };

        p.set_scene(&themes[1], &cfg);
        p.upload();
        wait("upload", &|s| s.shown && s.frames_sent == 1);
        std::thread::sleep(Duration::from_secs(12)); // long enough for 3 pings
        assert_eq!(p.status().frames_sent, 1);
        assert!(p.status().link.is_some(), "{}", p.status().message);

        p.start();
        let start = Instant::now();
        for n in 2..=6u64 {
            p.set_scene(&themes[n as usize], &cfg);
            wait("live frame", &|s| s.frames_sent >= n);
        }
        println!("  {:.2} frames/s", 5.0 / start.elapsed().as_secs_f32());

        p.pause();
        std::thread::sleep(Duration::from_secs(2));
        let held = p.status().frames_sent;
        cfg.brightness = 255;
        p.set_scene(&themes[7], &cfg);
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(p.status().frames_sent, held, "paused must hold the frame");

        // Sleep switches it off, and waking brings it back.
        #[cfg(windows)]
        {
            let start = Instant::now();
            p.sleep(Duration::from_millis(1800));
            println!("switched off after {:.2}s", start.elapsed().as_secs_f32());
            assert_eq!(p.status().message, "The screen is switched off.", "not in time");
            std::thread::sleep(Duration::from_secs(6));
            assert!(p.status().link.is_none(), "must stay off");
            assert!(serial::scan().unwrap().iter().all(|s| s.state == serial::PortState::Asleep));
            p.wake();
            wait("wake while paused", &|s| s.shown && s.frames_sent == held + 1);
            assert_eq!(p.status().mode, Mode::Paused);
        }

        p.start();
        wait("resume", &|s| s.frames_sent > held + 1);
        p.stop();
        wait("stop", &|s| s.link.is_none());
        println!("{}", p.status().message);
        assert!(p.status().message.starts_with("The screen is off"));
        // The port is free again.
        serial::probe(&mut |_| {}).unwrap();
    }
}

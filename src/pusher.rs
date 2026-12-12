// Keeps the real screen up to date in the background.
//
// Two threads: one draws frames, one owns the COM port. They're joined by a
// short queue, so a slow or missing screen never freezes the window.

use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::render::Renderer;
use crate::sensors::Sensors;
use crate::serial::{self, crop, Connection, ScreenPort, HEIGHT, WIDTH};
use crate::{AppConfig, ThemeEntry};

/// One waiting frame is enough: more would only show older readings.
const FRAME_QUEUE_SIZE: usize = 1;
/// A full frame takes about 0.33 s to send, so once a second leaves headroom.
const FRAME_INTERVAL: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
const RETRY: Duration = Duration::from_secs(2);
/// With nothing new to draw, ping this often to notice an unplugged screen.
const PING: Duration = Duration::from_secs(3);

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
    /// One frame from Upload, kept on the screen.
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
}

struct Shared {
    status: Status,
    scene: Option<(ThemeEntry, AppConfig)>,
    draw_once: bool,
    /// Bumped by Stop and Upload, so frames queued before them are dropped.
    generation: u64,
}

#[derive(Clone)]
pub struct Pusher(Arc<Mutex<Shared>>);

type Frame = (u64, Vec<u8>);

impl Pusher {
    pub fn new(sensors: Sensors) -> Self {
        let pusher = Self(Arc::new(Mutex::new(Shared {
            status: Status {
                mode: Mode::Off,
                link: None,
                shown: false,
                frames_sent: 0,
                partial_sent: 0,
                message: String::from("Press Start to show the theme on the screen."),
            },
            scene: None,
            draw_once: false,
            generation: 0,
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
    }

    pub fn stop(&self) {
        let mut s = self.lock();
        s.status.mode = Mode::Off;
        s.status.shown = false;
        s.draw_once = false;
        s.generation += 1;
    }

    /// Stops and waits for the screen to go blank, for use on exit.
    pub fn stop_and_wait(&self, limit: Duration) {
        self.stop();
        let start = Instant::now();
        while self.status().link.is_some() && start.elapsed() < limit {
            std::thread::sleep(TICK);
        }
    }

    fn draw_loop(&self, tx: SyncSender<Frame>, mut renderer: Renderer, sensors: Sensors) {
        let mut last: Option<Instant> = None;
        loop {
            std::thread::sleep(TICK);
            let (generation, theme, cfg) = {
                let mut s = self.lock();
                let Some((theme, cfg)) = s.scene.clone() else { continue };
                let interval =
                    FRAME_INTERVAL + Duration::from_millis(cfg.extra_delay_ms as u64);
                let due = s.status.mode == Mode::Live
                    && s.status.link.is_some()
                    && last.is_none_or(|t| t.elapsed() >= interval);
                if !s.draw_once && !due {
                    continue;
                }
                s.draw_once = false;
                (s.generation, theme, cfg)
            };
            last = Some(Instant::now());
            let rgb = renderer.render(&theme, &cfg, &sensors.read());
            // If the queue is full, the screen is behind, so skip this frame.
            let _ = tx.try_send((generation, rgb));
        }
    }

    fn send_loop(&self, rx: Receiver<Frame>) {
        let mut conn: Option<Connection> = None;
        let mut frame: Option<Vec<u8>> = None;
        let mut shown = false;
        // What the screen holds now, if known.
        let mut on_screen: Option<Vec<u8>> = None;
        let mut brightness_sent: Option<u8> = None;
        let mut last_io = Instant::now();
        loop {
            match rx.recv_timeout(TICK) {
                Ok((generation, rgb)) => {
                    let mut s = self.lock();
                    if generation == s.generation {
                        // Skip the transfer when nothing changed.
                        if frame.as_ref() != Some(&rgb) {
                            frame = Some(rgb);
                            shown = false;
                        }
                        s.status.shown = shown;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let (mode, brightness) = {
                let s = self.lock();
                (s.status.mode, s.scene.as_ref().map(|(_, c)| c.brightness))
            };

            if mode == Mode::Off {
                frame = None;
                shown = false;
                on_screen = None;
                if let Some(mut c) = conn.take() {
                    let message = match c.send_frame(&serial::solid(0, 0, 0)) {
                        Ok(_) => String::from("Stopped. Screen blanked and COM port released."),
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
                if let Some(rgb) = frame.as_ref().filter(|_| !shown) {
                    let areas = on_screen.take().and_then(|old| changed_areas(&old, rgb));
                    let partial = areas.is_some();
                    match areas {
                        Some(areas) => {
                            for [x, y, w, h] in areas {
                                c.update_rect(x, y, w, h, &crop(rgb, x, y, w, h))?;
                            }
                        }
                        None => {
                            c.send_frame(rgb)?;
                        }
                    }
                    on_screen = Some(rgb.clone());
                    shown = true;
                    last_io = Instant::now();
                    let mut s = self.lock();
                    s.status.frames_sent += 1;
                    s.status.partial_sent += u64::from(partial);
                    if s.status.mode != Mode::Off && !s.draw_once {
                        s.status.shown = true;
                    }
                } else if last_io.elapsed() >= PING {
                    c.ping()?;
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

    /// Sleeps, but returns early when Stop is pressed.
    fn wait_while_on(&self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time && self.status().mode != Mode::Off {
            std::thread::sleep(TICK);
        }
    }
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
                assert!(start.elapsed() < Duration::from_secs(20), "{what}: {}", s.message);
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

        p.start();
        wait("resume", &|s| s.frames_sent > held);
        p.stop();
        wait("stop", &|s| s.link.is_none());
        println!("{}", p.status().message);
        assert!(p.status().message.starts_with("Stopped. "));
        // The port is free again.
        serial::probe(&mut |_| {}).unwrap();
    }
}

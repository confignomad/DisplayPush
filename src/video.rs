// Video kept in the screen's own storage and played by the screen itself.
//
// A full-screen video is too much for the USB link (see docs/speed-test.md),
// so it's stored on the screen once. Live readings go on top as an overlay.
//
// Where the protocol values come from: the command numbers, field order and
// limits are facts observed by others on this model and described in
// github.com/mathoudebine/turing-smart-screen-python pull requests 348 and
// 1150 (GPL-3.0). Only those facts were used. No code was copied, and the
// code below is our own.
//
// Facts worth knowing:
//   * The folder holds about 1.2 MB. A file that doesn't fit is cut short
//     without an error.
//   * "Play" reports success even when the file doesn't exist.
//   * Listing a folder that doesn't exist creates it.

use std::time::{Duration, Instant};

use crate::serial::{self, Connection, HEIGHT, WIDTH};

const FOLDER: &str = "/root/video/";
/// Only files with this start are ever replaced or deleted.
pub const OURS: &str = "displaypush-";
/// For all files together, a little under what the folder holds.
pub const MAX_STORED: usize = 1_100_000;

const LIST: u8 = 0x65;
const DELETE: u8 = 0x66;
const SIZE: u8 = 0x6e;
const STORE: u8 = 0x6f;
const PLAY: u8 = 0x78;
const STOP: [u8; 7] = [0x79, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01];
const OVERLAY_START: [u8; 6] = [0xca, 0xef, 0x69, 0x00, 0x0e, 0x10];
const OVERLAY_VISIBLE: [u8; 4] = [0xd0, 0xef, 0x69, 0x00]; // + 3-byte size
const OVERLAY_UPDATE: [u8; 4] = [0xcc, 0xef, 0x69, 0x00]; // + 3-byte size, 3 zeros, 4-byte count, 4-byte map size
const LOOK_UP_TRIES: u32 = 4;
const STORE_TIMEOUT: Duration = Duration::from_secs(20);

/// A command about one path: number, EF 69 00, 3-byte length, 3 zeros, path.
fn path_command(number: u8, path: &str) -> Vec<u8> {
    let mut out = vec![number, 0xef, 0x69, 0x00];
    out.extend_from_slice(&(path.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(&[0; 3]);
    out.extend_from_slice(path.as_bytes());
    out
}

/// The names in a listing such as "result:dir:file:a.mp4/b.mp4/".
fn names(reply: &str) -> Option<Vec<String>> {
    let (_, files) = reply.split_once("file:")?;
    Some(files.split('/').filter(|n| !n.is_empty()).map(String::from).collect())
}

/// The first number in a reply.
fn number(reply: &str) -> Option<usize> {
    let digits = reply.split(|c: char| !c.is_ascii_digit()).find(|d| !d.is_empty())?;
    digits.parse().ok()
}

pub fn is_ours(name: &str) -> bool {
    name.starts_with(OURS)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}

/// Pictures shown since the last full one, from "needReSend:0|renderCnt:12".
pub fn rendered(status: &str) -> Option<usize> {
    number(status.split_once("renderCnt:")?.1)
}

/// Runs of pixels that aren't fully transparent: start (3 bytes), length (2).
fn visible_map(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (y, row) in rgba.chunks_exact(WIDTH * 4).enumerate() {
        for (start, len) in runs(WIDTH, |x| row[x * 4 + 3] > 0) {
            add_run(&mut out, y * WIDTH + start, len);
        }
    }
    if out.is_empty() {
        add_run(&mut out, 0, 1); // the screen wants at least one
    }
    out
}

fn add_run(out: &mut Vec<u8>, start: usize, len: usize) {
    out.extend_from_slice(&(start as u32).to_be_bytes()[1..]);
    out.extend_from_slice(&(len as u16).to_be_bytes());
}

fn runs(width: usize, wanted: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for x in (0..width).filter(|x| wanted(*x)) {
        match out.last_mut() {
            Some((start, len)) if *start + *len == x => *len += 1,
            _ => out.push((x, 1)),
        }
    }
    out
}

/// Overlay pixels are B, G, R with 4 bits of opacity in B's and G's low bits.
fn overlay_pixel(p: &[u8]) -> [u8; 3] {
    let a = p[3] >> 4;
    [(p[2] & 0xfc) | (a >> 2), (p[1] & 0xfc) | (a & 3), p[0]]
}

/// The pixels that differ, in the same runs a partial update uses.
fn overlay_changes(old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let rows = old.chunks_exact(WIDTH * 4).zip(new.chunks_exact(WIDTH * 4));
    for (y, (a, b)) in rows.enumerate() {
        for (start, len) in runs(WIDTH, |x| a[x * 4..][..4] != b[x * 4..][..4]) {
            add_run(&mut out, y * WIDTH + start, len);
            out.extend(b[start * 4..][..len * 4].chunks_exact(4).flat_map(overlay_pixel));
        }
    }
    out
}

impl Connection {
    /// Asks something that changes nothing. The screen sometimes skips a
    /// request, so these are safe to repeat.
    fn look_up(&mut self, command: &[u8]) -> Result<String, String> {
        for _ in 0..LOOK_UP_TRIES {
            let reply = self.ask(command, Duration::from_secs(1))?;
            if !reply.is_empty() {
                return Ok(reply);
            }
            self.ignored += 1;
        }
        Ok(String::new())
    }

    /// Names and sizes of the videos on the screen.
    pub fn stored_videos(&mut self) -> Result<Vec<(String, usize)>, String> {
        let reply = self.look_up(&path_command(LIST, FOLDER))?;
        let found = names(&reply)
            .ok_or_else(|| format!("the screen didn't list its videos: {reply:?}"))?;
        found.into_iter().map(|n| self.video_size(&n).map(|size| (n, size))).collect()
    }

    /// 0 if there's no such file.
    fn video_size(&mut self, name: &str) -> Result<usize, String> {
        let reply = self.look_up(&path_command(SIZE, &format!("{FOLDER}{name}")))?;
        number(&reply).ok_or_else(|| format!("the screen gave no size for {name}: {reply:?}"))
    }

    pub fn delete_video(&mut self, name: &str) -> Result<(), String> {
        if !is_ours(name) {
            return Err(format!("{name} wasn't made by DisplayPush, so it stays"));
        }
        self.ask(&path_command(DELETE, &format!("{FOLDER}{name}")), Duration::from_millis(500))?;
        match self.video_size(name)? {
            0 => Ok(()),
            _ => Err(format!("the screen didn't delete {name}")),
        }
    }

    /// Stores a new file and checks that all of it arrived.
    pub fn store_video(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        if !is_ours(name) || data.is_empty() {
            return Err(format!("can't store {name} ({} bytes)", data.len()));
        }
        let stored = self.stored_videos()?;
        if stored.iter().any(|(n, _)| n == name) {
            return Err(format!("{name} is already on the screen"));
        }
        let used: usize = stored.iter().map(|(_, size)| size).sum();
        if used + data.len() > MAX_STORED {
            return Err(format!(
                "not enough room on the screen: {used} bytes used, {} needed, {MAX_STORED} at most",
                data.len()
            ));
        }
        let mut command = path_command(STORE, &format!("{FOLDER}{name}"));
        command.extend_from_slice(&(data.len() as u32).to_le_bytes());
        self.send_command(&command)?;
        self.send_data(data)?;
        let start = Instant::now();
        let mut reply = String::new();
        while !reply.contains("file_rev_done") && start.elapsed() < STORE_TIMEOUT {
            reply += &self.listen(Duration::from_secs(1))?;
        }
        self.listen(Duration::from_secs(1))?; // another message may follow
        let size = self.video_size(name)?;
        if size != data.len() {
            let gone = self.delete_video(name);
            return Err(format!(
                "only {size} of {} bytes were stored (reply {reply:?}, removed: {gone:?})",
                data.len()
            ));
        }
        Ok(())
    }

    /// Loops a stored video until something else is shown.
    pub fn play_video(&mut self, name: &str) -> Result<(), String> {
        if self.video_size(name)? == 0 {
            return Err(format!("{name} isn't on the screen"));
        }
        let reply = self.ask(&path_command(PLAY, &format!("{FOLDER}{name}")), Duration::from_secs(3))?;
        if reply.contains("play_video_success") {
            Ok(())
        } else {
            Err(format!("the screen didn't play {name}: {reply:?}"))
        }
    }

    pub fn stop_video(&mut self) -> Result<(), String> {
        self.ask(&STOP, Duration::from_millis(500)).map(|_| ())
    }

    /// Puts an RGBA picture over the video. Returns the screen's status.
    pub fn start_overlay(&mut self, rgba: &[u8]) -> Result<String, String> {
        if rgba.len() != WIDTH * HEIGHT * 4 {
            return Err(format!("Overlay is {} bytes, expected 480x480 RGBA", rgba.len()));
        }
        self.begin_picture()?;
        self.send_command(&OVERLAY_START)?;
        let bgra: Vec<u8> =
            rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        self.send_data(&bgra)?;
        self.listen(Duration::from_secs(2))?;
        let mut map = visible_map(rgba);
        map.extend_from_slice(&[0x00, 0xef, 0x69]);
        let mut command = OVERLAY_VISIBLE.to_vec();
        command.extend_from_slice(&(map.len() as u32).to_be_bytes()[1..]);
        self.send_command(&command)?;
        self.send_data(&map)?;
        self.listen(Duration::from_millis(200))?;
        self.accepted()
    }

    /// Sends what changed. `count` is how many updates went out since
    /// `start_overlay`. Returns how many bytes it took, and the screen's status.
    pub fn update_overlay(&mut self, old: &[u8], new: &[u8], count: u32) -> Result<(usize, String), String> {
        let mut data = overlay_changes(old, new);
        if data.is_empty() {
            return Ok((0, self.accepted()?));
        }
        let map = visible_map(new);
        data.extend_from_slice(&map);
        data.extend_from_slice(&[0xef, 0x69]);
        let mut command = OVERLAY_UPDATE.to_vec();
        command.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        command.extend_from_slice(&[0; 3]);
        command.extend_from_slice(&count.to_be_bytes());
        command.extend_from_slice(&(map.len() as u32).to_be_bytes());
        self.send_command(&command)?;
        self.send_data(&data)?;
        Ok((data.len(), self.accepted()?))
    }

    fn accepted(&mut self) -> Result<String, String> {
        let status = self.ping()?;
        if status.starts_with("needReSend:0") {
            Ok(status)
        } else {
            Err(format!("the screen refused the overlay: {status:?}"))
        }
    }
}

fn show_list(title: &str, list: &[(String, usize)]) {
    println!("  {title}: {} file(s)", list.len());
    for (name, size) in list {
        println!("    {name}  {size} bytes");
    }
}

/// `displaypush --video-list`: shows what's stored, and changes nothing.
pub fn run_list_cli() -> i32 {
    finish(serial::connect(&mut |line| println!("  {line}")).and_then(|mut screen| {
        let list = screen.stored_videos()?;
        show_list("On the screen", &list);
        Ok(())
    }))
}

/// `displaypush --video-test clip.mp4`: stores the clip, plays it with a
/// moving overlay, and removes it again, also if a step fails.
pub fn run_test_cli(file: &std::path::Path, seconds: u64) -> i32 {
    const NAME: &str = "displaypush-test.mp4";
    let result = (|| {
        let data = std::fs::read(file).map_err(|e| format!("Can't read the clip: {e}"))?;
        let mut screen = serial::connect(&mut |line| println!("  {line}"))?;
        let before = screen.stored_videos()?;
        show_list("Before", &before);
        let start = Instant::now();
        screen.store_video(NAME, &data)?;
        println!("  Stored {} bytes in {:.1}s", data.len(), start.elapsed().as_secs_f32());
        let played = play_test(&mut screen, NAME, seconds);
        // Leave the screen as it was, whatever happened.
        let stopped = screen.stop_video();
        let deleted = screen.delete_video(NAME);
        let blank = screen.send_frame(&serial::solid(0, 0, 0)).map(|_| ());
        let after = screen.stored_videos()?;
        show_list("After", &after);
        played.and(stopped).and(deleted).and(blank)?;
        if before != after {
            return Err(String::from("the stored files aren't the same as before"));
        }
        Ok(())
    })();
    finish(result)
}

fn play_test(screen: &mut Connection, name: &str, seconds: u64) -> Result<(), String> {
    screen.play_video(name)?;
    std::thread::sleep(Duration::from_secs(1));
    let rate = |screen: &mut Connection, what: &str| -> Result<(), String> {
        let first = screen.ping()?;
        let start = Instant::now();
        std::thread::sleep(Duration::from_secs(5));
        let last = screen.ping()?;
        match (rendered(&first), rendered(&last)) {
            (Some(a), Some(b)) => {
                let per_second = b.saturating_sub(a) as f32 / start.elapsed().as_secs_f32();
                println!("  {what}: {per_second:.1} pictures a second ({first} -> {last})");
            }
            _ => println!("  {what}: no count ({first} -> {last})"),
        }
        Ok(())
    };
    rate(screen, "Video only")?;

    let mut shown = test_overlay(0);
    println!("  Overlay: {}", screen.start_overlay(&shown)?);
    rate(screen, "Video with a still overlay")?;

    let (start, first) = (Instant::now(), screen.ping()?);
    let (mut count, mut bytes, mut slowest) = (0u32, 0usize, Duration::ZERO);
    while start.elapsed() < Duration::from_secs(seconds) {
        let next = test_overlay(count as usize + 1);
        let sent = Instant::now();
        bytes += screen.update_overlay(&shown, &next, count)?.0;
        slowest = slowest.max(sent.elapsed());
        shown = next;
        count += 1;
        std::thread::sleep(Duration::from_millis(500));
    }
    let last = screen.ping()?;
    let pictures = rendered(&last).zip(rendered(&first)).map(|(b, a)| b.saturating_sub(a));
    println!(
        "  {count} overlay updates, {} bytes each, slowest {} ms; {:.1} pictures a second",
        bytes / count.max(1) as usize,
        slowest.as_millis(),
        pictures.unwrap_or(0) as f32 / start.elapsed().as_secs_f32()
    );
    Ok(())
}

/// A solid white bar that grows, over a half-transparent black band.
fn test_overlay(step: usize) -> Vec<u8> {
    let mut out = vec![0; WIDTH * HEIGHT * 4];
    let bar = 120 + (step * 12) % 240;
    for y in 220..260 {
        for x in 110..370 {
            let white = (230..250).contains(&y) && (120..bar).contains(&x);
            let pixel = if white { [255, 255, 255, 255] } else { [0, 0, 0, 128] };
            out[(y * WIDTH + x) * 4..][..4].copy_from_slice(&pixel);
        }
    }
    out
}

fn finish(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => {
            println!("RESULT: OK");
            0
        }
        Err(e) => {
            println!("RESULT: FAILED - {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_replies() {
        let c = path_command(LIST, "/a/");
        assert_eq!(c, [0x65, 0xef, 0x69, 0, 0, 0, 3, 0, 0, 0, b'/', b'a', b'/']);
        assert_eq!(names("result:dir:file:a.mp4/b.mp4/").unwrap(), ["a.mp4", "b.mp4"]);
        assert!(names("result:dir:file:").unwrap().is_empty());
        assert!(names("").is_none());
        assert_eq!(number("size 1234 ok"), Some(1234));
        assert_eq!(rendered("needReSend:0|renderCnt:57"), Some(57));
    }

    #[test]
    fn only_our_own_files_can_be_deleted() {
        assert!(is_ours("displaypush-test.mp4"));
        for name in ["theme.mp4", "", "../displaypush-x", "displaypush-/../a.mp4"] {
            assert!(!is_ours(name), "{name}");
        }
    }

    #[test]
    fn overlay_sends_only_what_changed() {
        let old = vec![0; WIDTH * HEIGHT * 4];
        assert!(overlay_changes(&old, &old).is_empty());
        assert_eq!(visible_map(&old), [0, 0, 0, 0, 1]);
        let mut new = old.clone();
        let at = (2 * WIDTH + 5) * 4;
        new[at..at + 8].copy_from_slice(&[255, 255, 255, 255, 8, 16, 32, 128]);
        // Pixel 965, two wide; full opacity is 15, half is 8.
        let run = [0, 0x03, 0xc5, 0, 2];
        assert_eq!(overlay_changes(&old, &new), [&run[..], &[255, 255, 255, 34, 16, 8]].concat());
        assert_eq!(visible_map(&new), run);
    }
}

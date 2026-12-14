// Serial link to 2.1" round USB screens that use the "revision C" protocol.
//
// Finds the screen, wakes it, says hello and sends full frames.
//
// Where the protocol values come from (no GPL code was used):
//   * USB IDs 1D6B:0121 and 1A86:CA21: as Windows lists the real screen,
//     2026-12-12.
//   * HELLO bytes, 250-byte blocks, 115200 8N1 with DTR and RTS on:
//     github.com/usausa/turing-smart-screen (MIT, (c) 2021 machi_pon),
//     TuringSmartScreenLib/RevisionC.cs, commit 99a8532.
//   * Full-frame and brightness command bytes, their order and the 4-byte B,G,R,FF pixels:
//     the same RevisionC.cs. It drives an 800x480 panel and sends size 0x1770
//     (800*480*4/256). Ours is 480*480*4/256 = 0x0E10. The real screen accepts
//     it and answers "needReSend:0".
//   * Partial updates (UPDATE_BITMAP, 3-byte pixels, a 5-byte header on each
//     row, the EF 69 ending): the same RevisionC.cs. A row's header holds its
//     start pixel, counted with our 480-pixel width instead of 800.
//   * Switching off (SWITCH_OFF, after STOP_MEDIA): command numbers described in
//     github.com/mathoudebine/turing-smart-screen-python (GPL-3.0). Only those
//     facts were used, no code. On the real screen, 2026-12-12: the awake port
//     goes away after 3 s, and opening the sleep port brings it back in 7 s.
//   * 23-byte reply starting with "chs_": read from the real screen.

use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serialport::{ClearBuffer, SerialPort, SerialPortType};

const BAUD: u32 = 115_200;
const BLOCK: usize = 250;
const HELLO: [u8; 12] = [
    0x01, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0xc5, 0xd3,
];
const START_DISPLAY: [u8; BLOCK] = [0x2c; BLOCK];
const DISPLAY_BITMAP: [u8; 4] = [0xc8, 0xef, 0x69, 0x00]; // + 2-byte size
const PRE_UPDATE: [u8; 7] = [0x86, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01];
// Followed by the level byte.
const SET_BRIGHTNESS: [u8; 10] = [0x7b, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00];
const QUERY_STATUS: [u8; 7] = [0xcf, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01];
const STOP_MEDIA: [u8; 7] = [0x96, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01];
const SWITCH_OFF: [u8; 7] = [0x83, 0xef, 0x69, 0x00, 0x00, 0x00, 0x01];
const UPDATE_BITMAP: [u8; 5] = [0xcc, 0xef, 0x69, 0x00, 0x00]; // + 2-byte size, 3 zeros, 4-byte count
const UPDATE_END: [u8; 2] = [0xef, 0x69];
/// The documented size field is 2 bytes, so bigger areas go out in strips.
const UPDATE_MAX: usize = 0xffff;
pub const WIDTH: usize = 480;
pub const HEIGHT: usize = 480;
const FRAME_BYTES: usize = WIDTH * HEIGHT * 4;
const STATUS_TRIES: u32 = 3;
const STATUS_REPLY_MAX: usize = 1024;
/// Listings are padded with zeros far past the size of a status reply.
const LONG_REPLY_MAX: usize = 256 * 1024;
/// A reply is over once the line has been quiet this long.
const REPLY_GAP: Duration = Duration::from_millis(30);
const HELLO_REPLY_LEN: usize = 23;
const HELLO_TRIES: u32 = 5;
const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// It starts in about 7 seconds, but ignores the signal while it's still
/// switching off. So after this long, signal again.
const WAKE_AGAIN: Duration = Duration::from_secs(9);
const WAKE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortState {
    Awake,
    Asleep,
}

impl PortState {
    pub fn label(self) -> &'static str {
        match self {
            PortState::Awake => "awake (takes commands)",
            PortState::Asleep => "sleep/wake port",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenPort {
    pub port: String,
    pub vid: u16,
    pub pid: u16,
    pub serial: String,
    pub state: PortState,
}

impl ScreenPort {
    pub fn usb_id(&self) -> String {
        format!("{:04X}:{:04X}", self.vid, self.pid)
    }
}

fn classify(vid: u16, pid: u16) -> Option<PortState> {
    match (vid, pid) {
        (0x1d6b, 0x0121) => Some(PortState::Awake),
        (0x1a86, 0xca21) => Some(PortState::Asleep),
        _ => None,
    }
}

/// Lists the screen's COM ports, awake first. Doesn't open anything.
pub fn scan() -> Result<Vec<ScreenPort>, String> {
    let ports =
        serialport::available_ports().map_err(|e| format!("Can't list COM ports: {e}"))?;
    let mut found: Vec<ScreenPort> = ports
        .into_iter()
        .filter_map(|p| {
            let SerialPortType::UsbPort(usb) = p.port_type else {
                return None;
            };
            Some(ScreenPort {
                state: classify(usb.vid, usb.pid)?,
                port: p.port_name,
                vid: usb.vid,
                pid: usb.pid,
                serial: usb.serial_number.unwrap_or_default(),
            })
        })
        .collect();
    found.sort_by_key(|p| p.state == PortState::Asleep);
    Ok(found)
}

fn awake_port() -> Result<Option<ScreenPort>, String> {
    Ok(scan()?.into_iter().find(|p| p.state == PortState::Awake))
}

fn open(name: &str) -> Result<Box<dyn SerialPort>, String> {
    let mut port = serialport::new(name, BAUD)
        .timeout(READ_TIMEOUT)
        .dtr_on_open(true)
        .open()
        .map_err(|e| {
            // "No device" is also what Windows' "access denied" turns into. Any
            // other error means the screen's USB side is stuck, which happened
            // after the PC slept (2026-12-12). Cutting its power gets it going again.
            let fix = match e.kind() {
                serialport::ErrorKind::NoDevice => "If another program is using the screen, close it.",
                _ => "The screen is stuck. Unplug it for 10 seconds. If it's inside the PC, shut down and \
                      switch off the power supply for 30 seconds.",
            };
            format!("Can't open {name}: {}. {fix}", e.to_string().trim_end_matches(['.', '\r', '\n', ' ']))
        })?;
    port.write_request_to_send(true)
        .map_err(|e| format!("Can't set RTS on {name}: {e}"))?;
    Ok(port)
}

/// Commands go out zero-padded to a multiple of 250 bytes.
fn pad_command(cmd: &[u8]) -> Vec<u8> {
    let mut out = cmd.to_vec();
    out.resize(cmd.len().div_ceil(BLOCK) * BLOCK, 0);
    out
}

fn printable(raw: &[u8]) -> String {
    raw.iter()
        .filter(|b| b.is_ascii_graphic() || **b == b' ')
        .map(|b| *b as char)
        .collect()
}

fn read_reply(port: &mut dyn SerialPort) -> Result<Vec<u8>, String> {
    let mut buf = [0u8; HELLO_REPLY_LEN];
    let mut n = 0;
    while n < buf.len() {
        match port.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(got) => n += got,
            Err(e) if e.kind() == ErrorKind::TimedOut => break,
            Err(e) => return Err(format!("Read failed: {e}")),
        }
    }
    Ok(buf[..n].to_vec())
}

fn hello(port: &mut dyn SerialPort, log: &mut dyn FnMut(String)) -> Result<String, String> {
    let packet = pad_command(&HELLO);
    for attempt in 1..=HELLO_TRIES {
        port.clear(ClearBuffer::Input)
            .map_err(|e| format!("Can't flush input: {e}"))?;
        port.write_all(&packet)
            .map_err(|e| match e.kind() {
                // It can still play its video like this (2026-12-13).
                ErrorKind::TimedOut | ErrorKind::Other => format!(
                    "The screen has stopped listening ({e}). Unplug it for 30 seconds. If it's inside the PC, \
                     shut down and switch off the power supply for 30 seconds. A restart isn't enough."
                ),
                _ => format!("HELLO write failed: {e}"),
            })?;
        let raw = read_reply(port)?;
        let text = printable(&raw);
        log(format!(
            "HELLO try {attempt}/{HELLO_TRIES}: {} bytes back, text {text:?}",
            raw.len()
        ));
        if let Some(at) = text.find("chs_") {
            return Ok(text[at..].to_string());
        }
        // An empty read already waited for the timeout.
        if !raw.is_empty() {
            log(format!("  raw bytes: {raw:02x?}"));
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Err(String::from(
        "The port opened, but no \"chs_\" reply came back. Unplug the screen, plug it back in and try again.",
    ))
}

fn wake(asleep: &ScreenPort, log: &mut dyn FnMut(String)) -> Result<ScreenPort, String> {
    log(format!("Switching the screen on through {}. This takes about 10 seconds...", asleep.port));
    // Opening is the wake signal. The port may vanish while we hold it.
    let signal = || {
        let held = open(&asleep.port)?;
        std::thread::sleep(Duration::from_secs(1));
        drop(held);
        Ok::<_, String>(Instant::now())
    };
    let mut signaled = signal()?;

    let start = Instant::now();
    while start.elapsed() < WAKE_TIMEOUT {
        if signaled.elapsed() > WAKE_AGAIN {
            signaled = signal()?;
        }
        if let Some(p) = awake_port()? {
            log(format!("Awake after {:.1}s on {}", start.elapsed().as_secs_f32(), p.port));
            // Let Windows finish setting up the new port.
            std::thread::sleep(Duration::from_secs(1));
            return Ok(p);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "{} opened, but 1D6B:0121 didn't show up within {}s.",
        asleep.port,
        WAKE_TIMEOUT.as_secs()
    ))
}

/// An open, greeted screen. Dropping it releases the COM port.
pub struct Connection {
    port: Box<dyn SerialPort>,
    pub info: ScreenPort,
    pub reply: String,
    /// Partial updates since the last full frame.
    updates: u32,
    /// Bytes handed to Windows per write.
    pub write_size: usize,
    /// Time spent writing, for the speed test.
    pub write_time: Duration,
    /// Status requests the screen ignored.
    pub ignored: u32,
}

/// Find the screen, wake it if needed, and say hello.
pub fn connect(log: &mut dyn FnMut(String)) -> Result<Connection, String> {
    let ports = scan()?;
    for p in &ports {
        log(format!(
            "Found {}  USB {}  serial {:?}  {}",
            p.port,
            p.usb_id(),
            p.serial,
            p.state.label()
        ));
    }
    let first = ports.first().ok_or(
        "No supported screen found (looked for USB 1D6B:0121 and 1A86:CA21). Check the cable.",
    )?;
    let info = match first.state {
        PortState::Awake => first.clone(),
        PortState::Asleep => wake(first, log)?,
    };
    log(format!("Opening {} at {BAUD} baud...", info.port));
    let mut port = open(&info.port)?;
    let reply = hello(port.as_mut(), log)?;
    Ok(Connection::new(port, info, reply))
}

/// Connect, then release the port again.
pub fn probe(log: &mut dyn FnMut(String)) -> Result<(ScreenPort, String), String> {
    let c = connect(log)?;
    Ok((c.info, c.reply))
}

/// Switches off a screen that nothing is connected to. Does nothing if it's
/// off already or another program has it.
pub fn switch_off() -> Result<(), String> {
    let Some(info) = awake_port()? else { return Ok(()) };
    let port = open(&info.port)?;
    Connection::new(port, info, String::new()).switch_off()
}

impl Connection {
    fn new(port: Box<dyn SerialPort>, info: ScreenPort, reply: String) -> Self {
        Self {
            port,
            info,
            reply,
            updates: 0,
            write_size: BLOCK * 64,
            write_time: Duration::ZERO,
            ignored: 0,
        }
    }

    /// Switches the screen off completely, so it leaves the USB bus. Its
    /// connection would get stuck if the PC slept with it on. `connect`
    /// switches it on again.
    pub fn switch_off(mut self) -> Result<(), String> {
        self.set_brightness(0)?; // dark right away
        self.stop_video()?;
        self.write(&pad_command(&STOP_MEDIA))?;
        std::thread::sleep(Duration::from_millis(200));
        self.write(&pad_command(&SWITCH_OFF))?;
        // Closing the port at once could drop the last command.
        std::thread::sleep(Duration::from_millis(200));
        Ok(())
    }

    /// 0 (dark) to 255 (full).
    pub fn set_brightness(&mut self, level: u8) -> Result<(), String> {
        let mut command = SET_BRIGHTNESS.to_vec();
        command.push(level);
        self.write(&pad_command(&command))
    }

    /// Asks for status. Fails if the screen is gone.
    pub fn ping(&mut self) -> Result<String, String> {
        // The screen misses a request that comes about 3 seconds after the last
        // one, then answers the next. `PING` in pusher.rs avoids that, but a
        // busy PC can still be late. One miss isn't a lost screen.
        for _ in 0..STATUS_TRIES {
            self.write(&pad_command(&QUERY_STATUS))?;
            #[cfg(test)]
            let asked = Instant::now();
            let reply = printable(&read_until_quiet(self.port.as_mut(), READ_TIMEOUT, STATUS_REPLY_MAX)?);
            #[cfg(test)]
            trace::reply(&reply, asked.elapsed());
            if !reply.is_empty() {
                return Ok(reply);
            }
            self.ignored += 1;
        }
        Err(String::from("the screen stopped answering"))
    }

    /// One status question, and the answer if it comes within `wait`.
    #[cfg(test)]
    pub fn ask_once(&mut self, wait: Duration) -> Result<String, String> {
        self.write(&pad_command(&QUERY_STATUS))?;
        self.listen(wait)
    }

    /// Sends one full 480x480 RGB frame. Returns the screen's two replies.
    pub fn send_frame(&mut self, rgb: &[u8]) -> Result<[String; 2], String> {
        if rgb.len() != WIDTH * HEIGHT * 3 {
            return Err(format!("Frame is {} bytes, expected 480x480 RGB", rgb.len()));
        }
        let mut command = DISPLAY_BITMAP.to_vec();
        command.extend_from_slice(&((FRAME_BYTES / 256) as u16).to_be_bytes());

        self.write(&START_DISPLAY)?;
        self.write(&pad_command(&command))?;
        self.write(&frame_payload(&to_bgrx(rgb)))?;
        self.write(&pad_command(&PRE_UPDATE))?;
        let pixels = printable(&read_until_quiet(self.port.as_mut(), READ_TIMEOUT, STATUS_REPLY_MAX)?);
        let status = self.ping()?;
        if status.contains("needReSend:1") {
            return Err(String::from("the screen asked for the frame again"));
        }
        self.updates = 0;
        Ok([pixels, status])
    }

    /// Replaces only the `w` x `h` area at `x`,`y`. `rgb` holds just that area.
    pub fn update_rect(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        rgb: &[u8],
    ) -> Result<(), String> {
        if w == 0 || h == 0 || x + w > WIDTH || y + h > HEIGHT || rgb.len() != w * h * 3 {
            return Err(format!("Bad update area: {w}x{h} at {x},{y}, {} bytes", rgb.len()));
        }
        let rows = (UPDATE_MAX - UPDATE_END.len()) / (w * 3 + 5);
        for (i, strip) in rgb.chunks(rows * w * 3).enumerate() {
            let data = update_payload(x, y + i * rows, w, strip);
            let mut command = UPDATE_BITMAP.to_vec();
            command.extend_from_slice(&(data.len() as u16).to_be_bytes());
            command.extend_from_slice(&[0; 3]);
            command.extend_from_slice(&self.updates.to_be_bytes());
            self.write(&pad_command(&command))?;
            self.write(&frame_payload(&data))?;
            let status = self.ping()?;
            if !status.starts_with("needReSend:0") {
                return Err(format!("the screen refused a partial update: {status:?}"));
            }
            self.updates += 1;
        }
        Ok(())
    }

    // The pieces video.rs builds on.

    pub fn send_command(&mut self, command: &[u8]) -> Result<(), String> {
        self.write(&pad_command(command))
    }

    pub fn send_data(&mut self, data: &[u8]) -> Result<(), String> {
        self.write(&frame_payload(data))
    }

    /// What the screen says within `wait`, or "" if it says nothing.
    pub fn listen(&mut self, wait: Duration) -> Result<String, String> {
        Ok(printable(&read_until_quiet(self.port.as_mut(), wait, LONG_REPLY_MAX)?))
    }

    /// Sends one command and returns only the reply to it.
    pub fn ask(&mut self, command: &[u8], wait: Duration) -> Result<String, String> {
        self.port
            .clear(ClearBuffer::Input)
            .map_err(|e| format!("Can't flush input: {e}"))?;
        self.send_command(command)?;
        self.listen(wait)
    }

    /// What goes out before a whole picture on top of a video.
    pub fn begin_picture(&mut self) -> Result<(), String> {
        self.send_command(&PRE_UPDATE)?;
        self.write(&START_DISPLAY)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        #[cfg(test)]
        trace::sent(bytes);
        // Smaller writes, so each one gets its own timeout.
        let start = Instant::now();
        for part in bytes.chunks(self.write_size) {
            self.port
                .write_all(part)
                .map_err(|e| format!("Write failed: {e}"))?;
        }
        self.write_time += start.elapsed();
        Ok(())
    }
}

/// What went back and forth, for the long test.
#[cfg(test)]
pub mod trace {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    struct Trace {
        recent: VecDeque<String>,
        bytes: usize,
        ignored: u32,
        slowest: Duration,
        status: String,
    }

    static TRACE: Mutex<Option<Trace>> = Mutex::new(None);

    fn note(line: String, change: impl FnOnce(&mut Trace)) {
        let mut held = TRACE.lock().unwrap();
        let t = held.get_or_insert_default();
        change(t);
        t.recent.push_back(line);
        if t.recent.len() > 40 {
            t.recent.pop_front();
        }
    }

    pub fn sent(bytes: &[u8]) {
        let start = &bytes[..bytes.len().min(20)];
        note(format!("  > {} bytes {start:02x?}", bytes.len()), |t| t.bytes += bytes.len());
    }

    pub fn reply(text: &str, took: Duration) {
        note(format!("  < {text:?} after {} ms", took.as_millis()), |t| {
            t.ignored += u32::from(text.is_empty());
            t.slowest = t.slowest.max(took);
            t.status = text.into();
        });
    }

    pub fn recent() -> String {
        let held = TRACE.lock().unwrap();
        held.iter().flat_map(|t| &t.recent).cloned().collect::<Vec<_>>().join("\n")
    }

    /// Since the last call.
    pub fn minute() -> String {
        let mut held = TRACE.lock().unwrap();
        let t = held.get_or_insert_default();
        let text = format!(
            "{} KB, {} ignored, slowest reply {} ms, {:?}",
            t.bytes / 1000, t.ignored, t.slowest.as_millis(), t.status
        );
        (t.bytes, t.ignored, t.slowest) = (0, 0, Duration::ZERO);
        text
    }
}

/// Splits pixel data into 249-byte pieces, each followed by zeros up to 250.
fn frame_payload(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len().div_ceil(BLOCK - 1) * BLOCK);
    for piece in data.chunks(BLOCK - 1) {
        out.extend_from_slice(piece);
        out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    }
    out
}

/// One partial update: each row is its start pixel (3 bytes), its width
/// (2 bytes) and B,G,R pixels. Two closing bytes follow the last row.
fn update_payload(x: usize, y: usize, w: usize, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgb.len() / (w * 3) * (w * 3 + 5) + UPDATE_END.len());
    for (i, row) in rgb.chunks(w * 3).enumerate() {
        let start = ((y + i) * WIDTH + x) as u32;
        out.extend_from_slice(&start.to_be_bytes()[1..]);
        out.extend_from_slice(&(w as u16).to_be_bytes());
        out.extend(row.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0]]));
    }
    out.extend_from_slice(&UPDATE_END);
    out
}

/// RGB pixels (3 bytes each) to the screen's B,G,R,FF order.
fn to_bgrx(rgb: &[u8]) -> Vec<u8> {
    rgb.chunks_exact(3)
        .flat_map(|p| [p[2], p[1], p[0], 0xff])
        .collect()
}

/// Reads one reply: waits up to `wait` for the first byte, then until the line
/// goes quiet or `most` bytes are in.
fn read_until_quiet(port: &mut dyn SerialPort, wait: Duration, most: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = [0u8; STATUS_REPLY_MAX];
    let mut quiet_since = Instant::now();
    loop {
        let waiting = port
            .bytes_to_read()
            .map_err(|e| format!("Read failed: {e}"))? as usize;
        if waiting > 0 {
            let want = waiting.min(buf.len()).min(most - out.len());
            let n = port
                .read(&mut buf[..want])
                .map_err(|e| format!("Read failed: {e}"))?;
            out.extend_from_slice(&buf[..n]);
            quiet_since = Instant::now();
            if out.len() >= most {
                return Ok(out);
            }
        }
        let limit = if out.is_empty() { wait } else { REPLY_GAP };
        if quiet_since.elapsed() >= limit {
            return Ok(out);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// `displaypush --test-red` / `--test-pattern`. Returns the process exit code.
pub fn run_test_cli(name: &str, rgb: &[u8]) -> i32 {
    println!("DisplayPush {} test frame: {name}", env!("CARGO_PKG_VERSION"));
    let result = (|| {
        let mut screen = connect(&mut |line| println!("  {line}"))?;
        let start = Instant::now();
        let replies = screen.send_frame(rgb)?;
        println!("  Sent in {:.2}s", start.elapsed().as_secs_f32());
        println!("  After pixels: {:?}", replies[0]);
        println!("  Status:       {:?}", replies[1]);
        Ok::<_, String>(())
    })();
    match result {
        Ok(_) => {
            println!("RESULT: SENT and the screen replied. Now check what it shows.");
            0
        }
        Err(e) => {
            println!("RESULT: FAILED - {e}");
            1
        }
    }
}

pub fn solid(r: u8, g: u8, b: u8) -> Vec<u8> {
    [r, g, b].repeat(WIDTH * HEIGHT)
}

/// Copies one area out of a full frame.
pub fn crop(rgb: &[u8], x: usize, y: usize, w: usize, h: usize) -> Vec<u8> {
    (y..y + h).flat_map(|row| &rgb[(row * WIDTH + x) * 3..][..w * 3]).copied().collect()
}

/// Shows orientation and color order: red top-left, green top-right, blue
/// bottom-left, yellow bottom-right, with a white bar from center to top.
pub fn pattern() -> Vec<u8> {
    let mut out = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (left, top) = (x < WIDTH / 2, y < HEIGHT / 2);
            out.extend_from_slice(&if top && x.abs_diff(WIDTH / 2) < 12 {
                [255, 255, 255]
            } else {
                match (left, top) {
                    (true, true) => [255, 0, 0],
                    (false, true) => [0, 255, 0],
                    (true, false) => [0, 0, 255],
                    (false, false) => [255, 255, 0],
                }
            });
        }
    }
    out
}

/// `displaypush --probe`. Returns the process exit code.
pub fn run_probe_cli() -> i32 {
    println!("DisplayPush {} screen probe", env!("CARGO_PKG_VERSION"));
    match probe(&mut |line| println!("  {line}")) {
        Ok((p, reply)) => {
            println!("RESULT: OK - screen on {} answered {reply:?}", p.port);
            0
        }
        Err(e) => {
            println!("RESULT: FAILED - {e}");
            1
        }
    }
}

/// What Settings shows about the connected screen. Serial work runs on short-lived
/// threads so a slow port can't freeze the window.
#[derive(Clone, Default)]
pub struct LinkStatus {
    pub ports: Vec<ScreenPort>,
    pub busy: bool,
    /// Port and HELLO reply of the last good handshake.
    pub hello: Option<(ScreenPort, String)>,
    pub message: String,
    last_scan: Option<Instant>,
}

#[derive(Clone, Default)]
pub struct Link(Arc<Mutex<LinkStatus>>);

impl Link {
    pub fn status(&self) -> LinkStatus {
        self.0.lock().unwrap().clone()
    }

    /// Re-list the ports if the last listing is older than `every`.
    pub fn refresh(&self, every: Duration) {
        {
            let mut s = self.0.lock().unwrap();
            if s.busy || s.last_scan.is_some_and(|t| t.elapsed() < every) {
                return;
            }
            s.last_scan = Some(Instant::now());
        }
        let link = self.clone();
        std::thread::spawn(move || {
            let result = scan();
            link.0.lock().unwrap().apply_scan(result);
        });
    }

    pub fn connect(&self) {
        {
            let mut s = self.0.lock().unwrap();
            if s.busy {
                return;
            }
            s.busy = true;
            s.hello = None;
            s.message = String::from("Looking for the screen...");
        }
        let link = self.clone();
        std::thread::spawn(move || {
            let result = probe(&mut |line| link.0.lock().unwrap().message = line);
            let ports = scan();
            let mut s = link.0.lock().unwrap();
            s.busy = false;
            match result {
                Ok(ok) => {
                    s.message = format!("The screen answered on {}.", ok.0.port);
                    s.hello = Some(ok);
                }
                Err(e) => s.message = e,
            }
            s.apply_scan(ports);
        });
    }
}

impl LinkStatus {
    fn apply_scan(&mut self, result: Result<Vec<ScreenPort>, String>) {
        self.last_scan = Some(Instant::now());
        match result {
            Ok(ports) => self.ports = ports,
            Err(e) => {
                self.ports.clear();
                self.message = e;
            }
        }
        // Unplugged since the last handshake.
        if self.hello.as_ref().is_some_and(|(p, _)| !self.ports.contains(p)) {
            self.hello = None;
            self.message = String::from("The screen was disconnected.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn awake() -> ScreenPort {
        ScreenPort {
            port: "COM9".into(),
            vid: 0x1d6b,
            pid: 0x0121,
            serial: "X".into(),
            state: PortState::Awake,
        }
    }

    #[test]
    fn hello_is_padded_to_one_block() {
        let p = pad_command(&HELLO);
        assert_eq!(p.len(), 250);
        assert_eq!(p[..12], HELLO);
        assert!(p[12..].iter().all(|b| *b == 0));
        assert_eq!(pad_command(&[1; 250]).len(), 250);
        assert_eq!(pad_command(&[1; 251]).len(), 500);
    }

    #[test]
    fn frame_is_split_into_249_plus_zero() {
        let out = frame_payload(&[7; 251]);
        assert_eq!(out.len(), 500);
        assert!(out[..249].iter().all(|b| *b == 7));
        assert_eq!(out[249..252], [0, 7, 7]);
        assert!(out[252..].iter().all(|b| *b == 0));
        assert_eq!(frame_payload(&[7; 249]).len(), 250);
    }

    #[test]
    fn red_is_bgrx_and_size_field_is_0e10() {
        assert_eq!(to_bgrx(&[255, 0, 0]), [0, 0, 255, 255]);
        assert_eq!(FRAME_BYTES / 256, 0x0e10);
        assert_eq!(pattern().len(), WIDTH * HEIGHT * 3);
    }

    #[test]
    fn update_rows_carry_position_width_and_bgr() {
        // 2x2 area at 10,1: rows start at pixels 490 and 970.
        let out = update_payload(10, 1, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(
            out,
            [0, 1, 0xea, 0, 2, 3, 2, 1, 6, 5, 4, 0, 3, 0xca, 0, 2, 9, 8, 7, 12, 11, 10, 0xef, 0x69]
        );
    }

    #[test]
    fn only_known_usb_ids_match() {
        assert_eq!(classify(0x1d6b, 0x0121), Some(PortState::Awake));
        assert_eq!(classify(0x1a86, 0xca21), Some(PortState::Asleep));
        assert_eq!(classify(0x1a86, 0x7523), None); // ordinary CH340 adapter
    }

    #[test]
    fn reply_keeps_printable_only() {
        assert_eq!(printable(b"\0chs_21inch\x01\r\n"), "chs_21inch");
    }

    #[test]
    fn unplugging_clears_the_connection() {
        let mut s = LinkStatus { hello: Some((awake(), "chs_".into())), ..Default::default() };
        s.apply_scan(Ok(vec![awake()]));
        assert!(s.hello.is_some());
        s.apply_scan(Ok(vec![]));
        assert!(s.hello.is_none());
    }
}

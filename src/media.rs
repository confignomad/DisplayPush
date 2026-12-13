// Reading MP4, MOV and GIF files frame by frame, and writing H.264 MP4s.
//
// Video goes through Windows Media Foundation, which is part of Windows, so
// nothing has to be installed. Use a reader or writer on the thread that made
// it, and never on the window's thread: opening a file can take a while.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, Frames, ImageDecoder, RgbaImage};

/// Every video this app makes has this many pictures a second.
pub const FPS: f64 = 30.0;
/// Frames are halved, thirded and so on while the short side stays this big.
const KEEP_SHORT: usize = 480;
const KEEP_LONG: usize = 1920;
const MAX_SIDE: usize = 8192;
const MAX_GIF_BYTES: u64 = 100 * 1024 * 1024;
const MAX_GIF_SIDE: u32 = 4096;
/// Like web browsers, GIF frames with next to no delay get this one.
const GIF_DEFAULT_DELAY: f64 = 0.1;

#[derive(Clone, PartialEq)]
pub enum Source {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

/// One picture and when it appears, in seconds.
pub struct Frame {
    pub time: f64,
    pub image: RgbaImage,
}

pub struct Reader {
    kind: ReaderKind,
    seconds: f64,
}

enum ReaderKind {
    Gif(Gif),
    Video(video::Reader),
}

struct Gif {
    bytes: Arc<[u8]>,
    frames: Frames<'static>,
    next_time: f64,
}

impl Gif {
    fn decoder(bytes: &Arc<[u8]>) -> Result<GifDecoder<Cursor<Arc<[u8]>>>, String> {
        GifDecoder::new(Cursor::new(bytes.clone())).map_err(damaged)
    }

    fn restart(&mut self) -> Result<(), String> {
        self.frames = Self::decoder(&self.bytes)?.into_frames();
        self.next_time = 0.0;
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Frame>, String> {
        let Some(frame) = self.frames.next() else { return Ok(None) };
        let frame = frame.map_err(damaged)?;
        let (ms, per) = frame.delay().numer_denom_ms();
        let delay = f64::from(ms) / f64::from(per.max(1)) / 1000.0;
        let time = self.next_time;
        self.next_time += if delay < 0.015 { GIF_DEFAULT_DELAY } else { delay };
        Ok(Some(Frame { time, image: frame.into_buffer() }))
    }
}

fn damaged(e: image::ImageError) -> String {
    format!("the file is damaged or unsupported ({e}).")
}

impl Reader {
    pub fn open(source: &Source) -> Result<Self, String> {
        if let Some(bytes) = gif_bytes(source)? {
            let decoder = Gif::decoder(&bytes)?;
            let (w, h) = decoder.dimensions();
            if w.max(h) > MAX_GIF_SIDE || w.min(h) == 0 {
                return Err(format!("it's too large ({w}×{h})."));
            }
            let mut gif = Gif { bytes, frames: decoder.into_frames(), next_time: 0.0 };
            while gif.next()?.is_some() {}
            let seconds = gif.next_time;
            gif.restart()?;
            return Ok(Self { kind: ReaderKind::Gif(gif), seconds });
        }
        let reader = video::Reader::open(source)?;
        Ok(Self { seconds: reader.seconds, kind: ReaderKind::Video(reader) })
    }

    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// The next frame is at or a little before `time`.
    pub fn seek(&mut self, time: f64) -> Result<(), String> {
        match &mut self.kind {
            ReaderKind::Gif(gif) => gif.restart(),
            ReaderKind::Video(reader) => reader.seek(time),
        }
    }

    /// Upright and opaque. None at the end.
    pub fn next(&mut self) -> Result<Option<Frame>, String> {
        match &mut self.kind {
            ReaderKind::Gif(gif) => Ok(gif.next()?.map(|mut frame| {
                for p in frame.image.pixels_mut() {
                    for c in 0..3 {
                        p[c] = (u16::from(p[c]) * u16::from(p[3]) / 255) as u8;
                    }
                    p[3] = 255;
                }
                frame
            })),
            ReaderKind::Video(reader) => reader.next(),
        }
    }
}

/// The whole file if it's a GIF.
fn gif_bytes(source: &Source) -> Result<Option<Arc<[u8]>>, String> {
    use std::io::Read;
    let is_gif = |start: &[u8]| start.starts_with(b"GIF8");
    match source {
        Source::Bytes(bytes) => Ok(is_gif(bytes).then(|| bytes.clone())),
        Source::File(path) => {
            let mut file = std::fs::File::open(path).map_err(|e| format!("{e}."))?;
            let mut start = [0; 4];
            if file.read_exact(&mut start).is_err() || !is_gif(&start) {
                return Ok(None);
            }
            if file.metadata().map_err(|e| format!("{e}."))?.len() > MAX_GIF_BYTES {
                return Err(format!("it's over {} MB.", MAX_GIF_BYTES / 1024 / 1024));
            }
            Ok(Some(std::fs::read(path).map_err(|e| format!("{e}."))?.into()))
        }
    }
}

/// How many pixels become one, across and down.
fn shrink_by(w: usize, h: usize) -> usize {
    (w.min(h) / KEEP_SHORT).max(w.max(h).div_ceil(KEEP_LONG)).max(1)
}

/// Averages blocks of `by` x `by` B,G,R,x pixels. `row(y)` is one row of them.
fn shrink<'a>(row: impl Fn(usize) -> &'a [u8], w: usize, h: usize, by: usize) -> RgbaImage {
    let (out_w, out_h) = ((w / by).max(1), (h / by).max(1));
    let mut out = Vec::with_capacity(out_w * out_h * 4);
    let mut sums = vec![[0u32; 3]; out_w];
    let count = (by * by) as u32;
    for y in 0..out_h {
        sums.fill([0; 3]);
        for line in 0..by {
            let pixels = row(y * by + line);
            for (sum, block) in sums.iter_mut().zip(pixels.chunks_exact(by * 4)) {
                for p in block.chunks_exact(4) {
                    sum[0] += u32::from(p[2]);
                    sum[1] += u32::from(p[1]);
                    sum[2] += u32::from(p[0]);
                }
            }
        }
        for s in &sums {
            out.extend([(s[0] / count) as u8, (s[1] / count) as u8, (s[2] / count) as u8, 255]);
        }
    }
    RgbaImage::from_raw(out_w as u32, out_h as u32, out).expect("size matches")
}

pub use video::Writer;

#[cfg(windows)]
mod video {
    use windows::core::{Interface, Result as WinResult, GUID, HSTRING};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, IStream, COINIT_MULTITHREADED, STATFLAG_NONAME, STREAM_SEEK_SET,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;

    use super::{shrink, shrink_by, Frame, Source, FPS, MAX_SIDE};

    /// Media Foundation counts in 100 nanoseconds.
    const TICKS: f64 = 10_000_000.0;
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const EVERYTHING: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
    const FILE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

    /// Media Foundation, ready to use on this thread until this is dropped.
    struct Started;

    impl Started {
        fn new() -> Result<Self, String> {
            // SAFETY: paired with the calls in `drop`, on the same thread,
            // because nothing holding this can move to another one.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                    CoUninitialize();
                    return Err(format!(
                        "Windows' video support isn't available ({}). Windows N editions need the Media Feature Pack.",
                        e.message()
                    ));
                }
            }
            Ok(Self)
        }
    }

    impl Drop for Started {
        fn drop(&mut self) {
            // SAFETY: see `new`.
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        }
    }

    fn unreadable(e: windows::core::Error) -> String {
        format!("Windows can't read this video. It may be damaged, or need a codec this PC doesn't have ({}).", e.message())
    }

    struct Shape {
        /// Of the whole frame, then the part to show.
        width: usize,
        left: usize,
        top: usize,
        w: usize,
        h: usize,
        /// Bytes per row. Negative if the bottom row comes first.
        stride: i32,
    }

    pub struct Reader {
        reader: IMFSourceReader,
        shape: Shape,
        /// Quarter turns clockwise to make it upright.
        turns: u32,
        pub seconds: f64,
        /// When the first picture appears. Times are counted from there.
        first: f64,
        // Last, so it's dropped after the reader.
        _started: Started,
    }

    impl Reader {
        pub fn open(source: &Source) -> Result<Self, String> {
            let started = Started::new()?;
            // SAFETY: plain COM calls with values that outlive them.
            unsafe { Self::open_now(source) }
                .map_err(unreadable)
                .and_then(|(reader, turns, seconds)| {
                    let shape = shape_of(&reader)?;
                    let mut reader =
                        Self { reader, shape, turns, seconds, first: 0.0, _started: started };
                    if let Some(frame) = reader.next()? {
                        reader.first = frame.time;
                    }
                    reader.seek(0.0)?;
                    Ok(reader)
                })
        }

        unsafe fn open_now(source: &Source) -> WinResult<(IMFSourceReader, u32, f64)> {
            let mut options = None;
            MFCreateAttributes(&mut options, 1)?;
            let options = options.expect("set on success");
            options.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = match source {
                Source::File(path) => {
                    MFCreateSourceReaderFromURL(&HSTRING::from(path.as_path()), &options)?
                }
                Source::Bytes(bytes) => {
                    MFCreateSourceReaderFromByteStream(&byte_stream(Some(bytes))?.1, &options)?
                }
            };
            reader.SetStreamSelection(EVERYTHING, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            // Phones store sideways video with a note saying how it was held.
            let turns = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0) / 90 % 4;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
            let length = reader.GetPresentationAttribute(FILE, &MF_PD_DURATION)?;
            let ticks = u64::try_from(&length)?;
            Ok((reader, turns, ticks as f64 / TICKS))
        }

        pub fn seek(&mut self, time: f64) -> Result<(), String> {
            let at = PROPVARIANT::from(((time.max(0.0) + self.first) * TICKS) as i64);
            // SAFETY: both values live through the call.
            unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &at) }.map_err(unreadable)
        }

        pub fn next(&mut self) -> Result<Option<Frame>, String> {
            loop {
                let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
                // SAFETY: the out values live through the call.
                unsafe {
                    self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))
                }
                .map_err(unreadable)?;
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    self.shape = shape_of(&self.reader)?;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                if let Some(sample) = sample {
                    let image = picture(&sample, &self.shape)?;
                    let image = match self.turns {
                        1 => image::imageops::rotate90(&image),
                        2 => image::imageops::rotate180(&image),
                        3 => image::imageops::rotate270(&image),
                        _ => image,
                    };
                    return Ok(Some(Frame { time: time as f64 / TICKS - self.first, image }));
                }
            }
        }
    }

    fn shape_of(reader: &IMFSourceReader) -> Result<Shape, String> {
        // SAFETY: plain COM calls; `area` is as big as the size passed along.
        let (size, stride, area) = unsafe {
            let kind = reader.GetCurrentMediaType(VIDEO).map_err(unreadable)?;
            let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).map_err(unreadable)?;
            let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok();
            let mut area = [0u8; std::mem::size_of::<MFVideoArea>()];
            let found = kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).is_ok();
            (size, stride, found.then_some(area))
        };
        let (width, height) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
        if width == 0 || height == 0 || width.max(height) > MAX_SIDE {
            return Err(format!("it's an unsupported size ({width}×{height})."));
        }
        let mut shape = Shape {
            width,
            left: 0,
            top: 0,
            w: width,
            h: height,
            stride: stride.map_or(width as i32 * 4, |s| s as i32),
        };
        // Some videos hold a few extra rows or columns that aren't shown.
        // MFVideoArea: two offsets (fraction, value as 16 bits), then a size.
        if let Some(a) = area {
            let offset = |i: usize| usize::from(u16::from_le_bytes([a[i], a[i + 1]]));
            let length = |i: usize| u32::from_le_bytes([a[i], a[i + 1], a[i + 2], a[i + 3]]) as usize;
            let (left, top, w, h) = (offset(2), offset(6), length(8), length(12));
            if w > 0 && h > 0 && left + w <= width && top + h <= height {
                shape = Shape { left, top, w, h, ..shape };
            }
        }
        Ok(shape)
    }

    fn picture(sample: &IMFSample, s: &Shape) -> Result<image::RgbaImage, String> {
        let step = s.stride.unsigned_abs() as usize;
        let rows = s.top + s.h;
        // SAFETY: the bytes are only used while the buffer is locked, and
        // only up to the length Windows reports.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().map_err(unreadable)?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut length)).map_err(unreadable)?;
            let bytes = std::slice::from_raw_parts(data, length as usize);
            let total = bytes.len() / step.max(1);
            let image = if step < s.width * 4 || total < rows {
                Err(String::from("a picture in it is damaged."))
            } else {
                let row = |y: usize| {
                    let y = s.top + y;
                    let y = if s.stride < 0 { total - 1 - y } else { y };
                    &bytes[y * step + s.left * 4..][..s.w * 4]
                };
                Ok(shrink(row, s.w, s.h, shrink_by(s.w, s.h)))
            };
            let _ = buffer.Unlock();
            image
        }
    }

    unsafe fn byte_stream(bytes: Option<&[u8]>) -> WinResult<(IStream, IMFByteStream)> {
        let memory = SHCreateMemStream(bytes)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY))?;
        let stream = MFCreateMFByteStreamOnStream(&memory)?;
        Ok((memory, stream))
    }

    /// Makes an H.264 MP4 in memory, without sound.
    pub struct Writer {
        writer: IMFSinkWriter,
        memory: IStream,
        stream: u32,
        size: (usize, usize),
        frames: i64,
        _started: Started,
    }

    fn unwritable(e: windows::core::Error) -> String {
        format!("Windows couldn't make the video ({}).", e.message())
    }

    impl Writer {
        /// Both sides must be even.
        pub fn new(w: usize, h: usize, bits_per_second: u32) -> Result<Self, String> {
            let started = Started::new()?;
            // SAFETY: plain COM calls with values that outlive them.
            let (writer, memory, stream) =
                unsafe { Self::start(w, h, bits_per_second) }.map_err(unwritable)?;
            Ok(Self { writer, memory, stream, size: (w, h), frames: 0, _started: started })
        }

        unsafe fn start(w: usize, h: usize, rate: u32) -> WinResult<(IMFSinkWriter, IStream, u32)> {
            let (memory, bytes) = byte_stream(None)?;
            let mut options = None;
            MFCreateAttributes(&mut options, 1)?;
            let options = options.expect("set on success");
            options.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let writer = MFCreateSinkWriterFromURL(None, &bytes, &options)?;
            let kind = |format: &GUID| -> WinResult<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
                t.SetUINT64(&MF_MT_FRAME_RATE, (FPS as u64) << 32 | 1)?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                Ok(t)
            };
            let out = kind(&MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
            let stream = writer.AddStream(&out)?;
            let input = kind(&MFVideoFormat_RGB32)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w as u32 * 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            writer.BeginWriting()?;
            Ok((writer, memory, stream))
        }

        /// Adds one frame of R,G,B,x pixels.
        pub fn add(&mut self, rgba: &[u8]) -> Result<(), String> {
            let (w, h) = self.size;
            assert_eq!(rgba.len(), w * h * 4);
            let at = |i: i64| (i as f64 * TICKS / FPS).round() as i64;
            // SAFETY: the buffer is as big as asked for, and only used while
            // it's locked.
            unsafe {
                let buffer = MFCreateMemoryBuffer(rgba.len() as u32).map_err(unwritable)?;
                let mut data = std::ptr::null_mut();
                buffer.Lock(&mut data, None, None).map_err(unwritable)?;
                let out = std::slice::from_raw_parts_mut(data, rgba.len());
                for (to, from) in out.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
                    to.copy_from_slice(&[from[2], from[1], from[0], 255]);
                }
                let sample = (|| {
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(rgba.len() as u32)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(at(self.frames))?;
                    sample.SetSampleDuration(at(self.frames + 1) - at(self.frames))?;
                    self.writer.WriteSample(self.stream, &sample)
                })();
                sample.map_err(unwritable)?;
            }
            self.frames += 1;
            Ok(())
        }

        /// The finished file.
        pub fn finish(self) -> Result<Vec<u8>, String> {
            // SAFETY: the buffer is as long as the length passed along.
            unsafe {
                self.writer.Finalize().map_err(unwritable)?;
                let mut info = Default::default();
                self.memory.Stat(&mut info, STATFLAG_NONAME).map_err(unwritable)?;
                let mut out = vec![0u8; info.cbSize as usize];
                self.memory.Seek(0, STREAM_SEEK_SET, None).map_err(unwritable)?;
                let mut got = 0u32;
                self.memory
                    .Read(out.as_mut_ptr().cast(), out.len() as u32, Some(&mut got))
                    .ok()
                    .map_err(unwritable)?;
                if got as usize != out.len() || out.is_empty() {
                    return Err(String::from("Windows couldn't make the video."));
                }
                Ok(out)
            }
        }
    }

    // `Interface` is needed for the casts inside the `windows` calls above.
    const _: fn() = || {
        fn check<T: Interface>() {}
        check::<IMFSourceReader>();
    };
}

/// Video needs Windows for now. GIFs can be read, but not turned into clips.
#[cfg(not(windows))]
mod video {
    use super::{Frame, Source};

    const NEEDS_WINDOWS: &str = "video needs Windows.";

    pub struct Reader {
        pub seconds: f64,
    }

    impl Reader {
        pub fn open(_: &Source) -> Result<Self, String> {
            Err(NEEDS_WINDOWS.into())
        }
        pub fn seek(&mut self, _: f64) -> Result<(), String> {
            Err(NEEDS_WINDOWS.into())
        }
        pub fn next(&mut self) -> Result<Option<Frame>, String> {
            Err(NEEDS_WINDOWS.into())
        }
    }

    pub struct Writer;

    impl Writer {
        pub fn new(_: usize, _: usize, _: u32) -> Result<Self, String> {
            Err(NEEDS_WINDOWS.into())
        }
        pub fn add(&mut self, _: &[u8]) -> Result<(), String> {
            Err(NEEDS_WINDOWS.into())
        }
        pub fn finish(self) -> Result<Vec<u8>, String> {
            Err(NEEDS_WINDOWS.into())
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Red top left, green top right, blue bottom left, and a white square
    /// bottom right that gets brighter with every frame.
    pub fn test_frame(w: u32, h: u32, i: usize) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| match (x < w / 2, y < h / 2) {
            (true, true) => image::Rgba([220, 20, 20, 255]),
            (false, true) => image::Rgba([20, 200, 20, 255]),
            (true, false) => image::Rgba([20, 20, 220, 255]),
            (false, false) => image::Rgba([(40 + i * 6).min(250) as u8; 4]),
        })
    }

    pub fn test_video(w: u32, h: u32, frames: usize) -> Vec<u8> {
        let mut writer = Writer::new(w as usize, h as usize, 2_000_000).unwrap();
        for i in 0..frames {
            writer.add(&test_frame(w, h, i)).unwrap();
        }
        writer.finish().unwrap()
    }

    pub fn test_gif(w: u32, h: u32, frames: usize, delay_ms: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
        for i in 0..frames {
            let delay = image::Delay::from_numer_denom_ms(delay_ms, 1);
            let frame = image::Frame::from_parts(test_frame(w, h, i * 5), 0, 0, delay);
            encoder.encode_frame(frame).unwrap();
        }
        drop(encoder);
        out
    }

    /// Checks the three colored corners, as fractions of the size.
    pub fn check_corners(img: &RgbaImage, red: (f32, f32), green: (f32, f32), blue: (f32, f32)) {
        for ((x, y), strong) in [(red, 0), (green, 1), (blue, 2)] {
            let at = |v: f32, size: u32| (v * size as f32) as u32;
            let p = img.get_pixel(at(x, img.width()), at(y, img.height())).0;
            assert!(p[strong] > 170, "{p:?} at {x},{y}");
            assert!((0..3).filter(|c| *c != strong).all(|c| p[c] < 60), "{p:?} at {x},{y}");
        }
    }

    #[test]
    fn video_comes_back_upright_in_the_right_colors_and_on_time() {
        let bytes: Arc<[u8]> = test_video(320, 240, 30).into();
        let mut r = Reader::open(&Source::Bytes(bytes)).unwrap();
        assert!((r.seconds() - 1.0).abs() < 0.05, "{}", r.seconds());
        let mut frames = Vec::new();
        while let Some(f) = r.next().unwrap() {
            frames.push(f);
        }
        assert_eq!(frames.len(), 30);
        assert_eq!(frames[0].image.dimensions(), (320, 240));
        check_corners(&frames[0].image, (0.2, 0.2), (0.8, 0.2), (0.2, 0.8));
        assert!((frames[15].time - 0.5).abs() < 0.01);
        let bright = |f: &Frame| f.image.get_pixel(240, 180)[0];
        assert!(bright(&frames[29]) > bright(&frames[0]) + 120);

        r.seek(0.5).unwrap();
        assert!(r.next().unwrap().unwrap().time <= 0.51);
    }

    #[test]
    fn sideways_phone_video_is_turned_upright() {
        // Writes the note a phone leaves for "held upright": a matrix that
        // turns the picture 90 degrees clockwise.
        let mut bytes = test_video(320, 240, 5);
        let at = bytes.windows(4).position(|w| w == b"tkhd").unwrap() + 4;
        let matrix = at + if bytes[at] == 1 { 52 } else { 40 };
        for (i, v) in [0i32, 0x10000, 0, -0x10000, 0, 0, 240 << 16, 0, 0x4000_0000].iter().enumerate() {
            bytes[matrix + i * 4..][..4].copy_from_slice(&v.to_be_bytes());
        }
        let mut r = Reader::open(&Source::Bytes(bytes.into())).unwrap();
        let image = r.next().unwrap().unwrap().image;
        assert_eq!(image.dimensions(), (240, 320));
        check_corners(&image, (0.8, 0.2), (0.8, 0.8), (0.2, 0.2));
    }

    #[test]
    fn gifs_keep_their_timing() {
        let mut r = Reader::open(&Source::Bytes(test_gif(64, 48, 4, 200).into())).unwrap();
        assert!((r.seconds() - 0.8).abs() < 0.01);
        for round in 0..2 {
            let mut times = Vec::new();
            while let Some(f) = r.next().unwrap() {
                times.push((f.time * 10.0).round() as i32);
            }
            assert_eq!(times, [0, 2, 4, 6], "round {round}");
            r.seek(0.0).unwrap();
        }
    }

    #[test]
    fn big_frames_shrink_evenly_and_damaged_files_are_refused() {
        assert_eq!(shrink_by(3840, 2160), 4);
        assert_eq!(shrink_by(1920, 1080), 2);
        assert_eq!(shrink_by(640, 480), 1);
        let pixels = [[0u8, 0, 100, 0], [0, 0, 200, 0]].concat();
        let out = shrink(|_| &pixels, 2, 2, 2);
        assert_eq!(out.get_pixel(0, 0).0, [150, 0, 0, 255]);

        for bytes in [vec![], b"GIF89a".to_vec(), b"not a video".to_vec(), vec![7; 5000]] {
            assert!(Reader::open(&Source::Bytes(bytes.into())).is_err());
        }
        let mut cut = test_video(320, 240, 5);
        cut.truncate(cut.len() / 2);
        assert!(Reader::open(&Source::Bytes(cut.into())).is_err());
    }
}

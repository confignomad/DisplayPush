// Command-line tests for the real screen: `--test-image` shows a picture,
// `--speed-test` measures full frames and partial updates.

use std::path::Path;
use std::time::{Duration, Instant};

use image::imageops::FilterType;

use crate::serial::{self, crop, Connection, HEIGHT, WIDTH};

/// Loads a PNG or JPG, crops it to a centered square and scales it to the
/// screen. Transparent parts turn black.
pub fn load_image(path: &Path) -> Result<Vec<u8>, String> {
    let img = crate::picture::read(path)?;
    let img = img.resize_to_fill(WIDTH as u32, HEIGHT as u32, FilterType::Lanczos3).to_rgba8();
    Ok(img
        .pixels()
        .flat_map(|p| [0, 1, 2].map(|c| (u16::from(p[c]) * u16::from(p[3]) / 255) as u8))
        .collect())
}

/// `displaypush --test-image <file>`. Returns the process exit code.
pub fn run_image_cli(path: Option<&Path>) -> i32 {
    let Some(path) = path else {
        println!("Usage: displaypush --test-image \"C:\\path\\to\\photo.jpg\"  (PNG or JPG)");
        return 2;
    };
    match load_image(path) {
        Ok(rgb) => serial::run_test_cli(&path.display().to_string(), &rgb),
        Err(e) => {
            println!("RESULT: FAILED - {e}");
            1
        }
    }
}

/// `displaypush --speed-test [file]`. Returns the process exit code.
pub fn run_speed_cli(path: Option<&Path>) -> i32 {
    println!("DisplayPush {} speed test", env!("CARGO_PKG_VERSION"));
    let result = path.map_or_else(|| Ok(serial::pattern()), load_image).and_then(|p| measure(&p));
    match result {
        Ok(()) => {
            println!("RESULT: DONE. Now check what the screen shows.");
            0
        }
        Err(e) => {
            println!("RESULT: FAILED - {e}");
            1
        }
    }
}

fn measure(picture: &[u8]) -> Result<(), String> {
    let mut screen = serial::connect(&mut |line| println!("  {line}"))?;

    println!("\nFull frames, by bytes per write (8 frames each):");
    let usual = screen.write_size;
    let mut best = (Duration::MAX, usual);
    for size in [4_000, usual, 64_000, 250_000, 1_000_000] {
        screen.write_size = size;
        let average = timed(&mut screen, &format!("{size:>9}"), 8, |s, i| {
            s.send_frame(&shifted(picture, i * 20)).map(drop)
        })?;
        if average < best.0 {
            best = (average, size);
        }
    }
    screen.write_size = best.1;
    println!("\nFull frames, 60 in a row at {} bytes per write:", best.1);
    timed(&mut screen, "480x480", 60, |s, i| s.send_frame(&shifted(picture, i * 8)).map(drop))?;

    println!("\nPartial updates (40 each):");
    for size in [40, 80, 120, 160, 240, 320, 480] {
        timed(&mut screen, &format!("{size}x{size}"), 40, |s, i| {
            let at = (WIDTH - size) / 2;
            let area = crop(&shifted(picture, i * 8), at, at, size, size);
            s.update_rect(at, at, size, size, &area)
        })?;
    }

    println!("\nA white square sliding left and right for 10 seconds:");
    screen.send_frame(&serial::solid(0, 0, 60))?;
    const SIDE: usize = 60;
    const STEP: usize = 10;
    const STRIP: usize = SIDE + STEP;
    let (mut x, mut right, start, mut count) = (90, true, Instant::now(), 0);
    while start.elapsed() < Duration::from_secs(10) {
        // One strip covers the new place and wipes the trail.
        let mut strip = [0, 0, 60].repeat(STRIP * SIDE);
        let square = if right { STEP } else { 0 };
        for y in 0..SIDE {
            strip[(y * STRIP + square) * 3..(y * STRIP + square + SIDE) * 3].fill(255);
        }
        let left = if right { x } else { x - STEP };
        screen.update_rect(left, 210, STRIP, SIDE, &strip)?;
        x = if right { x + STEP } else { x - STEP };
        if x >= 330 || x <= 90 {
            right = !right;
        }
        count += 1;
    }
    println!("  {:.1} steps a second", count as f32 / start.elapsed().as_secs_f32());

    // Built only from partial updates, so wrong places or colors show.
    screen.send_frame(&serial::solid(0, 0, 60))?;
    for (x, y, color) in [
        (190, 50, [255, 0, 0]),
        (50, 190, [0, 255, 0]),
        (330, 190, [0, 160, 255]),
        (190, 330, [255, 255, 0]),
        (190, 190, [255, 255, 255]),
    ] {
        screen.update_rect(x, y, 100, 100, &color.repeat(100 * 100))?;
    }
    println!("\nStatus requests the screen ignored: {}", screen.ignored);
    println!("The screen should show, on dark blue: red square at the top, green on the left,");
    println!("light blue on the right, yellow at the bottom, white in the middle.");
    Ok(())
}

/// Runs `job` `times` times, prints the speed and returns the average time.
fn timed(
    screen: &mut Connection,
    name: &str,
    times: usize,
    mut job: impl FnMut(&mut Connection, usize) -> Result<(), String>,
) -> Result<Duration, String> {
    let (mut total, mut worst) = (Duration::ZERO, Duration::ZERO);
    screen.write_time = Duration::ZERO;
    for i in 0..times {
        let start = Instant::now();
        job(screen, i).map_err(|e| format!("{name}, number {}: {e}", i + 1))?;
        let took = start.elapsed();
        total += took;
        worst = worst.max(took);
    }
    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
    let average = total / times as u32;
    println!(
        "  {name:>9}: {:6.1} ms average ({:5.1} writing), {:6.1} ms worst, {:5.1} a second",
        ms(average),
        ms(screen.write_time / times as u32),
        ms(worst),
        1.0 / average.as_secs_f32()
    );
    Ok(average)
}

/// The picture moved sideways, wrapping around, so every frame differs.
fn shifted(rgb: &[u8], by: usize) -> Vec<u8> {
    let mut out = rgb.to_vec();
    for row in out.chunks_exact_mut(WIDTH * 3) {
        row.rotate_left(by % WIDTH * 3);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_fill_the_screen_and_bad_files_are_refused() {
        let dir = std::env::temp_dir().join(format!("displaypush-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wide = dir.join("wide.png");
        // Half see-through red, wider than tall.
        image::RgbaImage::from_pixel(300, 100, image::Rgba([255, 0, 0, 128])).save(&wide).unwrap();
        let rgb = load_image(&wide).unwrap();
        assert_eq!(rgb.len(), WIDTH * HEIGHT * 3);
        assert_eq!(rgb[..3], [128, 0, 0]);
        let photo = dir.join("photo.jpg");
        image::RgbImage::from_pixel(64, 64, image::Rgb([0, 200, 0])).save(&photo).unwrap();
        assert!(load_image(&photo).unwrap()[1] > 180);
        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, "not a picture").unwrap();
        assert!(load_image(&bad).is_err());
        assert!(load_image(&dir.join("missing.png")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn crop_takes_the_right_pixels() {
        let mut rgb = vec![0; WIDTH * HEIGHT * 3];
        rgb[(7 * WIDTH + 5) * 3] = 9;
        assert_eq!(crop(&rgb, 5, 7, 1, 1), [9, 0, 0]);
        assert_eq!(crop(&shifted(&rgb, 2), 3, 7, 1, 1), [9, 0, 0]);
    }
}

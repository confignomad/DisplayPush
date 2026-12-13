// Remembers settings between runs, in a small text file of `name = value` lines.
//
// Settings and the user's own themes live in %APPDATA%\DisplayPush, away from
// the build folder, so `cargo clean` can't delete them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{AppConfig, ThemeEntry};

/// Wait for changes to settle, so dragging a slider doesn't write every step.
const SETTLE: Duration = Duration::from_secs(1);

pub fn data_folder() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPDATA") {
        return PathBuf::from(dir).join("DisplayPush");
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// The app was first called DisplayDeck. Copies anything saved under that name
/// that isn't here yet, and leaves the old files alone.
pub fn bring_over_old_files(folder: &Path) -> std::io::Result<()> {
    let old = folder.with_file_name("DisplayDeck");
    for name in ["themes.txt", "settings.txt"] {
        let (from, to) = (old.join(name), folder.join(name));
        // themes.json means they were already copied and converted.
        let converted = name == "themes.txt" && folder.join("themes.json").exists();
        if from.is_file() && !to.exists() && !converted {
            write_file(&to, std::fs::read(&from)?)?;
        }
    }
    Ok(())
}

/// Writes a temporary file first, so a crash can't leave half a file behind.
pub fn write_file(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, data)?;
    std::fs::rename(&temp, path)
}

/// `themes` is the full list, built-in themes first. The theme is stored by
/// name, because its position changes when themes are added or deleted.
pub fn to_text(cfg: &AppConfig, themes: &[&ThemeEntry]) -> String {
    let mut out = format!(
        "# DisplayPush settings\nbrightness = {}\nrotate = {}\nflip = {}\nfahrenheit = {}\nkeep_running = {}\nscreen_on = {}\nextra_delay_ms = {}\n",
        cfg.brightness, cfg.rotate, cfg.flip, cfg.fahrenheit, cfg.keep_running, cfg.screen_on, cfg.extra_delay_ms
    );
    if let Some(t) = themes.get(cfg.theme_index) {
        let kind = if t.custom { "own_theme" } else { "built_in_theme" };
        out += &format!("{kind} = {}\n", t.name);
    }
    out
}

/// Anything missing or out of range keeps its default.
pub fn from_text(text: &str, themes: &[&ThemeEntry]) -> AppConfig {
    let mut cfg = AppConfig::default();
    for line in text.lines() {
        let Some((name, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match name.trim() {
            "brightness" => cfg.brightness = value.parse().unwrap_or(cfg.brightness),
            "rotate" => {
                if let Ok(v @ (0 | 90 | 180 | 270)) = value.parse() {
                    cfg.rotate = v;
                }
            }
            "flip" => {
                if let Ok(v @ 0..=3) = value.parse() {
                    cfg.flip = v;
                }
            }
            "fahrenheit" => cfg.fahrenheit = value.parse().unwrap_or(cfg.fahrenheit),
            "keep_running" => cfg.keep_running = value.parse().unwrap_or(cfg.keep_running),
            "screen_on" => cfg.screen_on = value.parse().unwrap_or(cfg.screen_on),
            "extra_delay_ms" => {
                if let Ok(v @ 0..=5000) = value.parse() {
                    cfg.extra_delay_ms = v;
                }
            }
            kind @ ("own_theme" | "built_in_theme") => {
                let custom = kind == "own_theme";
                cfg.theme_index = themes
                    .iter()
                    .position(|t| t.custom == custom && t.name.trim() == value)
                    .unwrap_or(0);
            }
            _ => {}
        }
    }
    cfg
}

/// Saves the settings shortly after they change.
pub struct Saver {
    path: PathBuf,
    saved: String,
    pending: Option<(String, Instant)>,
}

impl Saver {
    /// `current` is what was just loaded, so an unchanged run writes nothing.
    pub fn new(path: PathBuf, current: String) -> Self {
        Self { path, saved: current, pending: None }
    }

    /// Call often with the current settings.
    pub fn update(&mut self, text: String) -> std::io::Result<()> {
        if text == self.saved {
            self.pending = None;
            return Ok(());
        }
        match &self.pending {
            Some((waiting, since)) if *waiting == text => {
                if since.elapsed() >= SETTLE {
                    return self.flush(text);
                }
            }
            _ => self.pending = Some((text, Instant::now())),
        }
        Ok(())
    }

    /// Saves now if anything changed, for use on exit.
    pub fn flush(&mut self, text: String) -> std::io::Result<()> {
        self.pending = None;
        if text != self.saved {
            let result = write_file(&self.path, &text);
            // Even if it failed: retrying every second wouldn't help.
            self.saved = text;
            return result;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn themes() -> Vec<ThemeEntry> {
        let mut list = crate::built_in_themes();
        let mut own = list[0].clone();
        own.custom = true;
        own.name = "Nebula".into(); // same name as a built-in one
        list.push(own.clone());
        own.name = "Gauge = blue".into();
        list.push(own);
        list
    }

    #[test]
    fn every_setting_survives_a_round_trip() {
        let list = themes();
        let refs: Vec<&ThemeEntry> = list.iter().collect();
        for theme_index in [1, 30, 31] {
            let cfg = AppConfig {
                brightness: 42,
                flip: 3,
                rotate: 270,
                fahrenheit: true,
                keep_running: false,
                screen_on: true,
                extra_delay_ms: 1500,
                theme_index,
            };
            assert_eq!(from_text(&to_text(&cfg, &refs), &refs), cfg);
        }
    }

    #[test]
    fn bad_values_keep_the_defaults() {
        let list = themes();
        let refs: Vec<&ThemeEntry> = list.iter().collect();
        let text = "brightness = 900\nrotate = 45\nflip = 7\nfahrenheit = maybe\nextra_delay_ms = -1\nown_theme = Deleted\nnonsense\n";
        assert_eq!(from_text(text, &refs), AppConfig::default());
        assert_eq!(from_text("", &refs), AppConfig::default());
    }

    #[test]
    fn old_files_are_copied_once_and_kept() {
        let base = std::env::temp_dir().join(format!("displaypush-old-{}", std::process::id()));
        let (old, new) = (base.join("DisplayDeck"), base.join("DisplayPush"));
        bring_over_old_files(&new).unwrap(); // nothing to copy
        assert!(!new.exists());
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("themes.txt"), "old themes").unwrap();
        std::fs::write(old.join("settings.txt"), "old settings").unwrap();
        bring_over_old_files(&new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("themes.txt")).unwrap(), "old themes");
        std::fs::write(new.join("settings.txt"), "newer").unwrap();
        bring_over_old_files(&new).unwrap();
        assert_eq!(std::fs::read_to_string(new.join("settings.txt")).unwrap(), "newer");
        assert_eq!(std::fs::read_to_string(old.join("settings.txt")).unwrap(), "old settings");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn saver_waits_for_changes_to_settle() {
        let dir = std::env::temp_dir().join(format!("displaypush-test-{}", std::process::id()));
        let path = dir.join("settings.txt");
        let mut saver = Saver::new(path.clone(), "a".into());
        saver.update("a".into()).unwrap();
        saver.update("b".into()).unwrap();
        assert!(!path.exists());
        std::thread::sleep(SETTLE + Duration::from_millis(100));
        saver.update("c".into()).unwrap(); // still moving
        assert!(!path.exists());
        std::thread::sleep(SETTLE + Duration::from_millis(100));
        saver.update("c".into()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "c");
        saver.flush("d".into()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "d");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

// Starting with Windows, through the same per-user list that Task Manager
// shows under Startup apps. No administrator rights needed.

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winreg::RegKey;

/// Opens the app in the tray, without its window.
pub const IN_TRAY: &str = "--in-tray";

const NAME: &str = "DisplayPush";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows remembers what was switched off in Task Manager.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Whether Windows will start the app at the next sign-in.
pub fn is_on() -> bool {
    Entry::real().is_on()
}

pub fn set(on: bool) -> Result<()> {
    Entry::real().set(on, &std::env::current_exe()?)
}

/// Points the entry here if the app was moved since it was made.
pub fn follow_move() {
    if let Ok(exe) = std::env::current_exe() {
        if let Err(e) = Entry::real().follow_move(&exe) {
            eprintln!("Couldn't update the Start with Windows entry: {e}");
        }
    }
}

/// The two registry keys, so tests can use others.
struct Entry {
    run: String,
    approved: String,
}

impl Entry {
    fn real() -> Self {
        Self { run: RUN.into(), approved: APPROVED.into() }
    }

    fn command(&self) -> Option<String> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(&self.run).ok()?;
        key.get_value(NAME).ok()
    }

    fn is_on(&self) -> bool {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let choice = user.open_subkey(&self.approved).and_then(|k| k.get_raw_value(NAME));
        // An odd first byte means it was switched off in Task Manager.
        let switched_off = choice.is_ok_and(|v| v.bytes.first().is_some_and(|b| b % 2 == 1));
        self.command().is_some() && !switched_off
    }

    fn set(&self, on: bool, exe: &Path) -> Result<()> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        // Without a choice from Task Manager, the entry counts as on.
        if let Ok(key) = user.open_subkey_with_flags(&self.approved, KEY_SET_VALUE) {
            missing_is_fine(key.delete_value(NAME))?;
        }
        let (key, _) = user.create_subkey(&self.run)?;
        if !on {
            return missing_is_fine(key.delete_value(NAME));
        }
        let exe = exe.to_str().ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
        key.set_value(NAME, &format!("\"{exe}\" {IN_TRAY}"))
    }

    fn follow_move(&self, exe: &Path) -> Result<()> {
        let Some(command) = self.command() else { return Ok(()) };
        let old = command.split('"').nth(1).map(PathBuf::from);
        // Another copy that's still there keeps its entry.
        if old.is_some_and(|old| old.exists()) {
            return Ok(());
        }
        let exe = exe.to_str().ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.run)?;
        key.set_value(NAME, &format!("\"{exe}\" {IN_TRAY}"))
    }
}

fn missing_is_fine(result: Result<()>) -> Result<()> {
    match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winreg::{enums::RegType, RegValue};

    #[test]
    fn turns_on_and_off_and_respects_task_manager() {
        // Its own keys: the real startup list is never touched.
        let base = format!(r"Software\DisplayPush-test-{}", std::process::id());
        let entry = Entry { run: format!(r"{base}\Run"), approved: format!(r"{base}\Approved") };
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let here = std::env::current_exe().unwrap();

        assert!(!entry.is_on());
        entry.set(false, &here).unwrap(); // nothing there yet is fine
        entry.set(true, &here).unwrap();
        assert!(entry.is_on());
        assert_eq!(entry.command().unwrap(), format!("\"{}\" --in-tray", here.display()));

        let (approved, _) = user.create_subkey(&entry.approved).unwrap();
        let choice = |first| RegValue { bytes: vec![first, 0, 0, 0].into(), vtype: RegType::REG_BINARY };
        approved.set_raw_value(NAME, &choice(3)).unwrap();
        assert!(!entry.is_on(), "switched off in Task Manager");
        approved.set_raw_value(NAME, &choice(2)).unwrap();
        assert!(entry.is_on());
        approved.set_raw_value(NAME, &choice(3)).unwrap();
        entry.set(true, &here).unwrap();
        assert!(entry.is_on(), "switched on again here");

        // Moved: a copy that's still there keeps the entry, a missing one doesn't.
        entry.follow_move(Path::new(r"C:\new\displaypush.exe")).unwrap();
        assert!(entry.command().unwrap().contains(here.to_str().unwrap()));
        entry.set(true, Path::new(r"C:\gone\displaypush.exe")).unwrap();
        entry.follow_move(&here).unwrap();
        assert!(entry.command().unwrap().contains(here.to_str().unwrap()));

        entry.set(false, &here).unwrap();
        assert!(!entry.is_on() && entry.command().is_none());
        entry.follow_move(&here).unwrap();
        assert!(entry.command().is_none(), "off stays off");
        user.delete_subkey_all(&base).unwrap();
    }
}

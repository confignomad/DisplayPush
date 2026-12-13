// Switches the screen off before the PC sleeps or shuts down, and brings the
// theme back after sleep.
//
// The screen keeps its USB power while the PC sleeps, so without this it shows
// the last readings for hours, as if they were live. Its USB connection also
// gets stuck if it's on during sleep, until its power is cut.
//
// Windows tells every top-level window about this, and waits a moment for the
// answer. A hidden one of our own, on its own thread, hears it even while the
// app is in the tray.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::Duration;

use windows_sys::core::w;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::RegisterSuspendResumeNotification;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    WM_ENDSESSION, WM_POWERBROADCAST, WNDCLASSW, WS_OVERLAPPED,
};

use crate::pusher::Pusher;

/// Windows gives programs about two seconds before it sleeps anyway.
const LIMIT: Duration = Duration::from_millis(1800);

thread_local! {
    static SCREEN: RefCell<Option<Pusher>> = const { RefCell::new(None) };
}

/// Watches for sleep and shutdown until the app exits.
pub fn watch(screen: Pusher) {
    std::thread::spawn(move || {
        SCREEN.set(Some(screen));
        let window = open_window();
        if window.is_null() {
            eprintln!("Can't watch for sleep: {}", std::io::Error::last_os_error());
            return;
        }
        // SAFETY: the window is ours and lives as long as this thread. PCs with
        // "modern standby" only tell windows that asked.
        unsafe {
            RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE);
            let mut message = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    });
}

fn open_window() -> *mut c_void {
    let name = w!("DisplayPush-power");
    // SAFETY: the names are constants, and `heard` has the signature that
    // Windows expects. Registering twice fails harmlessly.
    unsafe {
        let app = GetModuleHandleW(std::ptr::null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(heard),
            hInstance: app,
            lpszClassName: name,
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        let none = std::ptr::null_mut();
        // Never shown. It can't be a message-only window: those aren't told.
        CreateWindowExW(0, name, name, WS_OVERLAPPED, 0, 0, 0, 0, none, none, app, std::ptr::null())
    }
}

unsafe extern "system" fn heard(window: *mut c_void, message: u32, w: usize, l: isize) -> isize {
    let with_screen = |action: &dyn Fn(&Pusher)| {
        SCREEN.with_borrow(|screen| screen.iter().for_each(action));
    };
    match (message, w as u32) {
        (WM_POWERBROADCAST, PBT_APMSUSPEND) => with_screen(&|s| s.sleep(LIMIT)),
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) => {
            with_screen(&Pusher::wake);
        }
        // Signing out, restarting or shutting down, and nobody stopped it.
        (WM_ENDSESSION, ending) if ending != 0 => with_screen(&|s| s.sleep(LIMIT)),
        // SAFETY: the same values Windows gave us.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    // "Handled": 1 for power messages, 0 for the end of a session.
    isize::from(message == WM_POWERBROADCAST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::Sensors;

    /// The messages Windows sends, without putting the PC to sleep.
    #[test]
    fn sleep_wake_and_shutdown_reach_the_screen() {
        let screen = Pusher::new(Sensors::start());
        SCREEN.set(Some(screen.clone()));
        let window = open_window();
        assert!(!window.is_null());
        let tell = |message, w: u32| unsafe { heard(window, message, w as usize, 0) };
        assert_eq!(tell(WM_POWERBROADCAST, PBT_APMSUSPEND), 1);
        assert!(screen.is_asleep());
        assert_eq!(tell(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC), 1);
        assert!(!screen.is_asleep());
        tell(WM_ENDSESSION, 0); // the shutdown was called off
        assert!(!screen.is_asleep());
        assert_eq!(tell(WM_ENDSESSION, 1), 0);
        assert!(screen.is_asleep());
        SCREEN.set(None);
    }
}

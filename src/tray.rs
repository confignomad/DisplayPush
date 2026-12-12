// The icon by the clock that keeps the screen running after the window closes.
//
// egui stops calling the app while its window is hidden, so showing the window
// and quitting go straight to Windows instead of through egui.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, IsIconic, PostMessageW, SetForegroundWindow, ShowWindow, ASFW_ANY,
    SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CLOSE, WM_PAINT,
};

const ICON: usize = 32;

/// Another copy signals this to have the open one show its window. Held until
/// the app exits. It's a Windows handle, kept as a number so threads can share it.
pub struct OnlyCopy(usize);

impl OnlyCopy {
    /// None if DisplayPush is already open. That copy is asked to show itself.
    pub fn claim() -> Option<Self> {
        // SAFETY: plain Windows calls with a constant name and no pointers kept.
        unsafe {
            let event = CreateEventW(std::ptr::null(), 0, 0, w!("Local\\DisplayPush-show"));
            if !event.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(event);
                return None;
            }
            Some(Self(event as usize))
        }
    }
}

/// The app's window. Windows ignores calls for one that's gone.
#[derive(Clone, Copy)]
struct Window(isize);

impl Window {
    fn handle(self) -> *mut c_void {
        self.0 as *mut c_void
    }

    fn show(self) {
        // SAFETY: Windows checks the window handle itself.
        unsafe {
            let minimized = IsIconic(self.handle()) != 0;
            ShowWindow(self.handle(), if minimized { SW_RESTORE } else { SW_SHOW });
            SetForegroundWindow(self.handle());
        }
    }

    fn hide(self) {
        // Minimized first, because eframe retries redraws nonstop for a window
        // that's only hidden, which keeps a processor core busy.
        // SAFETY: as above.
        unsafe {
            ShowWindow(self.handle(), SW_MINIMIZE);
            ShowWindow(self.handle(), SW_HIDE);
        }
    }

    fn close(self) {
        // SAFETY: as above.
        unsafe { PostMessageW(self.handle(), WM_CLOSE, 0, 0) };
    }
}

/// eframe only acts on a close when the window next redraws, which a hidden or
/// minimized one never does. So every close asks for that as well.
unsafe extern "system" fn redraw_after_close(
    window: *mut c_void,
    message: u32,
    w: usize,
    l: isize,
    _id: usize,
    _data: usize,
) -> isize {
    if message == WM_CLOSE {
        PostMessageW(window, WM_PAINT, 0, 0);
    }
    DefSubclassProc(window, message, w, l)
}

pub struct Tray {
    window: Window,
    quitting: Arc<AtomicBool>,
    /// The icon disappears when this is dropped.
    _icon: TrayIcon,
}

impl Tray {
    pub fn new(app: &impl HasWindowHandle, only: OnlyCopy) -> Result<Self, String> {
        let window = match app.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => Window(h.hwnd.get()),
            _ => return Err(String::from("the window has no handle")),
        };
        // SAFETY: called on the window's own thread, and the function lives forever.
        unsafe { SetWindowSubclass(window.handle(), Some(redraw_after_close), 1, 0) };
        std::thread::spawn(move || {
            // SAFETY: the event stays open until the app exits.
            while unsafe { WaitForSingleObject(only.0 as *mut c_void, INFINITE) } == WAIT_OBJECT_0 {
                window.show();
            }
        });

        let open = MenuItem::new("Open DisplayPush", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::with_items(&[&open, &quit]).map_err(|e| e.to_string())?;
        let quitting = Arc::new(AtomicBool::new(false));
        let (quit_id, quit_flag) = (quit.id().clone(), quitting.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if e.id == quit_id {
                quit_flag.store(true, Ordering::Relaxed);
                window.close();
            } else {
                window.show();
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                window.show();
            }
        }));
        let size = ICON as u32;
        let icon = Icon::from_rgba(icon_pixels(), size, size).map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("DisplayPush")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { window, quitting, _icon: icon })
    }

    pub fn hide_window(&self) {
        self.window.hide();
    }

    /// Quit was picked from the icon's menu.
    pub fn quitting(&self) -> bool {
        self.quitting.load(Ordering::Relaxed)
    }
}

/// A dark disc with a gauge ring, like the app's themes.
fn icon_pixels() -> Vec<u8> {
    let middle = (ICON as f32 - 1.0) / 2.0;
    let mut out = Vec::with_capacity(ICON * ICON * 4);
    for y in 0..ICON {
        for x in 0..ICON {
            let (dx, dy) = (x as f32 - middle, y as f32 - middle);
            let far = dx.hypot(dy);
            // The gap is the quarter at the bottom.
            let on_ring = (far - 11.0).abs() < 2.5 && dy < dx.abs();
            let color = if on_ring { crate::ACCENT } else { crate::SIDEBAR_BG };
            let edge = ((16.0 - far).clamp(0.0, 1.0) * 255.0) as u8;
            out.extend_from_slice(&[color.r(), color.g(), color.b(), edge]);
        }
    }
    out
}

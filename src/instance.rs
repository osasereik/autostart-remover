//! Single-instance guard. The first copy owns a named mutex and listens on a named
//! event; a second copy signals the event (which brings the first one's window
//! back) and exits.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    SW_SHOW, WM_NULL,
};

const MUTEX: PCWSTR = w!("Local\\AutostartManager.Instance");
/// Signalled by a second launch: "bring your window forward".
pub const SHOW_EVENT: &str = "Local\\AutostartManager.Show";
/// Signalled by the uninstaller: "exit so your files can be removed".
pub const QUIT_EVENT: &str = "Local\\AutostartManager.Quit";
pub const WINDOW_TITLE: &str = "Autostart Manager";

pub struct Guard(HANDLE);

// The handle is only ever closed on drop.
unsafe impl Send for Guard {}

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Try to become the one running instance. `wait_ms` lets a relaunched (elevated)
/// copy wait for its predecessor to exit.
pub fn acquire(wait_ms: u64) -> Option<Guard> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
    loop {
        unsafe {
            if let Ok(h) = CreateMutexW(None, false, MUTEX) {
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    return Some(Guard(h));
                }
                let _ = CloseHandle(h);
            }
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

fn signal(name: &str) -> bool {
    let name = HSTRING::from(name);
    unsafe {
        match OpenEventW(EVENT_MODIFY_STATE, false, &name) {
            Ok(ev) => {
                let ok = SetEvent(ev).is_ok();
                let _ = CloseHandle(ev);
                ok
            }
            Err(_) => false,
        }
    }
}

/// Ask the running instance to show its window. False if it could not be reached
/// (for example it runs elevated and we do not).
pub fn signal_existing() -> bool {
    signal(SHOW_EVENT)
}

/// Ask the running instance to exit. False if there is none or it is out of reach.
pub fn signal_quit() -> bool {
    signal(QUIT_EVENT)
}

/// Call `on_signal` every time another process signals the named event.
pub fn listen(name: &'static str, on_signal: impl Fn() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        // HANDLE is not Send, so it is created and used entirely on this thread.
        let Ok(ev) = CreateEventW(None, false, false, &HSTRING::from(name)) else { return };
        loop {
            WaitForSingleObject(ev, INFINITE);
            on_signal();
        }
    });
}

/// This process's main window, found by title and owner. The handle is remembered,
/// since this is asked on every frame.
pub fn own_window() -> Option<HWND> {
    use std::sync::atomic::{AtomicIsize, Ordering};
    static CACHED: AtomicIsize = AtomicIsize::new(0);
    let cached = HWND(CACHED.load(Ordering::Relaxed) as *mut _);
    if !cached.is_invalid() && unsafe { IsWindow(Some(cached)).as_bool() } {
        return Some(cached);
    }
    let found = find_own_window()?;
    CACHED.store(found.0 as isize, Ordering::Relaxed);
    Some(found)
}

fn find_own_window() -> Option<HWND> {
    let title = HSTRING::from(WINDOW_TITLE);
    let me = std::process::id();
    let mut prev: Option<HWND> = None;
    unsafe {
        // Another program can have a window with the same title (an Explorer window
        // on a folder of that name), so check which process each match belongs to.
        for _ in 0..64 {
            let Ok(hwnd) = FindWindowExW(None, prev, PCWSTR::null(), &title) else { return None };
            if hwnd.is_invalid() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == me {
                return Some(hwnd);
            }
            prev = Some(hwnd);
        }
    }
    None
}

/// Whether the main window is on screen (false while hidden in the tray). None
/// before the window exists.
pub fn window_visible() -> Option<bool> {
    own_window().map(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() })
}

/// Cloak or uncloak the main window. A cloaked window counts as visible but is not
/// drawn on screen; used to start in the tray without the window flashing up.
pub fn set_cloaked(cloaked: bool) {
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
    if let Some(hwnd) = own_window() {
        let value: i32 = cloaked.into();
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &value as *const i32 as *const _, 4);
        }
    }
}

/// Show and focus the main window with plain Win32 calls. Used when the window is
/// hidden in the tray, where the UI loop is asleep and cannot do it itself.
pub fn show_own_window() {
    if let Some(hwnd) = own_window() {
        unsafe {
            let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(hwnd);
            // Nudge the message loop so the next frame is drawn straight away.
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

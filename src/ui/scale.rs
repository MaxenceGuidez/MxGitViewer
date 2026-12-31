//! Size of the whole interface. GPUI follows the scale of the screen for everything: drawing, mouse and layout. It is told
//! that the screen has another one, as Windows does when a window moves between two screens.

use gpui::Window;
use mx_git_viewer::settings::Scale;
use std::sync::atomic::{AtomicU16, Ordering};

static PERCENT: AtomicU16 = AtomicU16::new(100);

/// Follows the scale of the window from now on, which starts as Windows made it.
pub fn install(window: &Window, scale: Scale) {
    PERCENT.store(scale.percent(), Ordering::Relaxed);
    platform::install(window);
    if scale != Scale::default() {
        platform::update();
    }
}

pub fn apply(scale: Scale) {
    if PERCENT.swap(scale.percent(), Ordering::Relaxed) != scale.percent() {
        platform::update();
    }
}

/// Size of a length of the window without this scale, as the one that the settings keep.
pub fn unscaled(length: f32) -> f32 {
    length * f32::from(PERCENT.load(Ordering::Relaxed)) / 100.
}

#[cfg(windows)]
mod platform {
    use super::PERCENT;
    use gpui::Window;
    use raw_window_handle::RawWindowHandle;
    use std::cell::Cell;
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, IsIconic, IsZoomed, PostMessageW, SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, WM_APP,
        WM_DPICHANGED, WM_SIZE,
    };

    const UPDATE: u32 = WM_APP + 0x2A1;

    thread_local! {
        static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
        /// The window was minimized when it had to change.
        static IS_LATE: Cell<bool> = const { Cell::new(false) };
    }

    pub fn install(window: &Window) {
        let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
        let hwnd: HWND = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
        // SAFETY: the window belongs to this thread, and the function lives as long as the application
        if unsafe { SetWindowSubclass(hwnd, Some(watch), 1, 0) }.as_bool() {
            WINDOW.set(hwnd);
        }
    }

    /// Later: GPUI cannot be called back while it runs what asks for this.
    pub fn update() {
        let window: HWND = WINDOW.get();
        if window.is_invalid() { return; }
        // SAFETY: no pointer is involved
        let _ = unsafe { PostMessageW(Some(window), UPDATE, WPARAM(0), LPARAM(0)) };
    }

    fn scaled(dpi: u32) -> WPARAM {
        let dpi: usize = (dpi * u32::from(PERCENT.load(Ordering::Relaxed)) / 100) as usize;
        WPARAM(dpi << 16 | dpi)
    }

    /// Messages of the window, before GPUI.
    unsafe extern "system" fn watch(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        // SAFETY: Windows calls this with a window of this thread, and the rectangles outlive the calls
        unsafe {
            match message {
                WM_DPICHANGED => DefSubclassProc(window, message, scaled(w.0 as u32 & 0xFFFF), l),
                UPDATE if IsIconic(window).as_bool() => {
                    IS_LATE.set(true);
                    LRESULT(0)
                }
                UPDATE => {
                    let (mut outside, mut inside): (RECT, RECT) = (RECT::default(), RECT::default());
                    if GetWindowRect(window, &mut outside).is_err() { return LRESULT(0); }
                    let place: LPARAM = LPARAM(std::ptr::from_ref(&outside) as isize);
                    DefSubclassProc(window, WM_DPICHANGED, scaled(GetDpiForWindow(window)), place);
                    // Windows says nothing when the window keeps its size
                    if GetClientRect(window, &mut inside).is_ok() {
                        let size: isize = (inside.bottom as isize) << 16 | inside.right as isize;
                        let kind: u32 = if IsZoomed(window).as_bool() { SIZE_MAXIMIZED } else { SIZE_RESTORED };
                        DefSubclassProc(window, WM_SIZE, WPARAM(kind as usize), LPARAM(size));
                    }
                    LRESULT(0)
                }
                WM_SIZE if w.0 != SIZE_MINIMIZED as usize && IS_LATE.replace(false) => {
                    let answer: LRESULT = DefSubclassProc(window, message, w, l);
                    update();
                    answer
                }
                _ => DefSubclassProc(window, message, w, l),
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn install(_window: &gpui::Window) {}

    pub fn update() {}
}

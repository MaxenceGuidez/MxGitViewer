//! Writes why the application stops, at once.

use super::{Kind, LOGGER, flush, writer};
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicBool, Ordering};

/// Longest backtrace, in lines. The end of a deep one is only the start of the application.
const MAX_FRAMES: usize = 160;
/// Panic of the language itself, which follows the real one when nothing can catch it.
const CANNOT_UNWIND: &str = "panic in a function that cannot unwind";

thread_local! {
    static IS_EXPECTED: Cell<bool> = const { Cell::new(false) };
}

static HAS_CRASHED: AtomicBool = AtomicBool::new(false);

pub fn expect<T>(work: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IS_EXPECTED.set(self.0);
        }
    }
    let _restore: Restore = Restore(IS_EXPECTED.replace(true));
    work()
}

fn report(text: &str) {
    let Some(logger) = LOGGER.get() else { return };
    // what comes before tells how it happened. The thread that writes cannot wait for itself
    if std::thread::current().name() != Some("logs") {
        flush();
    }
    writer::write_now(&logger.directory, Kind::Crash, text);
}

pub fn catch() {
    let default: Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync> = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        on_panic(panic);
        default(panic);
    }));
    platform::catch();
}

fn on_panic(panic: &PanicHookInfo<'_>) {
    let message: &str = panic.payload_as_str().unwrap_or("no message");
    let place: String = panic.location().map_or_else(|| "an unknown place".into(), ToString::to_string);
    if IS_EXPECTED.get() {
        super::warning(format_args!("A damaged file stopped what reads it, at {place}: {message}"));
        return;
    }
    if message == CANNOT_UNWIND && HAS_CRASHED.load(Ordering::Relaxed) { return; }
    HAS_CRASHED.store(true, Ordering::Relaxed);
    let thread: std::thread::Thread = std::thread::current();
    let name: &str = thread.name().unwrap_or("without name");
    report(&format!("Panic at {place}, thread {name}: {message}\n{}", backtrace()));
}

/// Release builds have no names for the functions: their addresses are read with the symbols that the build keeps apart.
fn backtrace() -> String {
    let frames: Backtrace = Backtrace::force_capture();
    let (text, base): (String, String) = match cfg!(debug_assertions) {
        true => (frames.to_string(), String::new()),
        false => (format!("{frames:#}"), format!("Loaded at {:#x}\n", platform::base())),
    };
    let lines: Vec<&str> = text.lines().collect();
    let shown: String = lines[..lines.len().min(MAX_FRAMES)].join("\n");
    base + &shown
}

/// Name and version of the system.
pub fn system() -> String {
    platform::system().unwrap_or_else(|| std::env::consts::OS.into())
}

#[cfg(windows)]
mod platform {
    use super::report;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_STACK_OVERFLOW, HMODULE};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, EXCEPTION_RECORD, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW, GetModuleHandleW,
    };
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};

    pub fn catch() {
        // SAFETY: both functions are valid for as long as the application runs
        unsafe {
            SetUnhandledExceptionFilter(Some(on_exception));
            SetConsoleCtrlHandler(Some(on_console), 1);
        }
    }

    pub fn base() -> usize {
        // SAFETY: no name asks for the executable itself
        unsafe { GetModuleHandleW(std::ptr::null()) as usize }
    }

    /// Closing the terminal of a development build is not a crash.
    unsafe extern "system" fn on_console(_event: u32) -> i32 {
        crate::logs::end();
        0
    }

    /// What no panic tells: memory errors, in this application or in what Windows and the drivers load in it.
    unsafe extern "system" fn on_exception(exception: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows gives a valid record, or none
        let record: Option<&EXCEPTION_RECORD> =
            unsafe { exception.as_ref().and_then(|exception| exception.ExceptionRecord.as_ref()) };
        let Some(record) = record else { return EXCEPTION_CONTINUE_SEARCH };
        let name: &str = match record.ExceptionCode {
            EXCEPTION_ACCESS_VIOLATION => "access violation",
            EXCEPTION_STACK_OVERFLOW => "stack overflow",
            _ => "exception",
        };
        let place: String = place_of(record.ExceptionAddress);
        // a full stack has no room for more
        let frames: String = match record.ExceptionCode {
            EXCEPTION_STACK_OVERFLOW => String::new(),
            _ => super::backtrace(),
        };
        report(&format!("Stopped by Windows, {name} {:#010x} at {place}\n{frames}", record.ExceptionCode as u32));
        EXCEPTION_CONTINUE_SEARCH
    }

    /// `driver.dll+0x1234`.
    fn place_of(address: *const c_void) -> String {
        let mut module: HMODULE = std::ptr::null_mut();
        let mut name: [u16; 260] = [0; 260];
        // SAFETY: the module is found from an address in it, and the buffer has the size that is given
        let length: u32 = unsafe {
            let flags: u32 = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            if GetModuleHandleExW(flags, address.cast(), &mut module) == 0 { return format!("{address:p}"); }
            GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32)
        };
        let path: String = String::from_utf16_lossy(&name[..length as usize]);
        format!("{}+{:#x}", path.rsplit('\\').next().unwrap_or(&path), address as usize - module as usize)
    }

    /// `Windows 11 25H2 (26200.7462)`.
    pub fn system() -> Option<String> {
        let build: u32 = text("CurrentBuildNumber")?.parse().ok()?;
        let name: &str = if build >= 22_000 { "Windows 11" } else { "Windows 10" };
        let release: String = text("DisplayVersion").map(|release| format!(" {release}")).unwrap_or_default();
        Some(format!("{name}{release} ({build}.{})", number("UBR").unwrap_or_default()))
    }

    fn text(name: &str) -> Option<String> {
        let mut buffer: [u16; 64] = [0; 64];
        let size: usize = read(name, RRF_RT_REG_SZ, buffer.as_mut_ptr().cast(), size_of_val(&buffer))?;
        String::from_utf16(&buffer[..(size / 2).saturating_sub(1)]).ok()
    }

    fn number(name: &str) -> Option<u32> {
        let mut value: u32 = 0;
        read(name, RRF_RT_REG_DWORD, (&raw mut value).cast(), size_of::<u32>()).map(|_| value)
    }

    /// Value of the system, in a buffer of this many bytes. Returns how many were written.
    fn read(name: &str, kind: u32, buffer: *mut c_void, size: usize) -> Option<usize> {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, name): (Vec<u16>, Vec<u16>) = (wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), wide(name));
        let mut size: u32 = size as u32;
        // SAFETY: both names end with a zero, and the buffer has the size that is given
        let status: u32 = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), kind, std::ptr::null_mut(), buffer, &mut size)
        };
        (status == 0).then_some(size as usize)
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn catch() {}

    pub fn base() -> usize {
        0
    }

    pub fn system() -> Option<String> {
        None
    }
}

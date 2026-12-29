//! Keeps a single window: an application that starts gives its folder to the one that is already open.

use futures::channel::mpsc::UnboundedReceiver;
use std::path::{Path, PathBuf};

pub enum Instance {
    /// Folders asked for by the applications that start later, none when they only bring this one to the front.
    First(UnboundedReceiver<Option<PathBuf>>),
    /// Another one is open, and took over.
    HandedOver,
    /// Nothing is shared: the window opens as if it was alone.
    Unknown,
}

pub fn start(requested: Option<&Path>) -> Instance {
    platform::start(requested)
}

#[cfg(windows)]
mod platform {
    use super::Instance;
    use crate::settings::Settings;
    use futures::channel::mpsc::{UnboundedSender, unbounded};
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io::{Read as _, Write as _};
    use std::mem::ManuallyDrop;
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    use std::os::windows::io::FromRawHandle as _;
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    /// Longest name of a pipe.
    const MAX_NAME: usize = 256;

    /// The one of this user. Development builds are apart: they are meant to run beside the installed application.
    fn pipe_name() -> Option<String> {
        let folder: String = Settings::directory()?.to_string_lossy().replace('\\', "/");
        let suffix: &str = if cfg!(debug_assertions) { "#dev" } else { "" };
        let name: String = format!(r"\\.\pipe\{folder}{suffix}");
        (name.encode_utf16().count() <= MAX_NAME).then_some(name)
    }

    pub fn start(requested: Option<&Path>) -> Instance {
        let Some(name) = pipe_name() else { return Instance::Unknown };
        if hand_over(&name, requested) { return Instance::HandedOver; }
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero
        let pipe: HANDLE = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                4096,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            // both started at the same time
            return if hand_over(&name, requested) { Instance::HandedOver } else { Instance::Unknown };
        }
        let (sender, receiver) = unbounded();
        let pipe: usize = pipe as usize;
        std::thread::spawn(move || listen(pipe as HANDLE, &sender));
        Instance::First(receiver)
    }

    fn hand_over(name: &str, requested: Option<&Path>) -> bool {
        // the one that opens starts from another folder
        let path: Option<PathBuf> = requested.map(|path| std::path::absolute(path).unwrap_or_else(|_| path.to_owned()));
        let message: Vec<u8> =
            path.iter().flat_map(|path| path.as_os_str().encode_wide()).flat_map(u16::to_le_bytes).collect();
        for _ in 0..20 {
            match OpenOptions::new().write(true).open(name) {
                Ok(mut pipe) => {
                    // Windows only lets an application that the user just started bring a window to the front
                    // SAFETY: no pointer is involved
                    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                    return pipe.write_all(&message).is_ok();
                }
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return false,
            }
        }
        false
    }

    /// Reads one folder after the other, for as long as the application runs.
    fn listen(pipe: HANDLE, sender: &UnboundedSender<Option<PathBuf>>) {
        // SAFETY: the pipe stays open until the application ends, so the file must never close it
        let mut file: ManuallyDrop<File> = ManuallyDrop::new(unsafe { File::from_raw_handle(pipe.cast()) });
        loop {
            // SAFETY: the handle is valid, and there is no other operation on it
            let is_connected: bool = unsafe {
                ConnectNamedPipe(pipe, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
            };
            if !is_connected { return; }
            let mut message: Vec<u8> = Vec::new();
            let is_read: bool = file.read_to_end(&mut message).is_ok();
            // SAFETY: same handle
            unsafe { DisconnectNamedPipe(pipe) };
            if !is_read { continue; }
            let path: Vec<u16> = message.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
            let path: Option<PathBuf> = (!path.is_empty()).then(|| PathBuf::from(OsString::from_wide(&path)));
            if sender.unbounded_send(path).is_err() { return; }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::Instance;
    use std::path::Path;

    pub fn start(_requested: Option<&Path>) -> Instance {
        Instance::Unknown
    }
}

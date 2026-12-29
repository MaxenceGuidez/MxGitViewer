//! What the Explorer of Windows shares with other applications: the recycle bin and the files of the clipboard.

use anyhow::Result;
use std::path::{Path, PathBuf};

/// Files of the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    pub paths: Vec<PathBuf>,
    /// They go away from where they are once pasted.
    pub is_cut: bool,
}

#[cfg(windows)]
mod platform {
    use super::Copied;
    use anyhow::{Context as _, Result, ensure};
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{CloseHandle, GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE};
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::Shell::{
        DROPFILES, DragQueryFileW, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
        SHFILEOPSTRUCTW, SHFileOperationW, SHOP_FILEPATH, SHObjectProperties,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// Paths one after the other, each with a zero at its end, and another one after the last.
    fn list_of(paths: &[PathBuf]) -> Vec<u16> {
        paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).chain([0]).collect()
    }

    pub fn recycle(paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() { return Ok(()); }
        let from: Vec<u16> = list_of(paths);
        // asks before what the bin cannot take
        let flags: u32 = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT;
        let mut operation: SHFILEOPSTRUCTW =
            SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: from.as_ptr(), fFlags: flags as u16, ..Default::default() };
        // SAFETY: the list of paths ends with two zeros and outlives the call
        let status: i32 = unsafe { SHFileOperationW(&mut operation) };
        ensure!(status == 0, "Cannot delete {}. It may be in use.", paths[0].display());
        ensure!(operation.fAnyOperationsAborted == 0, "Nothing was deleted");
        Ok(())
    }

    pub fn run(program: &Path) -> Result<()> {
        let file: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
        let mut execution: SHELLEXECUTEINFOW = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpFile: file.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: the structure and the path, which ends with a zero, outlive the call
        if unsafe { ShellExecuteExW(&mut execution) } == 0 { return Err(std::io::Error::last_os_error().into()); }
        if execution.hProcess.is_null() { return Ok(()); }
        // SAFETY: the handle belongs to this function, which closes it once
        unsafe {
            WaitForSingleObject(execution.hProcess, INFINITE);
            CloseHandle(execution.hProcess);
        }
        Ok(())
    }

    /// Closes the clipboard once it is dropped.
    struct Clipboard;

    impl Clipboard {
        fn open() -> Option<Self> {
            // SAFETY: no pointer is involved
            (unsafe { OpenClipboard(std::ptr::null_mut()) } != 0).then_some(Self)
        }
    }

    impl Drop for Clipboard {
        fn drop(&mut self) {
            // SAFETY: it was opened by this value
            unsafe { CloseClipboard() };
        }
    }

    fn move_or_copy_format() -> u32 {
        let name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
        // SAFETY: the name ends with a zero
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    fn put(format: u32, content: &[u8]) -> Result<()> {
        // SAFETY: the block is as large as the content, and belongs to the system once it is set
        unsafe {
            let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, content.len());
            ensure!(!block.is_null(), "There is no memory left");
            let target: *mut core::ffi::c_void = GlobalLock(block);
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(content.as_ptr(), target.cast::<u8>(), content.len());
                GlobalUnlock(block);
                if !SetClipboardData(format, block).is_null() { return Ok(()); }
            }
            GlobalFree(block);
        }
        anyhow::bail!("The clipboard is not available")
    }

    pub fn copy_files(copied: &Copied) -> Result<()> {
        let header: DROPFILES =
            DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: 1, ..Default::default() };
        let mut content: Vec<u8> = vec![0; size_of::<DROPFILES>()];
        // SAFETY: the buffer has the size of the header, which has no invalid bytes
        unsafe { content.as_mut_ptr().cast::<DROPFILES>().write_unaligned(header) };
        content.extend(list_of(&copied.paths).into_iter().flat_map(u16::to_le_bytes));
        let effect: u32 = if copied.is_cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
        let _clipboard: Clipboard = Clipboard::open().context("The clipboard is used by another application")?;
        // SAFETY: the clipboard is open
        ensure!(unsafe { EmptyClipboard() } != 0, "The clipboard is not available");
        put(CF_HDROP as u32, &content)?;
        put(move_or_copy_format(), &effect.to_le_bytes())
    }

    pub fn has_files() -> bool {
        // SAFETY: no pointer is involved
        unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) != 0 }
    }

    pub fn copied_files() -> Option<Copied> {
        if !has_files() { return None; }
        let _clipboard: Clipboard = Clipboard::open()?;
        // SAFETY: the clipboard stays open, and blocks are only read while they are locked
        unsafe {
            let drop: *mut core::ffi::c_void = GetClipboardData(CF_HDROP as u32);
            if drop.is_null() { return None; }
            let count: u32 = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let paths: Vec<PathBuf> = (0..count)
                .map(|index| {
                    let length: u32 = DragQueryFileW(drop, index, std::ptr::null_mut(), 0);
                    let mut path: Vec<u16> = vec![0; length as usize + 1];
                    DragQueryFileW(drop, index, path.as_mut_ptr(), length + 1);
                    std::ffi::OsString::from_wide(&path[..length as usize]).into()
                })
                .collect();
            let block: *mut core::ffi::c_void = GetClipboardData(move_or_copy_format());
            let mut effect: u32 = DROPEFFECT_COPY;
            if !block.is_null() && GlobalSize(block) >= size_of::<u32>() {
                let source: *mut core::ffi::c_void = GlobalLock(block);
                if !source.is_null() {
                    effect = source.cast::<u32>().read_unaligned();
                    GlobalUnlock(block);
                }
            }
            Some(Copied { paths, is_cut: effect & DROPEFFECT_MOVE != 0 })
        }
    }

    pub fn show_properties(path: &Path) {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path ends with a zero and outlives the call
        unsafe { SHObjectProperties(std::ptr::null_mut(), SHOP_FILEPATH as u32, path.as_ptr(), std::ptr::null()) };
    }

    pub fn forget_files() {
        let Some(_clipboard) = Clipboard::open() else { return };
        // SAFETY: the clipboard is open
        unsafe { EmptyClipboard() };
    }
}

#[cfg(not(windows))]
mod platform {
    use super::Copied;
    use anyhow::{Result, bail};
    use std::path::{Path, PathBuf};

    pub fn recycle(_paths: &[PathBuf]) -> Result<()> {
        bail!("Deleting files is only available on Windows")
    }

    pub fn run(_program: &Path) -> Result<()> {
        bail!("Running an installer is only available on Windows")
    }

    pub fn copy_files(_copied: &Copied) -> Result<()> {
        bail!("Copying files is only available on Windows")
    }

    pub fn has_files() -> bool {
        false
    }

    pub fn copied_files() -> Option<Copied> {
        None
    }

    pub fn show_properties(_path: &Path) {}

    pub fn forget_files() {}
}

/// Moves files and folders to the recycle bin.
pub fn recycle(paths: &[PathBuf]) -> Result<()> {
    platform::recycle(paths)
}

/// Runs a program the way a double click does, so that Windows can ask for its permissions, and waits until it closes.
pub fn run(program: &Path) -> Result<()> {
    platform::run(program)
}

/// Puts files in the clipboard, for this application and the others.
pub fn copy_files(copied: &Copied) -> Result<()> {
    platform::copy_files(copied)
}

/// Whether files can be pasted, without reading them.
pub fn has_files() -> bool {
    platform::has_files()
}

pub fn copied_files() -> Option<Copied> {
    platform::copied_files()
}

/// Empties the clipboard, once the files that were cut have moved.
pub fn forget_files() {
    platform::forget_files();
}

/// Opens the properties that the Explorer shows.
pub fn show_properties(path: &Path) {
    platform::show_properties(path);
}

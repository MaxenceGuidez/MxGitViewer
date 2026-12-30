//! Files dragged from other applications, and to them.
//!
//! GPUI tells where files from outside are but always answers that they would be copied, so this stands between Windows and
//! GPUI: the cursor tells what a drop does, or that it does nothing. On every move, the area under the mouse calls
//! `answer`. Without any, nothing can be dropped there.
//!
//! Files that leave go through Windows from the start, with `carry`. Over this application, GPUI still handles them as the
//! value given to `on_drag`: it only gets the moves of the mouse from here.

use super::model::{Document, native_path};
use super::widgets::refuse;
use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver};
use gpui::{App, Task, Window};
use mx_git_viewer::filesystem;
use mx_git_viewer::git::contents;
use mx_git_viewer::git::diff::DiffSource;
use mx_git_viewer::language::{later, tr, tr_error};
use mx_git_viewer::text;
use mx_git_viewer::settings::Settings;
use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};

const NOWHERE: &str = later("Drop files on the list of files to add them, or in the viewer to open them");

/// What a drop would do where the mouse is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Open,
    /// Into a folder with this name.
    Copy(String),
    Move(String),
    /// With the reason, shown to who drops there anyway.
    Refused(String),
}

/// State of the drag, as Windows last told it.
struct Drag {
    is_copy_asked: bool,
    is_move_asked: bool,
    /// Where the files come from lets them go away.
    can_move: bool,
    /// None when the area under the mouse does not care about files.
    answer: Option<Answer>,
}

thread_local! {
    static DRAG: RefCell<Drag> = const { RefCell::new(Drag {
        is_copy_asked: false,
        is_move_asked: false,
        can_move: false,
        answer: None,
    }) };
}

pub fn answer(answer: Answer) {
    DRAG.with_borrow_mut(|drag| drag.answer = Some(answer));
}

/// Whether files move into a folder instead of being copied. Same rules as the Explorer: Ctrl copies, Shift moves, and
/// files that stay on their drive move.
pub fn is_move(paths: &[PathBuf], folder: &Path) -> bool {
    let drive_of = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().to_ascii_lowercase(),
        _ => Default::default(),
    };
    DRAG.with_borrow(|drag| {
        if !drag.can_move || drag.is_copy_asked { return false; }
        drag.is_move_asked || paths.iter().all(|path| drive_of(path) == drive_of(folder))
    })
}

/// Answer of a folder. `name` is what the user knows it by.
pub fn answer_of(folder: &Path, name: String, paths: &[PathBuf]) -> Answer {
    let is_move: bool = is_move(paths, folder);
    match paths.iter().try_for_each(|path| filesystem::check_paste(path, folder, is_move)) {
        Err(error) => Answer::Refused(tr_error(&format!("{error:#}"))),
        Ok(()) if is_move => Answer::Move(name),
        Ok(()) => Answer::Copy(name),
    }
}

/// Takes over the drops of a window.
pub fn install(window: &Window, cx: &mut App) {
    let Some(mut refusals) = platform::install(window) else { return };
    let handle: gpui::AnyWindowHandle = window.window_handle();
    let listen = async move |refusals: &mut UnboundedReceiver<String>, cx: &mut gpui::AsyncApp| {
        while let Some(reason) = refusals.next().await {
            let _ = handle.update(cx, |_, window, cx| refuse(reason, window, cx));
        }
    };
    cx.spawn(async move |cx| listen(&mut refusals, cx).await).detach();
}

/// Lets the files that GPUI just started to drag go to other applications. Does nothing for the ones that are not on the
/// disk anymore.
pub fn carry(documents: Vec<Document>, workdir: PathBuf, window: &Window, cx: &mut App) {
    let Some(source) = platform::Source::of(window) else { return };
    let handle: gpui::AnyWindowHandle = window.window_handle();
    let is_old = |document: &Document| matches!(document, Document::Diff { source: DiffSource::Commit { .. }, .. });
    let can_move: bool = !documents.iter().any(is_old);
    let files: Task<Result<Vec<PathBuf>>> =
        cx.background_executor().spawn(async move { files_of(&documents, &workdir) });
    let carry = async move |cx: &mut gpui::AsyncApp| {
        let files: Vec<PathBuf> = match files.await {
            Ok(files) => files,
            Err(error) => {
                let _ = handle.update(cx, |_, window, cx| refuse(format!("{error:#}"), window, cx));
                return;
            }
        };
        if files.is_empty() || !cx.update(|cx| cx.has_active_drag()) { return; }
        // returns once the files are dropped, and must not hold the application meanwhile
        let result: Result<()> = source.drag(&files, can_move);
        let _ = handle.update(cx, |_, window, cx| {
            cx.stop_active_drag(window);
            if let Err(error) = result {
                refuse(text!("Cannot drag these files: {error}", error = tr_error(&format!("{error:#}"))), window, cx);
            }
        });
        source.release();
    };
    cx.spawn(async move |cx| carry(cx).await).detach();
}

/// Where the files are on the disk. Versions of a commit are written there first.
fn files_of(documents: &[Document], workdir: &Path) -> Result<Vec<PathBuf>> {
    let folder: Option<PathBuf> = Settings::dragged_files();
    if let Some(folder) = &folder {
        contents::clear_exports(folder);
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for document in documents {
        match (document, &folder) {
            (Document::Diff { source: source @ DiffSource::Commit { .. }, change }, Some(folder)) => {
                files.push(contents::export(workdir, source, change, folder)?);
            }
            _ => files.extend(Some(native_path(workdir, document.path())).filter(|path| path.exists())),
        }
    }
    Ok(files)
}

#[cfg(windows)]
mod platform {
    use super::{Answer, DRAG, Drag, NOWHERE, UnboundedReceiver, mpsc, tr};
    use futures::channel::mpsc::UnboundedSender;
    use gpui::Window;
    use raw_window_handle::RawWindowHandle;
    use std::cell::{Cell, RefCell};
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, GlobalFree, HGLOBAL, HWND, LPARAM, POINT, POINTL,
        S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropSource, IDropSource_Impl,
        IDropTarget, IDropTarget_Impl, RegisterDragDrop, RevokeDragDrop,
    };
    use windows::Win32::System::SystemServices::{
        MK_CONTROL, MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        BHID_DataObject, DROPDESCRIPTION, DROPIMAGE_COPY, DROPIMAGE_INVALID, DROPIMAGE_LINK, DROPIMAGE_MOVE, DROPIMAGE_NONE,
        DROPIMAGETYPE, ILFree, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetPropW, IDC_ARROW, LoadCursorW, SendMessageW, SetCursor, WM_LBUTTONUP, WM_MOUSEMOVE,
    };
    use windows::core::{BOOL, HRESULT, Interface as _, PCWSTR, Ref, Result, implement, w};

    /// Place out of any window.
    const AWAY: POINT = POINT { x: -10_000, y: -10_000 };

    thread_local! {
        /// The files over the window come from it.
        static IS_OURS: Cell<bool> = const { Cell::new(false) };
        /// They are over an area that does not care about files.
        static IS_NEUTRAL: Cell<bool> = const { Cell::new(false) };
    }

    fn window_of(window: &Window) -> Option<HWND> {
        let handle: RawWindowHandle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw();
        let RawWindowHandle::Win32(handle) = handle else { return None };
        Some(HWND(handle.hwnd.get() as *mut core::ffi::c_void))
    }

    /// Gives GPUI a message of the mouse, at a place of the window.
    fn tell(window: HWND, message: u32, keys: MODIFIERKEYS_FLAGS, place: POINT) {
        let place: u32 = u32::from(place.y as i16 as u16) << 16 | u32::from(place.x as i16 as u16);
        // SAFETY: no pointer is involved
        unsafe { SendMessageW(window, message, Some(WPARAM(keys.0 as usize)), Some(LPARAM(place as i32 as isize))) };
    }

    fn place_in(window: HWND, place: &POINTL) -> POINT {
        let mut place: POINT = POINT { x: place.x, y: place.y };
        // SAFETY: the place outlives the call
        let _ = unsafe { ScreenToClient(window, &mut place) };
        place
    }

    /// Window that files leave from.
    pub struct Source(HWND);

    impl Source {
        pub fn of(window: &Window) -> Option<Self> {
            window_of(window).map(Self)
        }

        /// Returns once the files are dropped somewhere, or nowhere.
        pub fn drag(&self, files: &[PathBuf], can_move: bool) -> anyhow::Result<()> {
            // SAFETY: no pointer is involved
            let is_held: bool = unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) } < 0;
            if !is_held { return Ok(()); }
            let data: IDataObject = data_of(files)?;
            // a repository keeps its files, unless the user holds Shift
            let _ = put(&data, w!("Preferred DropEffect"), DROPEFFECT_COPY.0);
            let mut allowed: DROPEFFECT = DROPEFFECT_COPY | DROPEFFECT_LINK;
            if can_move {
                allowed |= DROPEFFECT_MOVE;
            }
            let hand: IDropSource = Hand.into();
            IS_OURS.set(true);
            // SAFETY: the window belongs to this thread. What the target did does not matter: when it moves files, it moves
            // them itself, and deleting them after a wrong answer would lose them.
            let result: Result<DROPEFFECT> = unsafe { SHDoDragDrop(Some(self.0), &data, &hand, allowed) };
            IS_OURS.set(false);
            result?;
            Ok(())
        }

        /// GPUI did not see the button go up.
        pub fn release(&self) {
            tell(self.0, WM_LBUTTONUP, MODIFIERKEYS_FLAGS(0), AWAY);
        }
    }

    /// Files the way the Explorer gives them.
    fn data_of(files: &[PathBuf]) -> Result<IDataObject> {
        let mut items: Vec<*const ITEMIDLIST> = Vec::new();
        // SAFETY: every path ends with a zero, and the items live until the object has them
        unsafe {
            let parsed: Result<()> = files.iter().try_for_each(|file| {
                let mut item: *mut ITEMIDLIST = std::ptr::null_mut();
                let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
                SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None)?;
                items.push(item);
                Ok(())
            });
            let data: Result<IDataObject> = parsed
                .and_then(|()| SHCreateShellItemArrayFromIDLists(&items))
                .and_then(|items| items.BindToHandler(None, &BHID_DataObject));
            items.into_iter().for_each(|item| ILFree(Some(item)));
            data
        }
    }

    #[implement(IDropSource)]
    struct Hand;

    #[allow(non_snake_case)]
    impl IDropSource_Impl for Hand_Impl {
        fn QueryContinueDrag(&self, is_escaped: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
            if is_escaped.as_bool() || keys.contains(MK_RBUTTON) { return DRAGDROP_S_CANCEL; }
            if keys.contains(MK_LBUTTON) { S_OK } else { DRAGDROP_S_DROP }
        }

        fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
            if !IS_NEUTRAL.get() { return DRAGDROP_S_USEDEFAULTCURSORS; }
            // SAFETY: this cursor belongs to the system
            unsafe { SetCursor(LoadCursorW(None, IDC_ARROW).ok()) };
            S_OK
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::System::Ole::{CF_HDROP, OleInitialize, ReleaseStgMedium};
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

        #[test]
        fn files_of_several_folders_leave_together() {
            let folder: PathBuf = std::env::temp_dir().join(format!("mx-git-viewer-drag-{}", std::process::id()));
            std::fs::create_dir_all(folder.join("a")).unwrap();
            let files: [PathBuf; 3] = [folder.join("a\\été 1.txt"), folder.join("b.txt"), folder.join("a")];
            files[..2].iter().for_each(|file| std::fs::write(file, "text").unwrap());
            // SAFETY: the buffers outlive the calls
            let given: Vec<PathBuf> = unsafe {
                OleInitialize(None).unwrap();
                let format: FORMATETC = FORMATETC {
                    cfFormat: CF_HDROP.0,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let data: IDataObject = data_of(&files).unwrap();
                put(&data, w!("Preferred DropEffect"), DROPEFFECT_COPY.0).unwrap();
                let mut medium: STGMEDIUM = data.GetData(&format).unwrap();
                let list: HDROP = HDROP(medium.u.hGlobal.0);
                let given: Vec<PathBuf> = (0..DragQueryFileW(list, u32::MAX, None))
                    .map(|index| {
                        let mut path: [u16; 1024] = [0; 1024];
                        let length: u32 = DragQueryFileW(list, index, Some(&mut path));
                        PathBuf::from(String::from_utf16(&path[..length as usize]).unwrap())
                    })
                    .collect();
                ReleaseStgMedium(&mut medium);
                given
            };
            // Windows gives back the whole name of a folder written with its short one
            let [given, files]: [Vec<PathBuf>; 2] = [&given[..], &files[..]]
                .map(|paths| paths.iter().map(|path| path.canonicalize().unwrap()).collect());
            std::fs::remove_dir_all(&folder).unwrap();
            assert_eq!(given, files);
        }
    }

    #[implement(IDropTarget)]
    struct Target {
        window: HWND,
        /// The one of GPUI.
        inner: IDropTarget,
        refusals: UnboundedSender<String>,
        /// What is dragged, with the answer last shown beside the cursor.
        shown: RefCell<Option<(IDataObject, Option<Answer>)>>,
    }

    pub fn install(window: &Window) -> Option<UnboundedReceiver<String>> {
        let hwnd: HWND = window_of(window)?;
        let (sender, refusals) = mpsc::unbounded();
        // SAFETY: the window belongs to this thread, and Windows keeps the target of a window in this property
        unsafe {
            let known: *mut core::ffi::c_void = GetPropW(hwnd, w!("OleDropTargetInterface")).0;
            let inner: IDropTarget = IDropTarget::from_raw_borrowed(&known)?.clone();
            let target: IDropTarget =
                Target { window: hwnd, inner: inner.clone(), refusals: sender, shown: RefCell::new(None) }.into();
            RevokeDragDrop(hwnd).ok()?;
            if RegisterDragDrop(hwnd, &target).is_err() {
                let _ = RegisterDragDrop(hwnd, &inner);
                return None;
            }
        }
        Some(refusals)
    }

    impl Target {
        /// Before GPUI asks the area under the mouse.
        fn listen(&self, keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) {
            DRAG.with_borrow_mut(|drag| {
                *drag = Drag {
                    is_copy_asked: keys.contains(MK_CONTROL),
                    is_move_asked: keys.contains(MK_SHIFT),
                    can_move: allowed.contains(DROPEFFECT_MOVE),
                    answer: None,
                };
            });
        }

        /// Files of this window only need GPUI to see the mouse.
        fn follow(&self, keys: MODIFIERKEYS_FLAGS, place: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
            self.listen(keys, allowed);
            tell(self.window, WM_MOUSEMOVE, keys, place_in(self.window, place));
            let answer: Option<Answer> = DRAG.with_borrow(|drag| drag.answer.clone());
            IS_NEUTRAL.set(answer.is_none());
            // without any effect, Windows would not tell that they are dropped
            answer.map_or(DROPEFFECT_COPY, |answer| effect_of(&answer, allowed))
        }

        fn reply(&self, allowed: DROPEFFECT) -> DROPEFFECT {
            let answer: Answer = current();
            let effect: DROPEFFECT = effect_of(&answer, allowed);
            if let Some((data, shown)) = &mut *self.shown.borrow_mut() && shown.as_ref() != Some(&answer) {
                let (image, message, name): (DROPIMAGETYPE, &str, &str) = match &answer {
                    Answer::Open => (DROPIMAGE_LINK, "Open", ""),
                    Answer::Copy(name) => (DROPIMAGE_COPY, "Copy to %1", name),
                    Answer::Move(name) => (DROPIMAGE_MOVE, "Move to %1", name),
                    Answer::Refused(_) => (DROPIMAGE_NONE, "", ""),
                };
                let _ = describe(data, image, message, name);
                *shown = Some(answer);
            }
            effect
        }

        fn forget(&self) {
            if let Some((data, _)) = self.shown.take() {
                let _ = describe(&data, DROPIMAGE_INVALID, "", "");
            }
        }
    }

    fn current() -> Answer {
        DRAG.with_borrow(|drag| drag.answer.clone()).unwrap_or_else(|| Answer::Refused(tr(NOWHERE).to_owned()))
    }

    fn effect_of(answer: &Answer, allowed: DROPEFFECT) -> DROPEFFECT {
        match answer {
            Answer::Open if allowed.contains(DROPEFFECT_LINK) => DROPEFFECT_LINK,
            Answer::Open | Answer::Copy(_) => DROPEFFECT_COPY,
            Answer::Move(_) => DROPEFFECT_MOVE,
            Answer::Refused(_) => DROPEFFECT_NONE,
        }
    }

    /// Text that ends with a zero, cut if it has to.
    fn letters<const SIZE: usize>(text: &str) -> [u16; SIZE] {
        let mut letters: [u16; SIZE] = [0; SIZE];
        letters[..SIZE - 1].iter_mut().zip(text.encode_utf16()).for_each(|(letter, unit)| *letter = unit);
        letters
    }

    /// Text beside the cursor.
    fn describe(data: &IDataObject, image: DROPIMAGETYPE, message: &str, name: &str) -> Result<()> {
        let mut description: DROPDESCRIPTION = DROPDESCRIPTION { r#type: image, ..Default::default() };
        description.szMessage = letters(message);
        description.szInsert = letters(name);
        put(data, w!("DropDescription"), description)
    }

    /// Adds something to what is dragged.
    fn put<T: Copy>(data: &IDataObject, format: PCWSTR, content: T) -> Result<()> {
        // SAFETY: the block has the size of the content, and belongs to `data` once it is set
        unsafe {
            let format: FORMATETC = FORMATETC {
                cfFormat: RegisterClipboardFormatW(format) as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, size_of::<T>())?;
            let target: *mut core::ffi::c_void = GlobalLock(block);
            if !target.is_null() {
                target.cast::<T>().write_unaligned(content);
                let _ = GlobalUnlock(block);
            }
            let medium: STGMEDIUM = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: block },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            };
            data.SetData(&format, &medium, true).inspect_err(|_| {
                let _ = GlobalFree(Some(block));
            })
        }
    }

    #[allow(non_snake_case)]
    impl IDropTarget_Impl for Target_Impl {
        fn DragEnter(
            &self,
            data: Ref<IDataObject>,
            keys: MODIFIERKEYS_FLAGS,
            place: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> Result<()> {
            let data: &IDataObject = data.ok()?;
            // SAFETY: Windows gives a valid place for the answer
            unsafe {
                let allowed: DROPEFFECT = *effect;
                if IS_OURS.get() {
                    *effect = self.follow(keys, place, allowed);
                    return Ok(());
                }
                self.listen(keys, allowed);
                // after a key, GPUI takes nothing as hovered until the mouse moves, which it does not do in a drag.
                // A move to the same place would not count.
                for place in [-1, -2] {
                    SendMessageW(self.window, WM_MOUSEMOVE, Some(WPARAM(0)), Some(LPARAM(place)));
                }
                self.inner.DragEnter(data, keys, *place, effect)?;
                // not files
                if *effect == DROPEFFECT_NONE { return Ok(()); }
                self.shown.replace(Some((data.clone(), None)));
                *effect = self.reply(allowed);
            }
            Ok(())
        }

        fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, place: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
            // SAFETY: same as above
            unsafe {
                let allowed: DROPEFFECT = *effect;
                if IS_OURS.get() {
                    *effect = self.follow(keys, place, allowed);
                    return Ok(());
                }
                if self.shown.borrow().is_none() {
                    *effect = DROPEFFECT_NONE;
                    return Ok(());
                }
                self.listen(keys, allowed);
                self.inner.DragOver(keys, *place, effect)?;
                *effect = self.reply(allowed);
            }
            Ok(())
        }

        /// Windows also calls this when files are dropped where they cannot be.
        fn DragLeave(&self) -> Result<()> {
            if IS_OURS.get() {
                IS_NEUTRAL.set(false);
                tell(self.window, WM_MOUSEMOVE, MK_LBUTTON, AWAY);
                return Ok(());
            }
            // SAFETY: no pointer is involved
            let is_held: bool =
                unsafe { [VK_LBUTTON, VK_RBUTTON].iter().any(|button| GetAsyncKeyState(i32::from(button.0)) < 0) };
            let answer: Answer = current();
            if let Answer::Refused(reason) = answer && !is_held && self.shown.borrow().is_some() {
                let _ = self.refusals.unbounded_send(reason);
            }
            self.forget();
            // SAFETY: the target of GPUI lives as long as this one
            unsafe { self.inner.DragLeave() }
        }

        fn Drop(
            &self,
            data: Ref<IDataObject>,
            keys: MODIFIERKEYS_FLAGS,
            place: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> Result<()> {
            let answer: Answer = current();
            // SAFETY: same as above
            unsafe {
                if IS_OURS.get() {
                    tell(self.window, WM_LBUTTONUP, keys, place_in(self.window, place));
                    *effect = DROPEFFECT_NONE;
                    return Ok(());
                }
                let allowed: DROPEFFECT = *effect;
                self.inner.Drop(data.ok()?, keys, *place, effect)?;
                *effect = match answer {
                    // told that they moved, the other application would delete the files that this one is moving
                    Answer::Move(_) => DROPEFFECT_NONE,
                    answer => effect_of(&answer, allowed),
                };
            }
            self.forget();
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::UnboundedReceiver;
    use gpui::Window;
    use std::path::PathBuf;

    pub struct Source;

    impl Source {
        pub fn of(_window: &Window) -> Option<Self> {
            None
        }

        pub fn drag(&self, _files: &[PathBuf], _can_move: bool) -> anyhow::Result<()> {
            Ok(())
        }

        pub fn release(&self) {}
    }

    pub fn install(_window: &Window) -> Option<UnboundedReceiver<String>> {
        None
    }
}

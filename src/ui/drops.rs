//! Files dragged from other applications. GPUI tells where they are but always answers that they would be copied, so this
//! stands between Windows and GPUI: the cursor tells what a drop does, or that it does nothing.
//!
//! On every move, the area under the mouse calls `answer`. Without any, nothing can be dropped there.

use super::widgets::refuse;
use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver};
use gpui::{App, Window};
use mx_git_viewer::filesystem;
use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};

const NOWHERE: &str = "Drop files on the list of files to add them, or in the viewer to open them";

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
    answer: Answer,
}

thread_local! {
    static DRAG: RefCell<Drag> = RefCell::new(Drag {
        is_copy_asked: false,
        is_move_asked: false,
        can_move: false,
        answer: Answer::Refused(NOWHERE.to_owned()),
    });
}

pub fn answer(answer: Answer) {
    DRAG.with_borrow_mut(|drag| drag.answer = answer);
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
        Err(error) => Answer::Refused(format!("{error:#}")),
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

#[cfg(windows)]
mod platform {
    use super::{Answer, DRAG, Drag, NOWHERE, UnboundedReceiver, mpsc};
    use futures::channel::mpsc::UnboundedSender;
    use gpui::Window;
    use raw_window_handle::RawWindowHandle;
    use std::cell::RefCell;
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL, HWND, LPARAM, POINTL, WPARAM};
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
        RegisterDragDrop, RevokeDragDrop,
    };
    use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::Shell::{
        DROPDESCRIPTION, DROPIMAGE_COPY, DROPIMAGE_INVALID, DROPIMAGE_LINK, DROPIMAGE_MOVE, DROPIMAGE_NONE, DROPIMAGETYPE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetPropW, SendMessageW, WM_MOUSEMOVE};
    use windows::core::{Interface as _, Ref, Result, implement, w};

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
        let RawWindowHandle::Win32(handle) = raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
        let hwnd: HWND = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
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
                    answer: Answer::Refused(NOWHERE.to_owned()),
                };
            });
        }

        fn reply(&self, allowed: DROPEFFECT) -> DROPEFFECT {
            let answer: Answer = DRAG.with_borrow(|drag| drag.answer.clone());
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
        // SAFETY: the block has the size of the description, and belongs to `data` once it is set
        unsafe {
            let format: FORMATETC = FORMATETC {
                cfFormat: RegisterClipboardFormatW(w!("DropDescription")) as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, size_of::<DROPDESCRIPTION>())?;
            let target: *mut core::ffi::c_void = GlobalLock(block);
            if !target.is_null() {
                target.cast::<DROPDESCRIPTION>().write_unaligned(description);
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
            // SAFETY: no pointer is involved
            let is_held: bool =
                unsafe { [VK_LBUTTON, VK_RBUTTON].iter().any(|button| GetAsyncKeyState(i32::from(button.0)) < 0) };
            let answer: Answer = DRAG.with_borrow(|drag| drag.answer.clone());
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
            let answer: Answer = DRAG.with_borrow(|drag| drag.answer.clone());
            // SAFETY: same as above
            unsafe {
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

    pub fn install(_window: &Window) -> Option<UnboundedReceiver<String>> {
        None
    }
}

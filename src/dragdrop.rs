//! Dragging a file out of Kaye's window into another program, the way Explorer does, so a
//! rig can be dropped straight into Roblox Studio. No interface code.
//!
//! Windows does the dragging itself. The shell builds the file's data from its path, and
//! with no drop source of Kaye's own it supplies the usual one, so Kaye has no COM objects
//! to write. The drag runs its own message loop until the mouse is let go.
//!
//! A Mac does the dragging too, but alongside Kaye, so there it's over for Kaye as soon as it
//! starts.

use std::path::Path;

/// How a drag out of the window ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dragged {
    /// Something took the file.
    Dropped,
    /// Let go over nothing that wanted it, or Esc.
    Cancelled,
}

/// Drags `path` from the window with this handle until the mouse is let go. The left
/// button has to be down when this starts, or Windows drops it on the spot.
#[cfg(windows)]
pub fn drag_file(window: isize, path: &Path) -> Result<Dragged, String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Ole::DROPEFFECT_COPY;
    use windows_sys::Win32::UI::Shell::{ILClone, ILCreateFromPathW, ILFindLastID, ILFree, ILRemoveLastID, SHCreateDataObject, SHDoDragDrop};
    use windows_sys::core::GUID;

    const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
    const DRAGDROP_S_DROP: i32 = 0x0004_0100;

    /// Every COM object starts with IUnknown's three functions.
    #[repr(C)]
    struct Unknown {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Safety: every item list is checked before use and freed once, and the data object is
    // released once, after the drag is over.
    unsafe {
        let full = ILCreateFromPathW(wide.as_ptr());
        if full.is_null() {
            return Err("Windows couldn't find the file to drag.".to_string());
        }
        // The shell wants the folder, then the file inside it.
        let file = ILClone(ILFindLastID(full));
        let folder = ILClone(full);
        ILRemoveLastID(folder);
        let mut data: *mut c_void = std::ptr::null_mut();
        let files = [file as *const _];
        let made = SHCreateDataObject(folder, 1, files.as_ptr(), std::ptr::null_mut(), &IID_IDATAOBJECT, &mut data);
        let result = if made >= 0 && !data.is_null() {
            let mut effect = 0;
            let ended = SHDoDragDrop(window as HWND, data, std::ptr::null_mut(), DROPEFFECT_COPY, &mut effect);
            let vtable = *(data as *const *const Unknown);
            ((*vtable).release)(data);
            Ok(if ended == DRAGDROP_S_DROP && effect != 0 { Dragged::Dropped } else { Dragged::Cancelled })
        } else {
            Err(format!("Windows couldn't start the drag ({made:#x})."))
        };
        ILFree(file);
        ILFree(folder);
        ILFree(full);
        result
    }
}

/// Hands `path` to macOS to drag from the view with this address, with the left button down. It
/// carries on after this returns, so whether the file was taken isn't known.
#[cfg(target_os = "macos")]
pub fn drag_file(view: isize, path: &Path) -> Result<Dragged, String> {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWorkspace};
    use objc2_foundation::{NSArray, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSURL};

    define_class!(
        // SAFETY: NSObject asks nothing of what's built on it, and this has no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "KayeDragSource"]
        struct Source;

        unsafe impl NSObjectProtocol for Source {}

        unsafe impl NSDraggingSource for Source {
            /// The file is Kaye's temporary one, so it can only be copied.
            #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
            fn allowed(&self, _session: &NSDraggingSession, _context: NSDraggingContext) -> NSDragOperation {
                NSDragOperation::Copy
            }
        }
    );

    thread_local! {
        /// Kept until the next drag, since macOS asks it things for as long as this one lasts.
        static SOURCE: RefCell<Option<Retained<Source>>> = const { RefCell::new(None) };
    }

    const PICTURE: f64 = 48.0;
    let main = MainThreadMarker::new().ok_or("Only Kaye's window can start a drag.")?;
    // SAFETY: the address is the window's own view, which is there while the window is.
    let view: &NSView = unsafe { (view as *const NSView).as_ref() }.ok_or("Kaye's window can't start a drag.")?;
    let window = view.window().ok_or("Kaye's window can't start a drag.")?;
    let url = NSURL::from_file_path(path).ok_or("macOS couldn't find the file to drag.")?;

    let mouse = window.mouseLocationOutsideOfEventStream();
    let at = view.convertPoint_fromView(mouse, None);
    let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), ProtocolObject::from_ref(&*url));
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&path.to_string_lossy()));
    let frame = NSRect::new(NSPoint::new(at.x - PICTURE / 2.0, at.y - PICTURE / 2.0), NSSize::new(PICTURE, PICTURE));
    // SAFETY: a picture is one of the things this takes.
    unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
    // By now the mouse message that led here may be gone, so this makes one just like it.
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        mouse,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .ok_or("macOS couldn't start the drag.")?;
    // SAFETY: NSObject's own init, on a new object with nothing in it.
    let source: Retained<Source> = unsafe { msg_send![Source::alloc(main), init] };
    view.beginDraggingSessionWithItems_event_source(&NSArray::from_retained_slice(&[item]), &event, ProtocolObject::from_ref(&*source));
    SOURCE.with(|kept| *kept.borrow_mut() = Some(source));
    Ok(Dragged::Dropped)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn drag_file(_window: isize, _path: &Path) -> Result<Dragged, String> {
    Err("Dragging out of Kaye only works on Windows and Mac so far.".to_string())
}

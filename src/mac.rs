//! What macOS asks of an app that Windows does another way. A double-clicked file arrives as a
//! message and not on the command line, and Quit (Cmd+Q, the Dock and logging out) ends the
//! whole app without going through the window's close button, where unsaved work is asked
//! about.
//!
//! winit, which makes Kaye's window, has its own object for these messages (the application's
//! delegate) and stops with an error if it's replaced, so the two that are missing are added
//! to it instead. That has to be done before macOS sends the file Kaye was started with, which
//! is what `listen` waits for.

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Mutex;

use block2::RcBlock;
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply, NSApplicationWillFinishLaunchingNotification};
use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSURL};

/// What macOS has asked for and the window hasn't dealt with yet.
struct Asked {
    files: Vec<PathBuf>,
    quit: bool,
    /// The window, once there is one, so it looks here even while nothing is moving.
    window: Option<egui::Context>,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked { files: Vec::new(), quit: false, window: None });

/// Changes what's been asked, then wakes the window to see it.
fn ask(change: impl FnOnce(&mut Asked)) {
    let window = ASKED.lock().ok().and_then(|mut asked| {
        change(&mut asked);
        asked.window.clone()
    });
    if let Some(window) = window {
        window.request_repaint();
    }
}

/// Starts listening for opened files and Quit. Call it before the window is made.
pub fn listen() {
    let ready = RcBlock::new(|_: NonNull<NSNotification>| add_messages());
    // SAFETY: the name is the right kind of string, and with no queue the block runs where the
    // notification is sent from, which for this one is the main thread.
    let observer = unsafe { NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationWillFinishLaunchingNotification), None, None, &ready) };
    // Kept for as long as Kaye runs.
    std::mem::forget(observer);
}

/// Sends what's asked from now on to this window.
pub fn wake(window: &egui::Context) {
    ask(|asked| asked.window = Some(window.clone()));
}

/// The files opened since the last time this was called.
pub fn take_files() -> Vec<PathBuf> {
    ASKED.lock().map(|mut asked| std::mem::take(&mut asked.files)).unwrap_or_default()
}

/// Whether Quit was picked since the last time this was called.
pub fn take_quit() -> bool {
    ASKED.lock().is_ok_and(|mut asked| std::mem::take(&mut asked.quit))
}

fn add_messages() {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    let Some(delegate) = app.delegate() else {
        return;
    };
    let object: &AnyObject = delegate.as_ref();
    let class = std::ptr::from_ref::<AnyClass>(object.class()).cast_mut();
    // SAFETY: each function takes what its message is sent with, as its type string says.
    // A class that already has one keeps its own.
    unsafe {
        let open: unsafe extern "C-unwind" fn(NonNull<AnyObject>, Sel, NonNull<NSApplication>, NonNull<NSArray<NSURL>>) = open_urls;
        class_addMethod(class, sel!(application:openURLs:), std::mem::transmute::<_, Imp>(open), c"v@:@@".as_ptr());
        let quit: unsafe extern "C-unwind" fn(NonNull<AnyObject>, Sel, NonNull<NSApplication>) -> NSApplicationTerminateReply = should_terminate;
        class_addMethod(class, sel!(applicationShouldTerminate:), std::mem::transmute::<_, Imp>(quit), c"Q@:@".as_ptr());
    }
    // An application notes which messages its delegate takes when it's given one.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
}

unsafe extern "C-unwind" fn open_urls(_: NonNull<AnyObject>, _: Sel, _: NonNull<NSApplication>, urls: NonNull<NSArray<NSURL>>) {
    // SAFETY: AppKit keeps the list alive for the length of the call.
    let urls = unsafe { urls.as_ref() };
    for link in urls.iter().filter_map(|url| url.absoluteString()) {
        crate::login::receive(&link.to_string());
    }
    let files: Vec<PathBuf> = urls.iter().filter(|url| url.absoluteString().is_some_and(|link| !crate::login::is_link(&link.to_string()))).filter_map(|url| url.to_file_path()).collect();
    ask(|asked| asked.files.extend(files));
}

/// The window closes itself, once it has asked about unsaved work, and that ends the app.
unsafe extern "C-unwind" fn should_terminate(_: NonNull<AnyObject>, _: Sel, _: NonNull<NSApplication>) -> NSApplicationTerminateReply {
    ask(|asked| asked.quit = true);
    NSApplicationTerminateReply::TerminateCancel
}

/// Kaye's program, for an AI app to start. macOS runs an app that hasn't been moved out of its
/// download from a made-up folder that's gone the next time, so there it's where the app goes.
pub fn lasting_program(exe: PathBuf) -> PathBuf {
    if exe.components().any(|part| part.as_os_str() == "AppTranslocation") {
        return PathBuf::from("/Applications/Kaye.app/Contents/MacOS/kaye");
    }
    exe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_is_handed_over_once() {
        ask(|asked| asked.files.push("/tmp/Walk.kaye".into()));
        ask(|asked| asked.quit = true);
        assert_eq!(take_files(), [PathBuf::from("/tmp/Walk.kaye")]);
        assert!(take_files().is_empty());
        assert!(take_quit());
        assert!(!take_quit());
    }

    #[test]
    fn an_app_run_from_its_download_points_at_applications() {
        let moved = PathBuf::from("/private/var/folders/ab/T/AppTranslocation/1234/d/Kaye.app/Contents/MacOS/kaye");
        assert_eq!(lasting_program(moved), PathBuf::from("/Applications/Kaye.app/Contents/MacOS/kaye"));
        let kept = PathBuf::from("/Users/someone/Apps/Kaye.app/Contents/MacOS/kaye");
        assert_eq!(lasting_program(kept.clone()), kept);
    }
}

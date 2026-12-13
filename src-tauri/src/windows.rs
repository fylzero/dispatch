//! Dispatch can have several windows (⌘N), each a page with its own tabs.
//! The first is "main", from tauri.conf.json; the rest are "window-1",
//! "window-2" and so on, built from the same config.
//!
//! Shown and hidden, they move together: the toggle hotkey, the menu bar icon
//! and "Keep running in the background" treat them as one app. Menu shortcuts
//! go to the window in front, or the one that was in front last.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, WebviewWindow, WebviewWindowBuilder};

pub const MAIN: &str = "main";
const PREFIX: &str = "window-";
/// How far a new window sits down and to the right of the one it came from.
const CASCADE: f64 = 28.0;

#[derive(Default)]
pub struct WindowsState {
    /// The window that had focus last, for when none has it now (hidden, or
    /// another app in front).
    last_focused: Mutex<Option<String>>,
    next: AtomicUsize,
}

pub fn remember_focus(app: &AppHandle, label: &str) {
    if let Ok(mut last) = app.state::<WindowsState>().last_focused.lock() {
        *last = Some(label.to_string());
    }
    /*
     * Clear MOVE_TO_ACTIVE_SPACE once the window is actually focused on the
     * target Space rather than synchronously inside show(), which runs before
     * WindowServer finishes activating the app and moving the window.
     */
    for window in all(app) {
        follow_active_space(&window, false);
    }
}

fn all(app: &AppHandle) -> Vec<WebviewWindow> {
    app.webview_windows().into_values().collect()
}

/// The window in front, else the one that was in front last, else any.
pub fn current(app: &AppHandle) -> Option<WebviewWindow> {
    let windows = app.webview_windows();
    if let Some(window) = windows.values().find(|w| w.is_focused().unwrap_or(false)) {
        return Some(window.clone());
    }
    let last = app
        .state::<WindowsState>()
        .last_focused
        .lock()
        .ok()
        .and_then(|last| last.clone());
    last.and_then(|label| windows.get(&label).cloned())
        .or_else(|| windows.get(MAIN).cloned())
        .or_else(|| windows.into_values().next())
}

/// Sends a menu or tray event to the current window's page only.
pub fn emit_to_current(app: &AppHandle, event: &str) {
    if let Some(window) = current(app) {
        let _ = app.emit_to(window.label(), event, ());
    }
}

/// Whether `window` is the only one left.
pub fn is_last(window: &WebviewWindow) -> bool {
    window
        .app_handle()
        .webview_windows()
        .keys()
        .all(|label| label == window.label())
}

/// Bring every window forward on the desktop the user is on, the current one
/// in front.
pub fn show(app: &AppHandle) {
    let windows = all(app);
    if windows.is_empty() {
        let _ = open(app);
        return;
    }
    /*
     * Brought up from the hotkey, the menu bar or the Dock, the windows come to
     * the Space the user is on. Set this before changing activation policy or
     * showing/focusing, and clear it in remember_focus once WindowServer has
     * finished activating the app on that Space.
     */
    let already_focused = windows.iter().any(|w| w.is_focused().unwrap_or(false));
    if !already_focused {
        for window in &windows {
            follow_active_space(window, true);
        }
    }
    /*
     * Hidden, Dispatch lives in the menu bar only. An unbundled dev binary
     * keeps its Dock icon throughout: switching it back and forth loses the
     * app's name and icon.
     */
    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    #[cfg(target_os = "macos")]
    let _ = app.show();
    let front = current(app);
    for window in &windows {
        let _ = window.show();
    }
    if let Some(window) = front {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Back to the menu bar. The windows, their tabs and their shells keep running.
pub fn hide(app: &AppHandle) {
    for window in all(app) {
        let _ = window.hide();
    }
    #[cfg(target_os = "macos")]
    {
        /*
         * Hand focus to an app that is already visible on the current Space
         * instead of calling app.hide() ([NSApp hide:nil]). NSApp.hide hands
         * focus back to the previously active app globally, which makes macOS
         * switch Spaces if the user Command-Tabbed to Dispatch from another
         * Space or a fullscreen app.
         */
        handoff_focus_on_current_space(app);
        #[cfg(not(debug_assertions))]
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

/// The toggle hotkey: hide Dispatch if it is in front, otherwise bring it up.
pub fn toggle(app: &AppHandle) {
    if all(app).iter().any(|w| w.is_focused().unwrap_or(false)) {
        hide(app);
    } else {
        show(app);
    }
}

/// What every window needs once it exists, "main" included.
pub fn prepare(window: &WebviewWindow) {
    crate::corners::round(window);
}

/// A new window with one fresh tab, the size of the current window and a
/// little down and to the right of it.
pub fn open(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let from = current(app);
    let mut config = app
        .config()
        .app
        .windows
        .first()
        .cloned()
        .unwrap_or_default();
    let n = app
        .state::<WindowsState>()
        .next
        .fetch_add(1, Ordering::Relaxed)
        + 1;
    config.label = format!("{PREFIX}{n}");
    config.center = false;
    if let Some(from) = from.filter(|w| w.is_visible().unwrap_or(false)) {
        let scale = from.scale_factor().unwrap_or(1.0);
        if let (Ok(position), Ok(size)) = (from.outer_position(), from.inner_size()) {
            let position = position.to_logical::<f64>(scale);
            let size = size.to_logical::<f64>(scale);
            config.x = Some(position.x + CASCADE);
            config.y = Some(position.y + CASCADE);
            config.width = size.width;
            config.height = size.height;
        }
    }
    /* Hidden in the menu bar, the other windows come back with the new one. */
    show(app);
    let window = WebviewWindowBuilder::from_config(app, &config)?.build()?;
    prepare(&window);
    let _ = window.set_focus();
    Ok(window)
}

/// Closing a window's last tab. Another window left, or Dispatch quitting
/// when its last window closes: this one goes, with its shells. Otherwise it
/// is the last one and Dispatch keeps running in the background, so it only
/// hides, and the page opens a fresh tab for next time (returns true).
#[tauri::command]
pub async fn close_window(window: WebviewWindow) -> bool {
    let app = window.app_handle().clone();
    if is_last(&window) && crate::keep_running(&app) {
        hide(&app);
        return true;
    }
    let _ = window.destroy();
    false
}

/// Whether showing `window` moves it to the Space the user is on rather than
/// switching to the Space it was left on.
///
/// Only `show` turns this on, and `remember_focus` turns it back off once the
/// window actually gains focus on that Space. Left on, it also applies when
/// Command-Tab (or a click in the Dock's app switcher) activates Dispatch, and
/// macOS then pulls the window over without ordering it in front, so it lands
/// behind other apps' windows.
#[cfg(target_os = "macos")]
fn follow_active_space(window: &WebviewWindow, on: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    /// NSWindowCollectionBehaviorMoveToActiveSpace
    const MOVE_TO_ACTIVE_SPACE: usize = 1 << 1;
    let target = window.clone();
    /* Queued on the main thread in order with show and set_focus. */
    let _ = window.run_on_main_thread(move || {
        let Ok(ns_window) = target.ns_window() else {
            return;
        };
        let ns_window = ns_window as *mut AnyObject;
        if ns_window.is_null() {
            return;
        }
        // SAFETY: ns_window is the live NSWindow behind this Tauri window, and
        // AppKit is only touched here on the main thread.
        unsafe {
            let behavior: usize = msg_send![ns_window, collectionBehavior];
            let behavior = if on {
                behavior | MOVE_TO_ACTIVE_SPACE
            } else {
                behavior & !MOVE_TO_ACTIVE_SPACE
            };
            let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn follow_active_space(_window: &WebviewWindow, _on: bool) {}

/// Hands focus to the topmost regular application that already has a visible
/// window on the current Space.
///
/// Calling `[NSApp hide:nil]` instead returns focus to the previously active
/// application globally, which causes macOS to switch Spaces when the user
/// Command-Tabbed to Dispatch from another desktop Space or a fullscreen app.
#[cfg(target_os = "macos")]
fn handoff_focus_on_current_space(app: &AppHandle) {
    let _ = app.run_on_main_thread(|| {
        // SAFETY: AppKit and CoreGraphics window-list queries run on the main
        // thread, and all CoreFoundation objects created here are released.
        unsafe {
            macos::activate_app_on_current_space();
        }
    });
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_void, CStr};

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};

    /// kCGWindowListOptionOnScreenOnly
    const WINDOW_LIST_ON_SCREEN_ONLY: u32 = 1 << 0;
    /// kCGWindowListExcludeDesktopElements
    const WINDOW_LIST_EXCLUDE_DESKTOP: u32 = 1 << 4;
    /// kCGNullWindowID
    const NULL_WINDOW_ID: u32 = 0;
    /// NSApplicationActivationPolicyRegular
    const POLICY_REGULAR: isize = 0;
    /// NSApplicationActivateIgnoringOtherApps
    const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static kCGWindowOwnerPID: *const AnyObject;
        static kCGWindowLayer: *const AnyObject;
        static kCGWindowAlpha: *const AnyObject;
        static kCGWindowBounds: *const AnyObject;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *mut AnyObject;
    }

    struct CfArray(*mut AnyObject);

    impl Drop for CfArray {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was returned by CGWindowListCopyWindowInfo
                // (Create/Copy rule) and has not been released yet.
                unsafe { CFRelease(self.0.cast()) };
            }
        }
    }

    unsafe fn ns_string(s: &CStr) -> *mut AnyObject {
        msg_send![
            AnyClass::get(c"NSString").unwrap(),
            stringWithUTF8String: s.as_ptr()
        ]
    }

    /// True if a `CGWindowListCopyWindowInfo` dictionary describes a normal,
    /// visible application window (layer 0, non-zero alpha, non-trivial size).
    unsafe fn is_normal_visible_window(entry: &AnyObject) -> bool {
        let layer_obj: *mut AnyObject = msg_send![entry, objectForKey: kCGWindowLayer];
        if layer_obj.is_null() {
            return false;
        }
        let layer: i32 = msg_send![&*layer_obj, intValue];
        if layer != 0 {
            return false;
        }

        let alpha_obj: *mut AnyObject = msg_send![entry, objectForKey: kCGWindowAlpha];
        if !alpha_obj.is_null() {
            let alpha: f64 = msg_send![&*alpha_obj, doubleValue];
            if alpha <= 0.0 {
                return false;
            }
        }

        let bounds: *mut AnyObject = msg_send![entry, objectForKey: kCGWindowBounds];
        if !bounds.is_null() {
            let w_obj: *mut AnyObject = msg_send![&*bounds, objectForKey: ns_string(c"Width")];
            let h_obj: *mut AnyObject = msg_send![&*bounds, objectForKey: ns_string(c"Height")];
            if !w_obj.is_null() && !h_obj.is_null() {
                let width: f64 = msg_send![&*w_obj, doubleValue];
                let height: f64 = msg_send![&*h_obj, doubleValue];
                if width <= 1.0 || height <= 1.0 {
                    return false;
                }
            }
        }

        true
    }

    unsafe fn window_pid(entry: &AnyObject) -> Option<i32> {
        let pid_obj: *mut AnyObject = msg_send![entry, objectForKey: kCGWindowOwnerPID];
        if pid_obj.is_null() {
            return None;
        }
        let pid: i32 = msg_send![&*pid_obj, intValue];
        (pid > 0).then_some(pid)
    }

    /// Returns the topmost regular `NSRunningApplication` (other than Dispatch)
    /// that currently has a visible normal window on-screen (i.e. on an active
    /// Space).
    unsafe fn topmost_on_screen_regular_app(self_pid: i32) -> *mut AnyObject {
        let raw = CGWindowListCopyWindowInfo(
            WINDOW_LIST_ON_SCREEN_ONLY | WINDOW_LIST_EXCLUDE_DESKTOP,
            NULL_WINDOW_ID,
        );
        if raw.is_null() {
            return std::ptr::null_mut();
        }
        let list = CfArray(raw);
        let Some(running_app_cls) = AnyClass::get(c"NSRunningApplication") else {
            return std::ptr::null_mut();
        };

        let count: usize = msg_send![&*list.0, count];
        for i in 0..count {
            let entry: *mut AnyObject = msg_send![&*list.0, objectAtIndex: i];
            if entry.is_null() || !is_normal_visible_window(&*entry) {
                continue;
            }
            let Some(pid) = window_pid(&*entry) else {
                continue;
            };
            if pid == self_pid {
                continue;
            }
            let app: *mut AnyObject =
                msg_send![running_app_cls, runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                continue;
            }
            let terminated: Bool = msg_send![&*app, isTerminated];
            let hidden: Bool = msg_send![&*app, isHidden];
            let policy: isize = msg_send![&*app, activationPolicy];
            if !terminated.as_bool() && !hidden.as_bool() && policy == POLICY_REGULAR {
                return app;
            }
        }
        std::ptr::null_mut()
    }

    pub unsafe fn activate_app_on_current_space() {
        let Some(ns_app_cls) = AnyClass::get(c"NSApplication") else {
            return;
        };
        let ns_app: *mut AnyObject = msg_send![ns_app_cls, sharedApplication];
        if ns_app.is_null() {
            return;
        }
        // Only hand off focus if Dispatch is currently the active application.
        let active: Bool = msg_send![&*ns_app, isActive];
        if !active.as_bool() {
            return;
        }

        let target = topmost_on_screen_regular_app(std::process::id() as i32);
        if target.is_null() {
            return;
        }

        // macOS 14+ cooperative activation: yield activation before activating
        // the target app.
        let yield_sel = Sel::register(c"yieldActivationToApplication:");
        let responds: Bool = msg_send![&*ns_app, respondsToSelector: yield_sel];
        if responds.as_bool() {
            let _: () = msg_send![&*ns_app, yieldActivationToApplication: target];
        }
        let _: Bool = msg_send![&*target, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn on_screen_query_runs_without_crashing() {
            // SAFETY: Read-only CoreGraphics + AppKit query; returns either a
            // valid NSRunningApplication pointer or null (e.g. headless CI).
            unsafe {
                let _ = topmost_on_screen_regular_app(std::process::id() as i32);
            }
        }
    }
}

//! AppKit pieces Tauri does not expose (the macOS side of win32.rs).
//! - overlay window level / Spaces behaviour (Electron: setAlwaysOnTop
//!   'screen-saver' + setVisibleOnAllWorkspaces visibleOnFullScreen)
//! - show without activating (Electron: showInactive)
//! - App Nap opt-out, so the socket and ping timers keep running
//! - idle time (Electron powerMonitor.getSystemIdleTime)
//! - native window buttons for the custom title bars

use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::msg_send;
use tauri::{AppHandle, LogicalPosition, WebviewWindow, WebviewWindowBuilder};

/// kCGScreenSaverWindowLevel: above the menu bar, the Dock and fullscreen apps.
const OVERLAY_LEVEL: isize = 1000;
/// NSWindowCollectionBehavior: CanJoinAllSpaces | Stationary | IgnoresCycle |
/// FullScreenAuxiliary. Shown on every Space, over fullscreen apps, never in
/// Mission Control or the window cycle.
const OVERLAY_BEHAVIOR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);

/// Resolve and retain the window only on the main thread. The window can
/// close between scheduling this callback and actually running it.
fn with_ns_window(win: &WebviewWindow, f: impl FnOnce(&AnyObject) + Send + 'static) {
    let window = win.clone();
    let _ = win.run_on_main_thread(move || {
        let Ok(ptr) = window.ns_window() else { return };
        // SAFETY: Tauri returns a borrowed NSWindow on the AppKit thread.
        // Keep it alive even if an AppKit call re-enters the event loop.
        if let Some(ns) = unsafe { objc2::rc::Retained::retain(ptr.cast::<AnyObject>()) } {
            f(&ns);
        }
    });
}

/// Only create a key when Keychain explicitly reports errSecItemNotFound.
/// A denied or locked Keychain must never cause us to overwrite a key.
pub fn settings_key() -> std::io::Result<[u8; 32]> {
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::io::Error;
    const SERVICE: &str = "com.screenping.tauri";
    const ACCOUNT: &str = "settings-v1";
    match get_generic_password(SERVICE, ACCOUNT) {
        Ok(bytes) => bytes.try_into().map_err(|_| Error::other("Invalid settings key")),
        Err(e) if e.code() == -25300 => {
            let mut key = [0; 32];
            getrandom::fill(&mut key).map_err(|e| Error::other(e.to_string()))?;
            set_generic_password(SERVICE, ACCOUNT, &key).map_err(Error::other)?;
            Ok(key)
        }
        Err(e) => Err(Error::other(e)),
    }
}

/// Overlay and audio windows: top level, every Space, click-through, never
/// hidden with the app (Cmd+H) and never part of the window cycle.
pub fn make_overlay_window(win: &WebviewWindow) {
    with_ns_window(win, |ns| unsafe {
        let _: () = msg_send![ns, setLevel: OVERLAY_LEVEL];
        let _: () = msg_send![ns, setCollectionBehavior: OVERLAY_BEHAVIOR];
        let _: () = msg_send![ns, setCanHide: Bool::NO];
        let _: () = msg_send![ns, setHidesOnDeactivate: Bool::NO];
        let _: () = msg_send![ns, setHasShadow: Bool::NO];
        let _: () = msg_send![ns, setIgnoresMouseEvents: Bool::YES];
    });
}

/// Bring to the front of its level without activating the app or taking key
/// focus: the game or app the user is in keeps the keyboard.
pub fn show_no_activate(win: &WebviewWindow) {
    with_ns_window(win, |ns| unsafe {
        let _: () = msg_send![ns, setLevel: OVERLAY_LEVEL];
        let _: () = msg_send![ns, orderFrontRegardless];
    });
}

/// Seconds since the last keyboard or mouse input, any app.
pub fn idle_seconds() -> u64 {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    if secs.is_finite() && secs > 0.0 {
        secs as u64
    } else {
        0
    }
}

/// A menu bar app with no visible window gets napped by macOS: timers slow
/// to a crawl and pings would show late. Opt out for the whole session
/// (idle system sleep stays allowed).
pub fn prevent_app_nap() {
    // NSActivityUserInitiatedAllowingIdleSystemSleep
    const OPTIONS: u64 = 0x00FF_FFFF & !(1u64 << 20);
    unsafe {
        let Some(info_class) = AnyClass::get(c"NSProcessInfo") else { return };
        let Some(string_class) = AnyClass::get(c"NSString") else { return };
        let info: *mut AnyObject = msg_send![info_class, processInfo];
        if info.is_null() {
            return;
        }
        let reason: *mut AnyObject =
            msg_send![string_class, stringWithUTF8String: c"Screen Ping shows pings as they arrive".as_ptr()];
        let token: *mut AnyObject = msg_send![info, beginActivityWithOptions: OPTIONS, reason: reason];
        // Held for the life of the process.
        if let Some(token) = objc2::rc::Retained::retain(token) {
            std::mem::forget(token);
        }
    }
}

/// Native macOS window chrome for the pages' custom title bar: rounded
/// corners, system shadow, and the traffic lights inside the title bar's
/// empty left side (bridge.js hides the Windows-style buttons on macOS).
pub fn native_chrome<'a>(
    b: WebviewWindowBuilder<'a, tauri::Wry, AppHandle>,
    titlebar_height: f64,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    // Traffic lights are 14 pt tall and sit 7 pt above the bottom of their
    // container, whose height tao sets to 14 + y: centre them in the page's
    // title bar.
    let y = (7.0 + (titlebar_height - 14.0) / 2.0).round();
    b.decorations(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(LogicalPosition::new(14.0, y))
}

/// Rounded, shadowed popup (tray menu): a transparent window whose page
/// draws the rounded panel; macOS builds the shadow from its shape.
pub fn popup_shadow(win: &WebviewWindow) {
    with_ns_window(win, |ns| unsafe {
        let _: () = msg_send![ns, setHasShadow: Bool::YES];
        let _: () = msg_send![ns, invalidateShadow];
    });
}

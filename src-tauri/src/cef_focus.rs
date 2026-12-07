//! Hand keyboard focus from the GTK host to its native CEF child on X11.

use cef::{ImplBrowser, ImplBrowserHost};
use tauri::Webview;
use x11_dl::xlib;

use crate::storage::diagnostics_log::DiagnosticsLog;

pub fn focus_browser(webview: &Webview) {
    // with_webview queues this work on CEF's UI thread. Never query a Tauri
    // window synchronously from inside that callback.
    if let Err(err) = webview.with_webview(|native| {
        let Some(native) = native.downcast_ref::<tauri_runtime_cef::Webview>() else {
            return;
        };
        let Some(host) = native.browser().host() else {
            return;
        };
        let browser = host.window_handle() as xlib::Window;
        if browser == 0 || native.snapshot().visible != Some(true) {
            return;
        }
        let Ok(xlib) = xlib::Xlib::open() else {
            return;
        };
        // This connection belongs to this UI-thread invocation alone.
        unsafe {
            let display = (xlib.XOpenDisplay)(std::ptr::null());
            if display.is_null() {
                DiagnosticsLog::info("cef-focus cannot open X display");
                return;
            }
            let mut focused = 0;
            let mut revert = 0;
            (xlib.XGetInputFocus)(display, &mut focused, &mut revert);

            // Only transfer focus when the GTK host (or another ancestor of
            // this browser) currently owns it. A background load must not
            // steal focus from another application or a native dialog.
            let mut ancestor = browser;
            let mut owns_focus = false;
            while ancestor != 0 {
                if ancestor == focused {
                    owns_focus = true;
                    break;
                }
                let mut root = 0;
                let mut parent = 0;
                let mut children = std::ptr::null_mut();
                let mut count = 0;
                let ok = (xlib.XQueryTree)(
                    display, ancestor, &mut root, &mut parent, &mut children, &mut count,
                );
                if !children.is_null() {
                    (xlib.XFree)(children.cast());
                }
                if ok == 0 || parent == root || parent == ancestor {
                    break;
                }
                ancestor = parent;
            }
            if owns_focus {
                // Pair Chromium's focus request with an explicit native handoff
                // from GTK's containing window to the browser child.
                host.set_focus(1);
                (xlib.XSetInputFocus)(display, browser, xlib::RevertToParent, xlib::CurrentTime);
                (xlib.XSync)(display, 0);
                let mut after = 0;
                (xlib.XGetInputFocus)(display, &mut after, &mut revert);
                DiagnosticsLog::info(&format!(
                    "cef-focus native handoff before={focused:#x} browser={browser:#x} after={after:#x}"
                ));
            } else {
                DiagnosticsLog::info(&format!(
                    "cef-focus skipped before={focused:#x} browser={browser:#x}: host does not own input focus"
                ));
            }
            (xlib.XCloseDisplay)(display);
        }
    }) {
        DiagnosticsLog::info(&format!("cef-focus dispatch failed: {err}"));
    }
}

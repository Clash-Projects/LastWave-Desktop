use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

/// Window title for the YouTube sign-in WebView window.
pub const YT_SIGN_IN_TITLE: &str = "LastWave YouTube Sign In";

/// Window title for the persistent BotGuard WebView window.
pub const BOTGUARD_TITLE: &str = "LastWave BotGuard";

#[cfg(target_os = "windows")]
pub(super) const BOTGUARD_WINDOW_CLASS: &str = "LastWave.BotGuardWebView";

#[cfg(target_os = "windows")]
pub(super) const YT_SIGN_IN_WINDOW_CLASS: &str = "LastWave.YouTubeSignInWebView";

static DISMISSED: AtomicBool = AtomicBool::new(false);
static PLATFORM_BACKEND: OnceLock<RwLock<Option<Arc<dyn WebviewGuardBackend>>>> = OnceLock::new();

fn backend_slot() -> &'static RwLock<Option<Arc<dyn WebviewGuardBackend>>> {
    PLATFORM_BACKEND.get_or_init(|| RwLock::new(None))
}

/// Platform hook abstraction for Linux GTK (`yt_webview_guard.cc`) or custom Tauri window
/// backends where WebView visibility/close interception is wired through the UI shell.
pub trait WebviewGuardBackend: Send + Sync {
    fn is_sign_in_visible(&self) -> bool;
    fn hide_sign_in(&self) -> bool;
    fn show_sign_in(&self) -> bool;
    fn hide_botguard(&self) -> bool;
    fn show_botguard(&self) -> bool;
}

/// Registers an optional platform backend (used on Linux GTK to wire delete-event hiding).
pub fn register_backend(backend: Arc<dyn WebviewGuardBackend>) {
    if let Ok(mut slot) = backend_slot().write() {
        *slot = Some(backend);
    }
}

/// Guard for WebView sign-in and BotGuard windows across Windows and Linux.
pub struct YtWebviewGuard;

impl YtWebviewGuard {
    /// Returns `true` if native window guarding is supported on this platform.
    pub fn is_supported() -> bool {
        cfg!(any(target_os = "linux", target_os = "windows"))
    }

    /// Returns `true` if the sign-in window was dismissed by the user or hidden.
    pub fn is_dismissed() -> bool {
        DISMISSED.load(Ordering::Acquire)
    }

    /// Marks the sign-in window as dismissed (e.g. from a GTK `delete-event` callback).
    pub fn mark_dismissed() {
        DISMISSED.store(true, Ordering::Release);
    }

    /// Whether the sign-in window is currently visible and not dismissed.
    pub fn is_visible() -> bool {
        if !Self::is_supported() {
            return true;
        }
        if Self::is_dismissed() {
            return false;
        }
        if let Some(backend) = current_backend() {
            let vis = backend.is_sign_in_visible();
            if !vis {
                DISMISSED.store(true, Ordering::Release);
            }
            return vis;
        }
        platform::is_sign_in_visible().unwrap_or(true)
    }

    /// Hides the sign-in window. Returns `false` when unsupported or not found.
    pub fn hide() -> bool {
        if !Self::is_supported() {
            return false;
        }
        DISMISSED.store(true, Ordering::Release);
        if let Some(backend) = current_backend() {
            return backend.hide_sign_in();
        }
        platform::hide_sign_in()
    }

    /// Shows (and presents) the sign-in window. Returns `false` when missing.
    pub fn show() -> bool {
        if !Self::is_supported() {
            return false;
        }
        DISMISSED.store(false, Ordering::Release);
        if let Some(backend) = current_backend() {
            return backend.show_sign_in();
        }
        platform::show_sign_in()
    }

    /// Hides all BotGuard windows belonging to this process.
    ///
    /// On Windows, hides the top-level HWND, removes `WS_EX_APPWINDOW`, applies
    /// `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, and moves it off-screen at `(-32000, -32000)`.
    pub fn hide_botguard() -> bool {
        if !Self::is_supported() {
            return false;
        }
        if let Some(backend) = current_backend() {
            return backend.hide_botguard();
        }
        platform::hide_botguard()
    }

    /// Shows the BotGuard window for diagnostics only.
    pub fn show_botguard() -> bool {
        if !Self::is_supported() {
            return false;
        }
        if let Some(backend) = current_backend() {
            return backend.show_botguard();
        }
        platform::show_botguard()
    }

    /// Install before building the WebView so the GUI thread can process its window events.
    #[cfg(target_os = "windows")]
    pub(super) async fn install_botguard_hook(app: &tauri::AppHandle) -> Option<BotGuardHookGuard> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let guard = platform::install_botguard_hook().map(|hook| BotGuardHookGuard {
                app: handle,
                hook: hook.0 as usize,
            });
            // Sending the guard also covers cancellation after native registration.
            let _ = sender.send(guard);
        })
        .ok()?;
        receiver.await.ok().flatten()
    }
}

fn current_backend() -> Option<Arc<dyn WebviewGuardBackend>> {
    backend_slot().read().ok().and_then(|g| g.clone())
}

/// RAII handle for an installed native BotGuard window event hook.
#[cfg(target_os = "windows")]
pub(super) struct BotGuardHookGuard {
    app: tauri::AppHandle,
    hook: usize,
}

#[cfg(target_os = "windows")]
impl Drop for BotGuardHookGuard {
    fn drop(&mut self) {
        let hook = self.hook;
        // UnhookWinEvent only succeeds on the thread that installed the hook.
        let _ = self.app.run_on_main_thread(move || unsafe {
            use windows::Win32::UI::Accessibility::{UnhookWinEvent, HWINEVENTHOOK};
            let _ = UnhookWinEvent(HWINEVENTHOOK(hook as *mut _));
        });
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{BOTGUARD_WINDOW_CLASS, YT_SIGN_IN_WINDOW_CLASS};
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
        SetForegroundWindow, SetWindowPos, ShowWindow, CHILDID_SELF, EVENT_OBJECT_CREATE,
        EVENT_OBJECT_SHOW, GWL_EXSTYLE, OBJID_WINDOW, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW,
        WINEVENT_OUTOFCONTEXT, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    #[cfg(target_pointer_width = "64")]
    unsafe fn get_ex_style(hwnd: HWND) -> isize {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWL_EXSTYLE)
    }

    #[cfg(not(target_pointer_width = "64"))]
    unsafe fn get_ex_style(hwnd: HWND) -> isize {
        windows::Win32::UI::WindowsAndMessaging::GetWindowLongW(hwnd, GWL_EXSTYLE) as isize
    }

    #[cfg(target_pointer_width = "64")]
    unsafe fn set_ex_style(hwnd: HWND, style: isize) -> isize {
        windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style)
    }

    #[cfg(not(target_pointer_width = "64"))]
    unsafe fn set_ex_style(hwnd: HWND, style: isize) -> isize {
        windows::Win32::UI::WindowsAndMessaging::SetWindowLongW(hwnd, GWL_EXSTYLE, style as i32)
            as isize
    }

    fn has_window_class(hwnd: HWND, class_name: &str) -> bool {
        unsafe {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != GetCurrentProcessId() {
                return false;
            }
            // Unlike GetWindowTextW for an in-process HWND, GetClassNameW
            // does not send a synchronous message to the window's thread.
            let mut buf = [0u16; 256];
            let len = GetClassNameW(hwnd, &mut buf);
            len > 0
                && buf[..len as usize]
                    .iter()
                    .copied()
                    .eq(class_name.encode_utf16())
        }
    }

    fn is_botguard_window(hwnd: HWND) -> bool {
        has_window_class(hwnd, BOTGUARD_WINDOW_CLASS)
    }

    fn is_sign_in_window(hwnd: HWND) -> bool {
        has_window_class(hwnd, YT_SIGN_IN_WINDOW_CLASS)
    }

    fn hide_botguard_hwnd(hwnd: HWND) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let ex = get_ex_style(hwnd);
            let next_ex = (ex & !(WS_EX_APPWINDOW.0 as isize))
                | (WS_EX_TOOLWINDOW.0 as isize)
                | (WS_EX_NOACTIVATE.0 as isize);
            set_ex_style(hwnd, next_ex);
            let _ = SetWindowPos(
                hwnd,
                None,
                -32000,
                -32000,
                0,
                0,
                SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE
                    | SWP_FRAMECHANGED
                    | SWP_HIDEWINDOW,
            );
        }
    }

    fn show_botguard_hwnd(hwnd: HWND) {
        unsafe {
            let ex = get_ex_style(hwnd);
            let next_ex = (ex & !(WS_EX_TOOLWINDOW.0 as isize)) & !(WS_EX_NOACTIVATE.0 as isize)
                | (WS_EX_APPWINDOW.0 as isize);
            set_ex_style(hwnd, next_ex);
            let _ = SetWindowPos(
                hwnd,
                None,
                80,
                80,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }

    fn find_windows(predicate: fn(HWND) -> bool) -> Vec<HWND> {
        struct CollectState {
            predicate: fn(HWND) -> bool,
            found: Vec<HWND>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = &mut *(lparam.0 as *mut CollectState);
            if (state.predicate)(hwnd) {
                state.found.push(hwnd);
            }
            BOOL(1)
        }

        let mut state = CollectState {
            predicate,
            found: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(enum_proc), LPARAM(&mut state as *mut _ as isize));
        }
        state.found
    }

    pub fn is_sign_in_visible() -> Option<bool> {
        let windows = find_windows(is_sign_in_window);
        let first = windows.first()?;
        unsafe { Some(IsWindowVisible(*first).as_bool()) }
    }

    pub fn hide_sign_in() -> bool {
        let windows = find_windows(is_sign_in_window);
        if windows.is_empty() {
            return false;
        }
        unsafe {
            for hwnd in windows {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        true
    }

    pub fn show_sign_in() -> bool {
        let windows = find_windows(is_sign_in_window);
        if windows.is_empty() {
            return false;
        }
        unsafe {
            for hwnd in windows {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(hwnd);
            }
        }
        true
    }

    pub fn hide_botguard() -> bool {
        let windows = find_windows(is_botguard_window);
        if windows.is_empty() {
            return false;
        }
        for hwnd in windows {
            hide_botguard_hwnd(hwnd);
        }
        true
    }

    pub fn show_botguard() -> bool {
        let windows = find_windows(is_botguard_window);
        if windows.is_empty() {
            return false;
        }
        for hwnd in windows {
            show_botguard_hwnd(hwnd);
        }
        true
    }

    unsafe extern "system" fn botguard_win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _thread: u32,
        _time: u32,
    ) {
        if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
            return;
        }
        if event != EVENT_OBJECT_CREATE && event != EVENT_OBJECT_SHOW {
            return;
        }
        if is_botguard_window(hwnd) {
            hide_botguard_hwnd(hwnd);
        }
    }

    pub fn install_botguard_hook() -> Option<HWINEVENTHOOK> {
        unsafe {
            let hook = SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_SHOW,
                None,
                Some(botguard_win_event_proc),
                GetCurrentProcessId(),
                GetCurrentThreadId(),
                WINEVENT_OUTOFCONTEXT,
            );
            (!hook.is_invalid()).then_some(hook)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{sync::mpsc, thread, time::Duration};
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };

        #[test]
        fn skips_worker_window_with_matching_caption_without_waiting() {
            let (window_tx, window_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let worker = thread::spawn(move || unsafe {
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("Static"),
                    w!("LastWave BotGuard"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("create worker window");
                window_tx.send(hwnd.0 as usize).unwrap();

                // A synchronous WM_GETTEXT will stall until the worker exits
                // this wait. Keep it bounded so a regression fails the test.
                let released = release_rx.recv_timeout(Duration::from_secs(5)).is_ok();
                DestroyWindow(hwnd).expect("destroy worker window");
                released
            });

            let hwnd = HWND(window_rx.recv().expect("receive worker HWND") as *mut _);
            let is_static = has_window_class(hwnd, "Static");
            let is_botguard = is_botguard_window(hwnd);
            let _ = release_tx.send(());

            assert!(
                worker.join().unwrap(),
                "window lookup waited on the worker thread"
            );
            assert!(is_static);
            assert!(!is_botguard);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    pub fn is_sign_in_visible() -> Option<bool> {
        None
    }

    pub fn hide_sign_in() -> bool {
        false
    }

    pub fn show_sign_in() -> bool {
        false
    }

    pub fn hide_botguard() -> bool {
        false
    }

    pub fn show_botguard() -> bool {
        false
    }
}

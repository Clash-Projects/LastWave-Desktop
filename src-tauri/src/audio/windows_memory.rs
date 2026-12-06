use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DEFAULT_TRIM_INTERVAL: Duration = Duration::from_secs(15);

static LAST_TRIM: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

fn last_trim_lock() -> &'static Mutex<Option<Instant>> {
    LAST_TRIM.get_or_init(|| Mutex::new(None))
}

/// Trims the process working set on Windows by calling
/// `SetProcessWorkingSetSize(GetCurrentProcess(), -1, -1)`.
/// Safely does nothing on non-Windows platforms.
pub fn trim_windows_working_set() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

/// Throttled trim: safely reclaims physical RAM pages from the Windows
/// working set at most once every `min_interval` (default 15 seconds).
pub fn trim_windows_working_set_throttled(min_interval: Duration) {
    let now = Instant::now();
    if let Ok(mut guard) = last_trim_lock().lock() {
        if let Some(prev) = *guard {
            if now.duration_since(prev) < min_interval {
                return;
            }
        }
        *guard = Some(now);
    }
    trim_windows_working_set();
}

/// Convenience wrapper matching Dart's default `minInterval = 15s`.
pub fn trim_windows_working_set_default() {
    trim_windows_working_set_throttled(DEFAULT_TRIM_INTERVAL);
}

/// Hints WebView2 on Windows to aggressively purge unused GPU/V8 caches when `low` is true
/// (e.g. minimized or hidden to tray), and restores normal memory target when `low` is false.
pub fn set_webview_memory_usage_low(window: &tauri::WebviewWindow, low: bool) {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows_core_062::Interface;

        let _ = window.with_webview(move |webview| unsafe {
            let Some(webview) = webview.downcast_ref::<tauri_runtime_wry::Webview>() else {
                return;
            };
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                    let level = if low {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    };
                    let _ = core19.SetMemoryUsageTargetLevel(level);
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (window, low);
    }
}

/// Suspends or resumes the Windows WebView2 renderer process via `ICoreWebView2_3::TrySuspend`
/// / `Resume` when hidden to tray or minimized, freeing JS/compositor RAM while Rust audio plays.
pub fn suspend_webview(window: &tauri::WebviewWindow, suspend: bool) {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use webview2_com::TrySuspendCompletedHandler;
        use windows_core_062::{Interface, BOOL};

        let _ = window.with_webview(move |webview| unsafe {
            let Some(webview) = webview.downcast_ref::<tauri_runtime_wry::Webview>() else {
                return;
            };
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                    if suspend {
                        let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                        let _ = core3.TrySuspend(&handler);
                    } else {
                        let mut is_suspended = BOOL::default();
                        if core3.IsSuspended(&mut is_suspended).is_ok() && is_suspended.as_bool() {
                            let _ = core3.Resume();
                        }
                    }
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (window, suspend);
    }
}

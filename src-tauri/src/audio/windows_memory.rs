use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DEFAULT_TRIM_INTERVAL: Duration = Duration::from_secs(15);

static LAST_TRIM: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

fn last_trim_lock() -> &'static Mutex<Option<Instant>> {
    LAST_TRIM.get_or_init(|| Mutex::new(None))
}

fn try_acquire_trim_slot(min_interval: Duration) -> bool {
    let now = Instant::now();
    if let Ok(mut guard) = last_trim_lock().lock() {
        if let Some(prev) = *guard {
            if now.duration_since(prev) < min_interval {
                return false;
            }
        }
        *guard = Some(now);
    }
    true
}

/// Collects each non-zero root PID and all descendant PIDs from a single
/// `(pid, parent_pid)` snapshot using BFS. Cycle-safe on reused PIDs.
#[cfg(any(windows, test))]
fn collect_process_tree(entries: &[(u32, u32)], roots: &[u32]) -> Vec<u32> {
    use std::collections::{HashSet, VecDeque};

    let mut seen: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    for &root in roots {
        if root != 0 && seen.insert(root) {
            queue.push_back(root);
        }
    }
    let mut out = Vec::new();
    while let Some(pid) = queue.pop_front() {
        out.push(pid);
        for &(child_pid, parent_pid) in entries {
            if parent_pid == pid && child_pid != 0 && seen.insert(child_pid) {
                queue.push_back(child_pid);
            }
        }
    }
    out
}

#[cfg(windows)]
fn trim_process_trees(roots: &[u32]) {
    use std::mem::size_of;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, SetProcessWorkingSetSize,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    };

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    trim_windows_working_set();

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let Ok(snapshot) = snapshot else {
        return;
    };
    let _snapshot_guard = HandleGuard(snapshot);

    let mut entries = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                entries.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    for pid in collect_process_tree(&entries, roots) {
        if pid == current_pid {
            continue;
        }
        let Ok(handle) =
            (unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            continue;
        };
        let _guard = HandleGuard(handle);
        unsafe {
            let _ = SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX);
        }
    }
}

/// Trims the host process working set on Windows by calling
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

/// Trims the host process and the WebView2 process tree rooted at its browser
/// process PID (`msedgewebview2.exe` browser, GPU, renderer, network, utility).
/// Only call when the window is inactive (unfocused, minimized, hidden, or
/// closed to tray) so active UI scrolling/animation is never stalled.
pub fn trim_windows_working_set_for_webview(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        let _ = window.with_webview(|webview| unsafe {
            let mut roots = vec![windows::Win32::System::Threading::GetCurrentProcessId()];
            if let Ok(core) = webview.controller().CoreWebView2() {
                let mut wv_pid = 0u32;
                if core.BrowserProcessId(&mut wv_pid).is_ok() && wv_pid != 0 {
                    roots.push(wv_pid);
                }
            }
            trim_process_trees(&roots);
        });
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Throttled trim: safely reclaims physical RAM pages from the Windows
/// working set at most once every `min_interval` (default 15 seconds).
pub fn trim_windows_working_set_throttled(min_interval: Duration) {
    if !try_acquire_trim_slot(min_interval) {
        return;
    }
    trim_windows_working_set();
}

/// Convenience wrapper matching Dart's default `minInterval = 15s`.
pub fn trim_windows_working_set_default() {
    trim_windows_working_set_throttled(DEFAULT_TRIM_INTERVAL);
}

/// Throttled trim covering both the host process and WebView2 child processes.
pub fn trim_windows_working_set_for_webview_default(window: &tauri::WebviewWindow) {
    if !try_acquire_trim_slot(DEFAULT_TRIM_INTERVAL) {
        return;
    }
    trim_windows_working_set_for_webview(window);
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

#[cfg(test)]
mod tests {
    use super::collect_process_tree;

    #[test]
    fn collect_process_tree_finds_grandchildren() {
        let entries = vec![
            (100, 1),   // host
            (200, 100), // webview2 browser
            (201, 200), // gpu
            (202, 200), // renderer
            (203, 202), // nested helper
            (999, 1),   // unrelated process
        ];
        let tree = collect_process_tree(&entries, &[100, 200]);
        assert_eq!(tree, vec![100, 200, 201, 202, 203]);
    }

    #[test]
    fn collect_process_tree_handles_cycles() {
        let entries = vec![(10, 20), (20, 10), (30, 20)];
        let tree = collect_process_tree(&entries, &[10]);
        assert_eq!(tree, vec![10, 20, 30]);
    }

    #[test]
    fn collect_process_tree_ignores_zero_and_unrelated() {
        let entries = vec![(0, 10), (50, 1), (60, 50)];
        let tree = collect_process_tree(&entries, &[0, 10]);
        assert_eq!(tree, vec![10]);
    }

    #[cfg(windows)]
    #[test]
    fn trim_process_trees_safe_on_current_process() {
        let current_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        super::trim_process_trees(&[current_pid, 0]);
    }
}

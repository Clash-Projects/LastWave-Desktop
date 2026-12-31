use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicU64;
#[cfg(target_os = "linux")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static APPLIED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "linux")]
static LAST_TRIM_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "linux")]
const DEFAULT_TRIM_INTERVAL: Duration = Duration::from_secs(15);

#[cfg(target_os = "linux")]
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Freeze glibc's dynamic `mmap` / `trim` thresholds at 128 KiB and cap arenas.
///
/// Linux + glibc only; no-op on other platforms or non-glibc libcs.
pub fn apply_allocator_tuning() {
    if APPLIED.swap(true, Ordering::AcqRel) {
        return;
    }

    #[cfg(target_os = "linux")]
    {
        const THRESHOLD: libc::c_int = 128 * 1024;
        const M_TRIM_THRESHOLD: libc::c_int = -1;
        const M_MMAP_THRESHOLD: libc::c_int = -3;
        const M_ARENA_MAX: libc::c_int = -8;

        // Look up dynamically so musl / non-glibc targets never fail to link.
        unsafe {
            let sym = libc::dlsym(libc::RTLD_DEFAULT, b"mallopt\0".as_ptr().cast());
            if !sym.is_null() {
                let mallopt: unsafe extern "C" fn(libc::c_int, libc::c_int) -> libc::c_int =
                    std::mem::transmute(sym);
                let _ = mallopt(M_TRIM_THRESHOLD, THRESHOLD);
                let _ = mallopt(M_MMAP_THRESHOLD, THRESHOLD);
                let _ = mallopt(M_ARENA_MAX, 2);
            }
        }
    }
}

/// Returns free glibc heap pages back to Linux via `malloc_trim(0)`.
///
/// Linux + glibc only; no-op on other platforms or non-glibc libcs.
pub fn trim_linux_heap() {
    #[cfg(target_os = "linux")]
    {
        LAST_TRIM_MS.store(now_ms(), Ordering::Relaxed);
        unsafe {
            let sym = libc::dlsym(libc::RTLD_DEFAULT, b"malloc_trim\0".as_ptr().cast());
            if !sym.is_null() {
                let malloc_trim: unsafe extern "C" fn(libc::size_t) -> libc::c_int =
                    std::mem::transmute(sym);
                let _ = malloc_trim(0);
            }
        }
    }
}

/// Throttled [`trim_linux_heap`] so blur/periodic loops cannot stall the allocator.
pub fn trim_linux_heap_default() {
    #[cfg(target_os = "linux")]
    {
        let now = now_ms();
        let prev = LAST_TRIM_MS.load(Ordering::Relaxed);
        if now.saturating_sub(prev) < DEFAULT_TRIM_INTERVAL.as_millis() as u64 {
            return;
        }
        if LAST_TRIM_MS
            .compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            trim_linux_heap();
        }
    }
}

/// Installs tighter WebKitGTK network-process memory pressure thresholds before
/// any `WebKitWebsiteDataManager` is created on Linux (no-op elsewhere).
pub fn install_webkit_memory_pressure() {
    #[cfg(target_os = "linux")]
    {
        if gtk::init().is_err() {
            return;
        }
        unsafe {
            let settings = webkit2gtk::ffi::webkit_memory_pressure_settings_new();
            if !settings.is_null() {
                webkit2gtk::ffi::webkit_memory_pressure_settings_set_memory_limit(settings, 220);
                webkit2gtk::ffi::webkit_memory_pressure_settings_set_poll_interval(settings, 5.0);
                webkit2gtk::ffi::webkit_memory_pressure_settings_set_conservative_threshold(
                    settings, 0.55,
                );
                webkit2gtk::ffi::webkit_memory_pressure_settings_set_strict_threshold(
                    settings, 0.80,
                );
                // Never auto-kill the UI or auth WebProcess under transient spikes.
                webkit2gtk::ffi::webkit_memory_pressure_settings_set_kill_threshold(settings, 0.0);
                webkit2gtk::ffi::webkit_website_data_manager_set_memory_pressure_settings(
                    settings,
                );
                webkit2gtk::ffi::webkit_memory_pressure_settings_free(settings);
            }
        }
    }
}

/// Enables resource caching on Linux while disabling the back/forward page cache, and turns off
/// GTK's tooltips: those are separate windows that can appear over other apps while LastWave is
/// in the background. The app draws its own inside the page.
/// No-op elsewhere.
pub fn tune_linux_webview(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    {
        let _ = window.with_webview(|wv| {
            use gtk::prelude::{ObjectExt, WidgetExt};
            use webkit2gtk::{CacheModel, SettingsExt, WebContextExt, WebViewExt};
            let view = wv.inner();
            // Stopped here because WebKit turns has-tooltip back on at every hover.
            view.connect_query_tooltip(|view, _, _, _, _| {
                view.stop_signal_emission_by_name("query-tooltip");
                false
            });
            if let Some(ctx) = view.context() {
                ctx.set_cache_model(CacheModel::DocumentViewer);
            }
            if let Some(settings) = WebViewExt::settings(&view) {
                settings.set_enable_page_cache(false);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = window;
}

/// Clears decoded resource / disk HTTP caches on a Linux WebKitGTK WebView when
/// minimized, hidden to tray, or idle off-screen (no-op elsewhere).
pub fn clear_linux_webview_cache(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    {
        let _ = window.with_webview(|wv| {
            use webkit2gtk::{WebContextExt, WebViewExt};
            if let Some(ctx) = wv.inner().context() {
                ctx.clear_cache();
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = window;
}

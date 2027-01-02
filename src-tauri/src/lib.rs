pub mod audio;
pub mod commands;
mod companion;
#[cfg(windows)]
mod companion_firewall;
mod companion_library;
pub mod extractor;
pub mod integrations;
pub use firebird_models as models;
pub mod storage;
mod tray;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, Manager, RunEvent, WebviewWindowBuilder};

use crate::commands::state::AppState;
use crate::storage::diagnostics_log::DiagnosticsLog;

static ALLOW_EXIT: AtomicBool = AtomicBool::new(false);
static TRAY_READY: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);

const INSTANCE_PORT_FILENAME: &str = "instance.port";

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let tname = thread.name().unwrap_or("<unnamed>");
        let bt = std::backtrace::Backtrace::force_capture();
        let summary = format!("thread={tname} {info}");
        let details = format!("Backtrace:\n{bt}");
        DiagnosticsLog::record_crash("panic", &summary, &details);
        prev(info);
    }));
}

#[cfg(windows)]
mod native_crash {
    use std::ffi::c_void;
    use std::ptr;

    use crate::storage::diagnostics_log::DiagnosticsLog;

    #[repr(C)]
    struct ExceptionRecord {
        exception_code: u32,
        exception_flags: u32,
        exception_record: *const ExceptionRecord,
        exception_address: *const c_void,
        number_parameters: u32,
        exception_information: [usize; 15],
    }

    #[repr(C)]
    pub struct ExceptionPointers {
        exception_record: *const ExceptionRecord,
        context_record: *const c_void,
    }

    type UnhandledExceptionFilter =
        unsafe extern "system" fn(exception_info: *const ExceptionPointers) -> i32;

    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x00000004;
    const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x00000002;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetUnhandledExceptionFilter(
            lp_top_level_exception_filter: Option<UnhandledExceptionFilter>,
        ) -> Option<UnhandledExceptionFilter>;
        fn RtlCaptureStackBackTrace(
            frames_to_skip: u32,
            frames_to_capture: u32,
            back_trace: *mut *mut c_void,
            back_trace_hash: *mut u32,
        ) -> u16;
        fn GetModuleHandleExW(
            dw_flags: u32,
            lp_module_name: *const u16,
            ph_module: *mut *mut c_void,
        ) -> i32;
        fn GetModuleFileNameW(h_module: *mut c_void, lp_filename: *mut u16, n_size: u32) -> u32;
    }

    fn describe_addr(addr: usize) -> String {
        if addr == 0 {
            return "0x0".to_string();
        }
        let mut hmod: *mut c_void = ptr::null_mut();
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                addr as *const u16,
                &mut hmod,
            )
        };
        if ok == 0 || hmod.is_null() {
            return format!("0x{addr:016x}");
        }
        let mut buf = [0u16; 260];
        let len = unsafe { GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32) };
        let module = if len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit(['\\', '/']).next().unwrap_or("?").to_string()
        } else {
            "?".to_string()
        };
        let base = hmod as usize;
        format!("{module}+0x{:x} (0x{addr:016x})", addr.saturating_sub(base))
    }

    unsafe extern "system" fn unhandled_filter(info: *const ExceptionPointers) -> i32 {
        if info.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let rec = (*info).exception_record;
        if rec.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let code = (*rec).exception_code;
        let flags = (*rec).exception_flags;
        let fault = describe_addr((*rec).exception_address as usize);

        let mut frames = [ptr::null_mut::<c_void>(); 24];
        let count =
            RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), ptr::null_mut());
        let mut stack_lines = String::new();
        for (idx, &f) in frames[..count as usize].iter().enumerate() {
            stack_lines.push_str(&format!("  #{idx:02} {}\n", describe_addr(f as usize)));
        }

        let tname = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let summary =
            format!("thread={tname} exception=0x{code:08X} flags=0x{flags:08X} fault={fault}");
        let details = format!("Native stack frames:\n{stack_lines}");
        DiagnosticsLog::record_crash("native", &summary, &details);
        EXCEPTION_CONTINUE_SEARCH
    }

    pub fn install() {
        unsafe {
            SetUnhandledExceptionFilter(Some(unhandled_filter));
        }
    }
}

#[cfg(not(windows))]
mod native_crash {
    pub fn install() {}
}

fn instance_port_path(app_support_dir: &Path) -> PathBuf {
    app_support_dir.join(INSTANCE_PORT_FILENAME)
}

fn signal_existing_instance(app_support_dir: &Path) -> bool {
    let port_path = instance_port_path(app_support_dir);
    // Without a platform mutex on Linux/macOS, there is no signal that another
    // instance is launching when the port file does not exist yet — avoid a 2s
    // cold-start sleep on every normal launch.
    #[cfg(not(windows))]
    if !port_path.exists() {
        return false;
    }
    for _ in 0..25 {
        if let Ok(raw) = std::fs::read_to_string(&port_path) {
            if let Ok(port) = raw.trim().parse::<u16>() {
                if let Ok(mut stream) = TcpStream::connect_timeout(
                    &([127, 0, 0, 1], port).into(),
                    Duration::from_millis(400),
                ) {
                    let _ = stream.write_all(b"SHOW\n");
                    let _ = stream.flush();
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    false
}

#[cfg(windows)]
struct SingleInstanceGuard {
    _handle: windows::Win32::Foundation::HANDLE,
    port_path: PathBuf,
}

#[cfg(not(windows))]
struct SingleInstanceGuard {
    port_path: PathBuf,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.port_path);
        #[cfg(windows)]
        if !self._handle.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self._handle);
            }
        }
    }
}

enum SingleInstanceResult {
    Primary {
        _guard: SingleInstanceGuard,
        warning: Option<&'static str>,
    },
    AlreadyRunning,
}

fn acquire_single_instance(app_support_dir: &Path) -> SingleInstanceResult {
    let port_path = instance_port_path(app_support_dir);

    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;

        let name = windows_core::w!("Local\\ClashProjects.LastWave.SingleInstance");
        if let Ok(handle) = unsafe { CreateMutexW(None, true, name) } {
            let already = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
            let mut warning = None;
            if already {
                if signal_existing_instance(app_support_dir) {
                    return SingleInstanceResult::AlreadyRunning;
                }
                warning = Some(
                    "single-instance: mutex present but wake socket unreachable; continuing",
                );
            }
            return SingleInstanceResult::Primary {
                _guard: SingleInstanceGuard {
                    _handle: handle,
                    port_path,
                },
                warning,
            };
        }
    }

    #[cfg(not(windows))]
    {
        if signal_existing_instance(app_support_dir) {
            return SingleInstanceResult::AlreadyRunning;
        }
    }

    SingleInstanceResult::Primary {
        _guard: SingleInstanceGuard {
            #[cfg(windows)]
            _handle: windows::Win32::Foundation::HANDLE::default(),
            port_path,
        },
        warning: None,
    }
}

fn start_instance_wake_listener(app: tauri::AppHandle, port_path: PathBuf) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        DiagnosticsLog::info("single-instance: failed to bind wake listener");
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let _ = std::fs::write(&port_path, addr.port().to_string());
    DiagnosticsLog::info(&format!(
        "single-instance: listening on 127.0.0.1:{}",
        addr.port()
    ));

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 32];
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 || buf[..n].starts_with(b"SHOW") {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    show_or_recreate_main_window(&handle);
                });
            }
        }
    });
}

fn apply_low_memory_mode(window: &tauri::Window, purge_webkit_cache: bool) {
    if let Some(wv) = window.app_handle().get_webview_window("main") {
        crate::audio::windows_memory::set_webview_memory_usage_low(&wv, true);
        if purge_webkit_cache {
            crate::audio::windows_memory::suspend_webview(&wv, true);
            crate::audio::allocator_tuning::clear_linux_webview_cache(&wv);
        }
        crate::audio::windows_memory::trim_windows_working_set_for_webview(&wv);
    } else {
        crate::audio::windows_memory::trim_windows_working_set();
    }
    if purge_webkit_cache {
        crate::audio::allocator_tuning::trim_linux_heap();
    } else {
        crate::audio::allocator_tuning::trim_linux_heap_default();
    }
    let delayed_app = window.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if purge_webkit_cache {
            if let Some(wv) = delayed_app.get_webview_window("main") {
                if !wv.is_visible().unwrap_or(true) || wv.is_minimized().unwrap_or(false) {
                    crate::audio::windows_memory::suspend_webview(&wv, true);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(wv) = delayed_app.get_webview_window("main") {
            let inactive = !wv.is_visible().unwrap_or(true)
                || wv.is_minimized().unwrap_or(false)
                || !wv.is_focused().unwrap_or(false);
            if inactive {
                crate::audio::windows_memory::trim_windows_working_set_for_webview(&wv);
            } else {
                crate::audio::windows_memory::trim_windows_working_set();
            }
        } else {
            crate::audio::windows_memory::trim_windows_working_set();
        }
        if purge_webkit_cache {
            crate::audio::allocator_tuning::trim_linux_heap();
        }
    });
}

/// At fractional scaling (125%, 150%...), WebView2's GPU tile rasterizer (GaneshGL), Skia Graphite
/// and DirectComposition DelegatedCompositing snap panes and translucent UI differently when
/// neighbouring surfaces tick or hover (1-2px jitter), so those run disabled. GPU rasterization is
/// the single largest CPU saving, so it stays on when every monitor, times the UI zoom, is a whole
/// scale (100%, 200%): there is no half pixel to round. wry's own --disable-features entries are
/// kept (only one --disable-features survives). The spare renderer is never used by this app.
#[cfg(windows)]
fn configure_webview2_args(ui_scale: f64) {
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_some() {
        return;
    }
    let raster = if all_monitors_whole_scale(ui_scale) { "" } else { "--disable-gpu-rasterization " };
    std::env::set_var(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        format!("{raster}--disk-cache-size=104857600 --media-cache-size=67108864 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SkiaGraphite,DelegatedCompositing,SpareRendererForSitePerProcess"),
    );
    DiagnosticsLog::info(&format!("webview2 gpu rasterization {}", if raster.is_empty() { "on" } else { "off (fractional scale)" }));
}

/// True when every connected monitor's scale times the UI zoom is a whole number.
/// Unknown scales count as fractional, which keeps the jitter-safe path.
// shortcut: decided once at launch; a fractional monitor plugged in (or zoom changed) later
// keeps GPU rasterization until the next start.
#[cfg(windows)]
fn all_monitors_whole_scale(ui_scale: f64) -> bool {
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::Win32::UI::Shell::GetScaleFactorForMonitor;

    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let scales = &mut *(data.0 as *mut Vec<u32>);
        scales.push(GetScaleFactorForMonitor(monitor).map(|s| s.0 as u32).unwrap_or(0));
        BOOL(1)
    }
    let mut scales: Vec<u32> = Vec::new();
    let ok = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut scales as *mut _ as isize)) };
    if !ok.as_bool() || scales.is_empty() {
        return false;
    }
    scales.iter().all(|&pct| {
        let device = pct as f64 / 100.0 * ui_scale;
        pct > 0 && (device - device.round()).abs() < 0.01
    })
}

/// A never-shown window owned by the backend, kept for the life of the process.
#[cfg(windows)]
fn media_controls_host_hwnd() -> isize {
    use windows::Win32::Foundation::{HINSTANCE, HWND};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, HMENU, WS_EX_TOOLWINDOW, WS_POPUP};
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            windows_core::w!("STATIC"),
            windows_core::w!("LastWave"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            HINSTANCE::default(),
            None,
        )
        .map(|h| h.0 as isize)
        .unwrap_or(0)
    }
}

/// Spectrum frames only flow while the main window can show them (see `set_view_visible`).
fn app_spectrum_visible(app: &tauri::AppHandle, visible: bool) {
    if let Some(state) = app.try_state::<AppState>() {
        state.spectrum.set_view_visible(visible);
    }
}

fn show_or_recreate_main_window(app: &tauri::AppHandle) {
    app_spectrum_visible(app, true);
    if let Some(win) = app.get_webview_window("main") {
        crate::audio::windows_memory::suspend_webview(&win, false);
        crate::audio::windows_memory::set_webview_memory_usage_low(&win, false);
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }
    if let Some(cfg) = app.config().app.windows.first() {
        match WebviewWindowBuilder::from_config(app, cfg).and_then(|b| b.build()) {
            Ok(win) => {
                crate::audio::allocator_tuning::tune_linux_webview(&win);
                #[cfg(windows)]
                let _ = window_vibrancy::apply_mica(&win, Some(true));
                let _ = win.set_always_on_top(false);
                let snap = app.state::<AppState>().playback.snapshot();
                let _ = win.set_title(&crate::audio::taskbar_controls::format_window_title(&snap));
                #[cfg(windows)]
                if let (Some(tb), Ok(hwnd)) = (
                    app.try_state::<Arc<crate::audio::taskbar_controls::TaskbarControlsService>>(),
                    win.hwnd(),
                ) {
                    tb.attach_to_window(hwnd.0 as isize, Some(&snap));
                }
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
                DiagnosticsLog::info("recreated main window from tray");
            }
            Err(err) => {
                DiagnosticsLog::info(&format!("failed to recreate main window: {err}"));
            }
        }
    }
}

fn shutdown_audio_and_resources(app: &tauri::AppHandle) {
    if SHUTDOWN_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = app.state::<AppState>();
    let _ = std::fs::remove_file(instance_port_path(&state.app_support_dir));
    state.spectrum.unsubscribe(None);
    #[cfg(target_os = "linux")]
    if let Some(mpris) = app.try_state::<Arc<crate::audio::mpris_service::MprisService>>() {
        mpris.dispose();
    }
    if let Some(tb) = app.try_state::<Arc<crate::audio::taskbar_controls::TaskbarControlsService>>()
    {
        tb.dispose();
    }

    let playback = Arc::clone(&state.playback);
    let audio_output = Arc::clone(&state.audio_output);
    let tube = Arc::clone(&state.tube);
    let prefs = Arc::clone(&state.prefs);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let _ = std::thread::Builder::new()
        .name("lw-shutdown".to_string())
        .spawn(move || {
            prefs.flush_sync();
            // The last volume change of a drag may not be saved yet.
            playback.persist_now();
            // Let an in-flight cookie rotation finish writing before exit
            // (close, quit, or handing over to the updater).
            tauri::async_runtime::block_on(async {
                let _ =
                    tokio::time::timeout(Duration::from_millis(300), tube.flush_pending_writes())
                        .await;
            });
            playback.shutdown_sync();
            audio_output.dispose();
            let _ = done_tx.send(());
        });
    // Wait briefly for healthy local teardown without ever stalling the UI message loop
    // if libmpv is waiting on a remote TCP socket or audio driver.
    let _ = done_rx.recv_timeout(Duration::from_millis(500));

    let discord = Arc::clone(&state.discord_presence);
    tauri::async_runtime::spawn(async move {
        discord.shutdown().await;
    });
    DiagnosticsLog::mark_clean_exit();
}

fn quit_application(app: &tauri::AppHandle) {
    ALLOW_EXIT.store(true, Ordering::SeqCst);
    shutdown_audio_and_resources(app);
    app.exit(0);
}

/// Determines whether `WEBKIT_DISABLE_DMABUF_RENDERER=1` should be set for a Linux Wayland
/// session to prevent WebKitWebProcess SIGABRT crashes (e.g. bundled AppImage WebKitGTK +
/// Wayland/EGL DMABUF surface instability).
pub fn should_disable_webkit_dmabuf(
    wayland_display: Option<&str>,
    xdg_session_type: Option<&str>,
    existing_disable_dmabuf: Option<&str>,
    allow_dmabuf: Option<&str>,
) -> bool {
    if existing_disable_dmabuf.is_some() {
        return false;
    }
    if let Some(opt_out) = allow_dmabuf {
        let trimmed = opt_out.trim();
        if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("yes") {
            return false;
        }
    }
    let has_wayland_display = wayland_display.is_some_and(|v| !v.trim().is_empty());
    let is_wayland_session = xdg_session_type
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("wayland"));
    has_wayland_display || is_wayland_session
}

/// Version-aware variant of [`should_disable_webkit_dmabuf`]. On WebKitGTK 2.52+
/// (Skia/DMABUF compositor), forcing `WEBKIT_DISABLE_DMABUF_RENDERER=1` breaks
/// transparent window damage tracking and disables GPU compositing.
pub fn should_disable_webkit_dmabuf_for_version(
    wayland_display: Option<&str>,
    xdg_session_type: Option<&str>,
    existing_disable_dmabuf: Option<&str>,
    allow_dmabuf: Option<&str>,
    webkit_version: Option<(u32, u32)>,
) -> bool {
    if let Some((major, minor)) = webkit_version {
        if (major, minor) >= (2, 52) {
            return false;
        }
    }
    should_disable_webkit_dmabuf(
        wayland_display,
        xdg_session_type,
        existing_disable_dmabuf,
        allow_dmabuf,
    )
}

/// Applies the WebKitGTK DMABUF workaround on Linux Wayland before GTK/WebKit initializes.
/// Users can opt out by setting `LASTWAVE_ALLOW_DMABUF=1` or explicitly setting
/// `WEBKIT_DISABLE_DMABUF_RENDERER`. Skipped on WebKitGTK 2.52+ where disabling DMABUF
/// causes transparent window repaint glitches and slow software compositing.
#[cfg(target_os = "linux")]
pub fn apply_linux_wayland_webkit_workaround() {
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let xdg_session_type = std::env::var("XDG_SESSION_TYPE").ok();
    let existing = std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok();
    let allow_dmabuf = std::env::var("LASTWAVE_ALLOW_DMABUF").ok();
    let webkit_version = unsafe {
        (
            webkit2gtk::ffi::webkit_get_major_version(),
            webkit2gtk::ffi::webkit_get_minor_version(),
        )
    };
    if should_disable_webkit_dmabuf_for_version(
        wayland_display.as_deref(),
        xdg_session_type.as_deref(),
        existing.as_deref(),
        allow_dmabuf.as_deref(),
        Some(webkit_version),
    ) {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let support_dir = AppState::default_app_support_dir();
    let SingleInstanceResult::Primary {
        _guard: _instance_guard,
        warning: single_instance_warning,
    } = acquire_single_instance(&support_dir)
    else {
        return;
    };

    #[cfg(target_os = "linux")]
    {
        apply_linux_wayland_webkit_workaround();
        gtk::init().expect("failed to initialize GTK");
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, b"C\0".as_ptr().cast());
        }
    }
    crate::audio::allocator_tuning::apply_allocator_tuning();
    crate::audio::app_identity::install(&support_dir);
    let app_state = AppState::new(support_dir.clone());
    if let Some(msg) = single_instance_warning {
        DiagnosticsLog::info(msg);
    }
    #[cfg(windows)]
    configure_webview2_args(app_state.prefs.ui_scale());
    crate::integrations::addons::dash_assembler::set_audio_cache_max_bytes(
        (app_state.prefs.audio_cache_limit_mb() as u64) * 1024 * 1024,
    );
    install_panic_hook();
    native_crash::install();
    crate::audio::allocator_tuning::install_webkit_memory_pressure();

    let wake_port_path = instance_port_path(&support_dir);

    let local_art_dir = support_dir.join("local_art");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        // Covers pulled out of local files live in local_art/; the webview can't load raw paths.
        .register_uri_scheme_protocol("lwart", move |_ctx, request| {
            let name = request.uri().path().trim_start_matches('/');
            let valid = !name.is_empty()
                && name.len() < 80
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
                && (name.ends_with(".jpg") || name.ends_with(".png"));
            let body = if valid {
                std::fs::read(local_art_dir.join(name)).ok()
            } else {
                None
            };
            let builder =
                tauri::http::Response::builder().header("Access-Control-Allow-Origin", "*");
            match body {
                Some(bytes) => builder
                    .header(
                        "Content-Type",
                        if name.ends_with(".png") {
                            "image/png"
                        } else {
                            "image/jpeg"
                        },
                    )
                    .header("Cache-Control", "max-age=31536000")
                    .body(bytes),
                None => builder.status(404).body(Vec::new()),
            }
            .unwrap_or_default()
        })
        .manage(app_state)
        .setup(move |app| {
            DiagnosticsLog::info("tauri setup start");
            let handle = app.handle().clone();
            if let Ok(dir) = handle.path().resource_dir() {
                crate::audio::mpv_paths::set_resource_dir(dir);
            }
            start_instance_wake_listener(handle.clone(), wake_port_path.clone());
            let state = app.state::<AppState>();
            state.set_app_handle(handle.clone());
            {
                let companion = Arc::clone(&state.companion);
                let playback = Arc::clone(&state.playback);
                let output = Arc::clone(&state.audio_output);
                let search = Arc::clone(&state.search_repo);
                tauri::async_runtime::spawn(async move {
                    let mut last_error = String::new();
                    loop {
                        let resumed = companion
                            .resume(Arc::clone(&playback), Arc::clone(&output), Arc::clone(&search))
                            .await;
                        let error = resumed.err().unwrap_or_default();
                        if !error.is_empty() && error != last_error {
                            DiagnosticsLog::info(&format!("LAN companion unavailable: {error}"));
                        }
                        last_error = error;
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    }
                });
            }
            {
                let audio_output = Arc::clone(&state.audio_output);
                let playback = Arc::clone(&state.playback);
                tauri::async_runtime::spawn(async move {
                    audio_output.start_device_watch().await;
                    let st = audio_output.state();
                    if !st.selected_id.is_empty() {
                        if let Some(dev) = st.selected() {
                            playback.set_initial_audio_device(&dev.mpv_device_name());
                        }
                    }
                });
            }
            tauri::async_runtime::block_on(async {
                state.tube.load_persisted_connection().await;
                state.spotify_auth.load().await;
            });
            {
                let stale_handle = handle.clone();
                state
                    .tube
                    .set_on_auth_stale_changed(Some(move |stale: bool| {
                        let _ = stale_handle.emit("yt-auth-stale", stale);
                        if stale {
                            commands::extractor::spawn_yt_auto_recovery(stale_handle.clone());
                        }
                    }));
            }
            if state.tube.connection().connected {
                let startup_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    if let Some(st) = startup_handle.try_state::<AppState>() {
                        if st.tube.connection().connected && !st.tube.check_auth().await {
                            commands::extractor::spawn_yt_auto_recovery(startup_handle);
                        }
                    }
                });
            }
            commands::extractor::spawn_yt_rotation_loop(handle.clone());
            state.yt_library_sync.start();
            DiagnosticsLog::info("persisted auth loaded");

            let emit_handle = handle.clone();
            let spectrum = Arc::clone(&state.spectrum);
            let discord = Arc::clone(&state.discord_presence);
            let jam_ctrl = Arc::clone(&state.jam);
            let jam_sync = Arc::clone(&state.jam_sync);
            let playback_for_eq = Arc::clone(&state.playback);
            let eq_weak = Arc::downgrade(&state.equalizer);
            state
                .equalizer
                .set_filter_sink(Some(Arc::new(move |_af: &str| {
                    let pb = Arc::clone(&playback_for_eq);
                    let eq = eq_weak.clone();
                    tauri::async_runtime::spawn(async move {
                        // Spawned tasks can finish out of order while a slider drags;
                        // read the live curve so a stale one never lands last.
                        if let Some(eq) = eq.upgrade() {
                            pb.set_audio_filter(eq.current_mpv_filter()).await;
                        }
                    });
                })));

            let smtc = Arc::new(crate::audio::smtc_service::SmtcService::new());
            smtc.set_macos_now_playing(state.prefs.macos_now_playing());
            {
                let pb_smtc = Arc::clone(&state.playback);
                smtc.set_action_handler(Arc::new(move |action| {
                    pb_smtc.handle_media_control_action(action);
                }));
            }
            state.playback.attach_smtc(Arc::clone(&smtc));
            #[cfg(windows)]
            {
                // SMTC binds to a hidden window of its own, not the webview window: closing to
                // tray destroys the webview window, and media keys must keep working.
                let hwnd = media_controls_host_hwnd();
                let hwnd = if hwnd != 0 {
                    hwnd
                } else {
                    app.get_webview_window("main")
                        .and_then(|w| w.hwnd().ok())
                        .map(|h| h.0 as isize)
                        .unwrap_or(0)
                };
                smtc.startup(hwnd, None);
            }
            #[cfg(target_os = "macos")]
            smtc.startup(0, None);
            app.manage(Arc::clone(&smtc));

            #[cfg(target_os = "linux")]
            {
                let mpris = Arc::new(crate::audio::mpris_service::MprisService::new());
                let raise_handle = handle.clone();
                mpris.set_handler(Arc::new(
                    crate::audio::playback_service::PlaybackServiceMprisHandler {
                        service: Arc::clone(&state.playback),
                        on_raise: Some(Arc::new(move || {
                            let handle = raise_handle.clone();
                            let _ = raise_handle.run_on_main_thread(move || {
                                show_or_recreate_main_window(&handle);
                            });
                        })),
                    },
                ));
                state.playback.attach_mpris(Arc::clone(&mpris));
                let initial = state.playback.snapshot();
                app.manage(Arc::clone(&mpris));
                tauri::async_runtime::spawn(async move {
                    mpris.startup(Some(initial)).await;
                });
            }

            let taskbar_controls =
                Arc::new(crate::audio::taskbar_controls::TaskbarControlsService::new());
            {
                let pb_tb = Arc::clone(&state.playback);
                taskbar_controls.set_action_handler(Arc::new(move |action| {
                    pb_tb.handle_media_control_action(action);
                }));
            }
            app.manage(Arc::clone(&taskbar_controls));
            if let Some(win) = app.get_webview_window("main") {
                crate::audio::allocator_tuning::tune_linux_webview(&win);
            }
            #[cfg(windows)]
            if let Some(win) = app.get_webview_window("main") {
                // Dark Mica from the first frame; the theme retints it via set_window_material.
                let _ = window_vibrancy::apply_mica(&win, Some(true));
                if let Ok(hwnd) = win.hwnd() {
                    let initial_snap = state.playback.snapshot();
                    let _ = win.set_title(&crate::audio::taskbar_controls::format_window_title(
                        &initial_snap,
                    ));
                    taskbar_controls.attach_to_window(hwnd.0 as isize, Some(&initial_snap));
                }
            }

            {
                let discord_hb = Arc::clone(&state.discord_presence);
                let pb_hb = Arc::clone(&state.playback);
                tauri::async_runtime::spawn(async move {
                    discord_hb
                        .start_heartbeat(move || Some(pb_hb.snapshot()))
                        .await;
                });
            }

            {
                let mut remote_rx = jam_ctrl.subscribe_remote();
                let jam_sync_remote = Arc::clone(&jam_sync);
                tauri::async_runtime::spawn(async move {
                    loop {
                        match remote_rx.recv().await {
                            Ok(event) => jam_sync_remote.apply_remote(event).await,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
            }

            {
                let mut snap_rx = jam_ctrl.subscribe_snapshot();
                let jam_sync_sess = Arc::clone(&jam_sync);
                let jam_emit_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let mut prev_jam: Option<crate::integrations::jam::jam_client::JamSnapshot> =
                        None;
                    loop {
                        match snap_rx.recv().await {
                            Ok(next) => {
                                jam_sync_sess
                                    .on_session_changed(prev_jam.as_ref(), &next)
                                    .await;
                                let _ = jam_emit_handle.emit("jam:snapshot", &next);
                                prev_jam = Some(next);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
            }

            let prev_player_snap: Arc<
                std::sync::Mutex<Option<crate::models::player_state::PlayerSnapshot>>,
            > = Arc::new(std::sync::Mutex::new(None));
            let last_window_title: Arc<std::sync::Mutex<String>> =
                Arc::new(std::sync::Mutex::new(String::new()));
            let title_handle = handle.clone();
            let tb_handle = handle.clone();
            let tb_listener = Arc::clone(&taskbar_controls);
            state.playback.add_snapshot_listener(Arc::new(move |snap| {
                spectrum.update_playback(snap);
                let next_title = crate::audio::taskbar_controls::format_window_title(snap);
                let title_changed = last_window_title
                    .lock()
                    .map(|mut g| {
                        if *g != next_title {
                            *g = next_title.clone();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if title_changed {
                    if let Some(win) = title_handle.get_webview_window("main") {
                        let _ = win.set_title(&next_title);
                    }
                }
                if let Some(tb_state) = tb_listener.compute_update(snap) {
                    let tb_ref = Arc::clone(&tb_listener);
                    let _ = tb_handle.run_on_main_thread(move || {
                        tb_ref.apply_state_on_main_thread(tb_state);
                    });
                }
                if discord.should_dispatch() {
                    let discord_snap = Arc::clone(&discord);
                    let snap_clone = snap.clone_without_queue();
                    tauri::async_runtime::spawn(async move {
                        discord_snap.on_snapshot(snap_clone).await;
                    });
                }
                let jam_active = jam_sync.is_active();
                let (prev, queue_changed, current_changed, order_changed) = match prev_player_snap.lock() {
                    Ok(mut guard) => {
                        let q_changed = guard.as_ref().is_none_or(|p| {
                            p.queue_version != snap.queue_version
                                || p.queue.len() != snap.queue.len()
                                || p.current_index != snap.current_index
                                || !std::sync::Arc::ptr_eq(&p.queue, &snap.queue)
                        });
                        let c_changed =
                            q_changed || guard.as_ref().is_none_or(|p| p.current != snap.current);
                        let o_changed = guard.as_ref().is_none_or(|p| {
                            !std::sync::Arc::ptr_eq(&p.shuffle_order, &snap.shuffle_order)
                        });
                        let mut prev_for_jam = if jam_active {
                            guard.as_ref().map(|p| p.clone_without_queue())
                        } else {
                            None
                        };
                        match guard.as_mut() {
                            Some(cached) => {
                                if q_changed {
                                    cached.queue = Arc::clone(&snap.queue);
                                    cached.queue_version = snap.queue_version;
                                    cached.current_index = snap.current_index;
                                }
                                if o_changed {
                                    cached.shuffle_order = Arc::clone(&snap.shuffle_order);
                                }
                                if c_changed {
                                    cached.current = snap.current.clone();
                                }
                                cached.position_ms = snap.position_ms;
                            }
                            None => {
                                *guard = Some(snap.clone());
                                prev_for_jam = None;
                            }
                        }
                        (prev_for_jam, q_changed, c_changed, o_changed)
                    }
                    Err(_) => (None, true, true, true),
                };
                if jam_active {
                    let jam_sync_pb = Arc::clone(&jam_sync);
                    let next_clone = snap.clone_without_queue();
                    tauri::async_runtime::spawn(async move {
                        jam_sync_pb
                            .on_player_snapshot(prev.as_ref(), &next_clone)
                            .await;
                    });
                }
                #[derive(serde::Serialize)]
                #[serde(rename_all = "camelCase")]
                struct PlayerSnapshotTick<'a> {
                    #[serde(skip_serializing_if = "Option::is_none")]
                    current: Option<&'a crate::models::stream_models::PlayableTrack>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    queue: Option<&'a [crate::models::stream_models::PlayableTrack]>,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    shuffle_order: Option<&'a [usize]>,
                    current_index: i32,
                    is_playing: bool,
                    is_buffering: bool,
                    position_ms: u64,
                    duration_ms: u64,
                    volume: f64,
                    shuffle_enabled: bool,
                    repeat_mode: crate::models::stream_models::RepeatMode,
                    speed: f64,
                    sleep_minutes: Option<i32>,
                    error: Option<&'a str>,
                    /// What is actually playing (no URL/headers). `None` until a stream resolves.
                    quality: Option<StreamQuality<'a>>,
                }
                #[derive(serde::Serialize)]
                #[serde(rename_all = "camelCase")]
                struct StreamQuality<'a> {
                    codec: &'a str,
                    bitrate_kbps: i32,
                    is_lossless: bool,
                    bit_depth: i32,
                    sample_rate_khz: f64,
                }
                let tick = PlayerSnapshotTick {
                    current: if current_changed {
                        snap.current.as_ref()
                    } else {
                        None
                    },
                    queue: if queue_changed {
                        Some(snap.queue.as_slice())
                    } else {
                        None
                    },
                    shuffle_order: order_changed.then(|| snap.shuffle_order.as_slice()),
                    current_index: snap.current_index,
                    is_playing: snap.is_playing,
                    is_buffering: snap.is_buffering,
                    position_ms: snap.position_ms,
                    duration_ms: snap.duration_ms,
                    volume: snap.volume,
                    shuffle_enabled: snap.shuffle_enabled,
                    repeat_mode: snap.repeat_mode,
                    speed: snap.speed,
                    sleep_minutes: snap.sleep_minutes,
                    error: snap.error.as_deref(),
                    quality: snap.stream.as_ref().map(|s| StreamQuality {
                        codec: &s.audio_codec,
                        bitrate_kbps: s.bitrate_kbps,
                        is_lossless: s.is_lossless,
                        bit_depth: s.bit_depth,
                        sample_rate_khz: s.sampling_rate_khz,
                    }),
                };
                let _ = emit_handle.emit("player:snapshot", &tick);
            }));

            let tray_result = tray::setup(app);

            TRAY_READY.store(tray_result.is_ok(), Ordering::SeqCst);
            if let Err(ref err) = tray_result {
                DiagnosticsLog::info(&format!("tray setup failed: {err}"));
            } else {
                DiagnosticsLog::info("tray ready");
            }

            show_or_recreate_main_window(&handle);
            let mem_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(60));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    if let Some(wv) = mem_handle.get_webview_window("main") {
                        let inactive = !wv.is_visible().unwrap_or(true)
                            || wv.is_minimized().unwrap_or(false)
                            || !wv.is_focused().unwrap_or(false);
                        if inactive {
                            crate::audio::windows_memory::trim_windows_working_set_for_webview_default(&wv);
                        } else {
                            crate::audio::windows_memory::trim_windows_working_set_default();
                        }
                    } else {
                        crate::audio::windows_memory::trim_windows_working_set_default();
                    }
                    crate::audio::allocator_tuning::trim_linux_heap_default();
                }
            });
            DiagnosticsLog::info("tauri setup complete");

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let app = window.app_handle();
                    let close_to_tray = app.state::<AppState>().prefs.close_to_tray();
                    if close_to_tray && TRAY_READY.load(Ordering::SeqCst) {
                        // Let the window close: its webview processes exit, so tray playback
                        // costs no webview RAM/CPU. Playback, SMTC, MPRIS, Discord and the tray
                        // run in Rust; RunEvent::ExitRequested keeps the app alive and the tray
                        // rebuilds the window (show_or_recreate_main_window).
                        let _ = api;
                        DiagnosticsLog::info("closed main window to tray; webview released");
                        tauri::async_runtime::spawn(async {
                            tokio::time::sleep(Duration::from_millis(1500)).await;
                            crate::audio::windows_memory::trim_windows_working_set();
                            crate::audio::allocator_tuning::trim_linux_heap();
                        });
                    } else {
                        quit_application(app);
                    }
                }
                tauri::WindowEvent::Resized(_) => {
                    let minimized = window.is_minimized().unwrap_or(false);
                    if window.label() == "main" {
                        app_spectrum_visible(window.app_handle(), !minimized);
                    }
                    if minimized {
                        apply_low_memory_mode(window, true);
                    }
                }
                tauri::WindowEvent::Focused(false) => {
                    if let Some(wv) = window.app_handle().get_webview_window("main") {
                        crate::audio::windows_memory::set_webview_memory_usage_low(&wv, true);
                        crate::audio::windows_memory::trim_windows_working_set_for_webview_default(&wv);
                    }
                }
                tauri::WindowEvent::Focused(true) => {
                    if !window.is_minimized().unwrap_or(false) {
                        if window.label() == "main" {
                            app_spectrum_visible(window.app_handle(), true);
                        }
                        if let Some(wv) = window.app_handle().get_webview_window("main") {
                            crate::audio::windows_memory::suspend_webview(&wv, false);
                            crate::audio::windows_memory::set_webview_memory_usage_low(&wv, false);
                        }
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            // commands::player
            commands::companion::companion_status,
            commands::companion::companion_configure,
            commands::companion::companion_allow_library_sync,
            commands::companion::companion_volume_outputs,
            commands::companion::companion_set_volume_output,
            commands::companion::companion_pair_code,
            commands::companion::companion_revoke,
            commands::companion::companion_allow_firewall,
            commands::player::player_snapshot,
            commands::player::spectrum_subscribe,
            commands::player::spectrum_unsubscribe,
            commands::player::spectrum_latest,
            commands::player::player_play,
            commands::player::player_play_queue,
            commands::player::player_play_next,
            commands::player::player_play_next_all,
            commands::player::player_add_to_queue,
            commands::player::player_add_to_queue_all,
            commands::player::player_remove_at,
            commands::player::player_clear_upcoming,
            commands::player::player_move_in_queue,
            commands::player::player_move_in_shuffle_order,
            commands::player::player_toggle,
            commands::player::player_resume,
            commands::player::player_pause,
            commands::player::player_seek,
            commands::player::player_set_volume,
            commands::player::player_next,
            commands::player::player_previous,
            commands::player::player_seek_to_queue_item,
            commands::player::player_toggle_shuffle,
            commands::player::player_cycle_repeat,
            commands::player::player_set_speed,
            commands::player::player_set_pitch,
            commands::player::player_cycle_speed,
            commands::player::player_set_sleep_timer,
            commands::player::player_retry,
            commands::player::player_stop_and_clear,
            commands::player::player_restore_session,
            commands::player::player_persist_now,
            commands::player::player_apply_audio_prefs,
            commands::player::player_refresh_overlap_prefs,
            commands::player::player_cancel_crossfade,
            commands::player::player_debug_mix_state,
            commands::player::eq_get_state,
            commands::player::eq_set_enabled,
            commands::player::eq_toggle_enabled,
            commands::player::eq_set_preset,
            commands::player::eq_set_band_gain,
            commands::player::eq_set_clarity,
            commands::player::eq_set_vocals,
            commands::player::eq_set_reverb,
            commands::player::eq_reset,
            commands::player::eq_presets,
            commands::player::autoeq_search,
            commands::player::eq_apply_autoeq,
            commands::player::eq_clear_autoeq,
            commands::player::eq_save_user_preset,
            commands::player::eq_delete_user_preset,
            commands::player::ear_calibration_state,
            commands::player::ear_calibration_play_comfort,
            commands::player::ear_calibration_start,
            commands::player::ear_calibration_respond,
            commands::player::ear_calibration_toggle_cue,
            commands::player::ear_calibration_set_strength,
            commands::player::ear_calibration_stop,
            commands::player::ear_calibration_apply,
            commands::player::ear_calibration_saved_profiles,
            commands::player::ear_calibration_apply_saved,
            commands::player::ear_calibration_delete_saved,
            commands::player::audio_output_state,
            commands::player::audio_output_refresh_devices,
            commands::player::audio_output_select_device,
            commands::player::audio_output_set_exclusive,
            commands::player::audio_output_set_bit_perfect,
            commands::player::audio_output_set_volume,
            commands::player::audio_output_toggle_mute,
            // commands::settings
            commands::settings::prefs_get,
            commands::settings::set_window_material,
            commands::settings::window_show_snap_layouts,
            commands::settings::prefs_set_bool,
            commands::settings::prefs_set_int,
            commands::settings::prefs_set_double,
            commands::settings::prefs_set_string,
            commands::settings::prefs_set_string_list,
            commands::settings::prefs_remove,
            commands::settings::prefs_get_all_settings,
            commands::settings::secure_read,
            commands::settings::secure_write,
            commands::settings::secure_delete,
            commands::settings::secure_clear_all,
            commands::settings::language_get,
            commands::settings::language_set,
            commands::settings::language_effective,
            commands::settings::diagnostics_is_verbose,
            commands::settings::diagnostics_set_verbose,
            commands::settings::diagnostics_previous_exit_clean,
            commands::settings::diagnostics_log_info,
            commands::settings::diagnostics_session_files,
            commands::settings::diagnostics_suggested_bundle_name,
            commands::settings::diagnostics_export_bundle,
            commands::settings::diagnostics_build_bundle_bytes,
            commands::settings::diagnostics_play_diag,
            commands::settings::diagnostics_export_logs,
            commands::settings::diagnostics_open_log_folder,
            commands::settings::dialog_pick_folder,
            commands::share::share_clip_audio,
            commands::share::share_canvas_bytes,
            commands::share::share_save_file,
            commands::settings::window_set_mini_mode,
            commands::settings::app_release_memory,
            commands::settings::addons_check_manifest,
            commands::settings::addons_status,
            commands::settings::audio_cache_stats,
            commands::settings::audio_cache_clear,
            // commands::extractor
            commands::extractor::yt_search_songs,
            commands::extractor::yt_search_videos,
            commands::extractor::yt_search_mixed,
            commands::extractor::yt_song_moments,
            commands::extractor::yt_search_artists,
            commands::extractor::yt_search_albums,
            commands::extractor::yt_search_playlists,
            commands::extractor::yt_search_top_result,
            commands::extractor::yt_get_suggestions,
            commands::extractor::yt_fetch_home_shelves,
            commands::extractor::yt_fetch_artist_page,
            commands::extractor::yt_mood_chips,
            commands::extractor::yt_browse_shelves,
            commands::extractor::yt_browse_songs,
            commands::extractor::yt_browse_album,
            commands::extractor::yt_browse_albums,
            commands::extractor::yt_fetch_playlist,
            commands::extractor::yt_fetch_related_songs,
            commands::extractor::yt_fetch_song_details,
            commands::extractor::yt_resolve_album_browse_id,
            commands::extractor::yt_resolve_audio_stream,
            commands::extractor::yt_resolve_music_video,
            commands::extractor::yt_fetch_lyrics_tab,
            commands::extractor::yt_fetch_transcript_cues,
            commands::extractor::yt_fetch_podcast_home,
            commands::extractor::yt_fetch_podcast_show,
            commands::extractor::yt_fetch_podcast_show_continuation,
            commands::extractor::yt_search_podcast_episodes,
            commands::extractor::yt_get_connection,
            commands::extractor::yt_is_auth_stale,
            commands::extractor::yt_check_auth,
            commands::extractor::yt_connect_cookies,
            commands::extractor::yt_sign_out,
            commands::extractor::yt_remove_account,
            commands::extractor::yt_fetch_account_info,
            commands::extractor::yt_fetch_available_channels,
            commands::extractor::yt_list_profiles,
            commands::extractor::yt_switch_identity,
            commands::extractor::yt_fetch_liked_songs,
            commands::extractor::yt_like_video,
            commands::extractor::yt_set_artist_subscribed,
            commands::extractor::yt_remove_video_like,
            commands::extractor::yt_fetch_history,
            commands::extractor::yt_fetch_account_playlists,
            commands::extractor::yt_create_remote_playlist,
            commands::extractor::yt_rename_remote_playlist,
            commands::extractor::yt_delete_remote_playlist,
            commands::extractor::yt_add_videos_to_remote_playlist,
            commands::extractor::yt_remove_videos_from_remote_playlist,
            commands::extractor::yt_web_sign_in,
            commands::extractor::yt_web_sign_in_cancel,
            commands::extractor::yt_session_refresh,
            commands::extractor::yt_library_sync_kick,
            commands::extractor::yt_library_sync_apply_held_removals,
            commands::extractor::yt_po_token_set_enabled,
            commands::extractor::yt_po_token_is_enabled,
            commands::extractor::yt_po_token_pre_warm,
            commands::extractor::yt_po_token_mint,
            commands::extractor::yt_find_best_match,
            commands::extractor::yt_find_best_effort_match,
            commands::extractor::yt_fetch_playlist_artwork,
            commands::extractor::yt_report_playback_failure,
            commands::extractor::yt_invalidate_cache,
            commands::extractor::yt_auth_bundle,
            commands::extractor::yt_resolve_identity_for,
            commands::extractor::yt_fetch_channels_for,
            commands::extractor::yt_save_profiles,
            commands::extractor::yt_swr_liked_songs,
            commands::extractor::yt_swr_history,
            commands::extractor::yt_swr_account_playlists,
            commands::extractor::yt_swr_home_shelves,
            commands::extractor::yt_swr_playlist_detail,
            // commands::library
            commands::library::library_search_history_load,
            commands::library::library_search_history_push,
            commands::library::library_search_history_remove,
            commands::library::library_search_history_clear,
            commands::library::library_exclusions_list,
            commands::library::library_exclusions_add,
            commands::library::library_exclusions_remove,
            commands::library::library_recent_plays,
            commands::library::library_plays_for_date,
            commands::library::library_active_play_dates,
            commands::library::library_local_stats_summary,
            commands::library::library_snapshot_cache_stats,
            commands::library::library_snapshot_cache_clear,
            commands::library::library_snapshot_cache_delete,
            commands::library::library_artwork_cache_stats,
            commands::library::library_artwork_cache_clear,
            commands::library::library_artwork_cache_evict,
            commands::library::library_playlists_all,
            commands::library::library_playlists_refresh,
            commands::library::library_playlists_ensure_liked,
            commands::library::library_playlists_liked_keys,
            commands::library::library_playlists_toggle_liked,
            commands::library::library_playlists_create,
            commands::library::library_playlists_create_library,
            commands::library::library_playlists_save_generated,
            commands::library::library_playlists_rename,
            commands::library::library_playlists_set_pinned,
            commands::library::library_playlists_set_custom_cover,
            commands::library::library_playlists_set_custom_cover_data,
            commands::library::library_playlists_delete,
            commands::library::library_playlists_add_track,
            commands::library::library_playlists_remove_track,
            commands::library::library_playlists_apply_batch,
            commands::library::library_playlists_replace_tracks,
            commands::library::library_local_folders,
            commands::library::library_local_add_folder,
            commands::library::library_local_forget_folder,
            commands::library::library_local_rescan,
            commands::library::library_index_tracks,
            commands::library::library_index_albums,
            commands::library::library_index_artists,
            commands::library::library_downloads_all,
            commands::library::library_downloads_enqueue,
            commands::library::library_downloads_cancel,
            commands::library::library_downloads_cancel_active,
            commands::library::library_downloads_delete,
            commands::library::library_downloads_reorganize,
            commands::library::library_downloads_is_downloaded,
            commands::library::library_downloads_local_path,
            commands::library::library_backup_export,
            commands::library::library_backup_export_file,
            commands::library::library_backup_preview,
            commands::library::library_backup_restore_file,
            commands::library::library_stats_count,
            commands::library::library_stats_clear,
            // commands::integrations
            commands::integrations::lyrics_fetch,
            commands::integrations::lyrics_fetch_provider,
            commands::integrations::lyrics_translate,
            commands::integrations::lyrics_romanize,
            commands::integrations::lyrics_get_offset,
            commands::integrations::lyrics_set_offset,
            commands::integrations::lyrics_reset_offset,
            commands::integrations::lastfm_auth_state,
            commands::integrations::lastfm_enter_guest_mode,
            commands::integrations::lastfm_begin_web_auth,
            commands::integrations::lastfm_complete_web_auth,
            commands::integrations::lastfm_save_custom_keys,
            commands::integrations::lastfm_clear_custom_keys,
            commands::integrations::lastfm_sign_out,
            commands::integrations::lastfm_clear_error,
            commands::integrations::lastfm_scrobble_now_playing,
            commands::integrations::lastfm_scrobble_track,
            commands::integrations::lastfm_set_loved,
            commands::integrations::lastfm_queued_count,
            commands::integrations::lastfm_recent_tracks,
            commands::integrations::scrobbler_swr_recent_tracks,
            commands::integrations::lastfm_stats,
            commands::integrations::lastfm_top_tracks,
            commands::integrations::lastfm_top_artists,
            commands::integrations::lastfm_top_albums,
            commands::integrations::lastfm_profile_stats,
            commands::integrations::extra_scrobblers_connect_listenbrainz,
            commands::integrations::extra_scrobblers_disconnect_listenbrainz,
            commands::integrations::extra_scrobblers_connect_librefm,
            commands::integrations::extra_scrobblers_disconnect_librefm,
            commands::integrations::extra_scrobblers_submit,
            commands::integrations::discord_presence_update,
            commands::integrations::discord_presence_shutdown,
            commands::integrations::jam_snapshot,
            commands::integrations::jam_create_room,
            commands::integrations::jam_join_room,
            commands::integrations::jam_leave,
            commands::integrations::jam_send_chat,
            commands::integrations::jam_grant_host,
            commands::integrations::jam_revoke_host,
            commands::integrations::jam_transfer_admin,
            commands::integrations::jam_broadcast_queue,
            commands::integrations::jam_room_counts,
            commands::integrations::jam_parse_code,
            commands::integrations::jam_invite_link,
            commands::integrations::jam_clear_notice,
            commands::integrations::jam_on_player_snapshot,
            commands::integrations::spotify_connected,
            commands::integrations::spotify_connect_sp_dc,
            commands::integrations::spotify_disconnect,
            commands::integrations::spotify_verify,
            commands::integrations::spotify_user_playlists,
            commands::integrations::spotify_playlist,
            commands::integrations::spotify_home,
            commands::integrations::spotify_song_radio,
            commands::integrations::spotify_canvas,
            commands::integrations::podcasts_home,
            commands::integrations::podcasts_show,
            commands::integrations::podcasts_more,
            commands::integrations::podcasts_search,
            commands::integrations::podcasts_remember,
            commands::integrations::podcasts_resume_ms,
            commands::integrations::playlist_preview_link,
            commands::integrations::playlist_preview_file,
            commands::integrations::playlist_import_preview,
            commands::integrations::playlist_export_csv,
            commands::integrations::playlist_export_m3u,
            commands::integrations::playlist_detect_link,
            commands::integrations::artwork_resolve_track,
            commands::integrations::artwork_resolve_album,
            commands::integrations::artwork_resolve_artist,
            commands::integrations::artwork_lookup_animated,
            commands::integrations::artwork_lookup_artist_banner,
            commands::integrations::artwork_lookup_album_years,
            commands::integrations::home_load_feed,
            commands::integrations::home_load_new_albums,
            commands::integrations::home_load_personal_mix,
            commands::integrations::feed_fetch_mix,
            commands::integrations::feed_generate_for_tag,
            commands::integrations::feed_fetch_genre_tracks,
            commands::integrations::search_suggestions,
            commands::integrations::search_query,
            commands::integrations::search_songs_for,
            commands::integrations::search_history,
            commands::integrations::search_push_history,
            commands::integrations::search_clear_history,
            commands::integrations::search_remove_history,
            commands::integrations::stats_compute_listening,
            commands::integrations::stats_play_log,
            commands::integrations::updates_check,
            commands::integrations::track_genre,
            commands::integrations::stats_track_genres,
            commands::integrations::updates_install,
            commands::integrations::updates_cancel,
            // commands::plugins
            commands::plugins::plugins_is_safe_mode,
            commands::plugins::plugins_state,
            commands::plugins::plugins_install,
            commands::plugins::plugins_set_enabled,
            commands::plugins::plugins_set_all_disabled,
            commands::plugins::plugins_uninstall,
            commands::plugins::plugins_fetch_registry,
            commands::plugins::plugins_fetch_remote_text,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            let close_to_tray = app_handle.state::<AppState>().prefs.close_to_tray();
            if !ALLOW_EXIT.load(Ordering::SeqCst)
                && TRAY_READY.load(Ordering::SeqCst)
                && close_to_tray
            {
                api.prevent_exit();
            } else {
                shutdown_audio_and_resources(app_handle);
            }
        }
        RunEvent::Exit => {
            shutdown_audio_and_resources(app_handle);
        }
        _ => {}
    });
}

#[cfg(test)]
mod wayland_workaround_tests {
    use super::{should_disable_webkit_dmabuf, should_disable_webkit_dmabuf_for_version};

    #[test]
    fn enables_on_wayland_display_when_unset() {
        assert!(should_disable_webkit_dmabuf(Some("wayland-0"), None, None, None));
    }

    #[test]
    fn enables_on_xdg_session_type_wayland_case_insensitive() {
        assert!(should_disable_webkit_dmabuf(None, Some("Wayland"), None, None));
    }

    #[test]
    fn skips_on_x11_session() {
        assert!(!should_disable_webkit_dmabuf(None, Some("x11"), None, None));
        assert!(!should_disable_webkit_dmabuf(Some("  "), Some("x11"), None, None));
    }

    #[test]
    fn respects_existing_webkit_env_var() {
        assert!(!should_disable_webkit_dmabuf(
            Some("wayland-0"),
            Some("wayland"),
            Some("0"),
            None,
        ));
    }

    #[test]
    fn respects_opt_out_env_var() {
        assert!(!should_disable_webkit_dmabuf(
            Some("wayland-0"),
            Some("wayland"),
            None,
            Some("1"),
        ));
        assert!(!should_disable_webkit_dmabuf(
            Some("wayland-0"),
            None,
            None,
            Some("true"),
        ));
        assert!(should_disable_webkit_dmabuf(
            Some("wayland-0"),
            None,
            None,
            Some("0"),
        ));
    }

    #[test]
    fn skips_disable_dmabuf_on_webkitgtk_2_52_and_newer() {
        assert!(should_disable_webkit_dmabuf_for_version(
            Some("wayland-0"),
            Some("wayland"),
            None,
            None,
            Some((2, 46)),
        ));
        assert!(!should_disable_webkit_dmabuf_for_version(
            Some("wayland-0"),
            Some("wayland"),
            None,
            None,
            Some((2, 52)),
        ));
        assert!(!should_disable_webkit_dmabuf_for_version(
            Some("wayland-0"),
            Some("wayland"),
            None,
            None,
            Some((2, 54)),
        ));
    }
}

#[cfg(test)]
mod single_instance_tests {
    use super::{instance_port_path, signal_existing_instance, SingleInstanceGuard};
    use std::io::Read;
    use std::net::TcpListener;
    use std::path::PathBuf;

    fn temp_support_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "lastwave_single_instance_{label}_{}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn signal_existing_instance_sends_show_to_listener() {
        let dir = temp_support_dir("signal");
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(instance_port_path(&dir), port.to_string()).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 16];
            let n = stream.read(&mut buf).unwrap();
            buf[..n].to_vec()
        });

        assert!(signal_existing_instance(&dir));
        let received = server.join().unwrap();
        assert_eq!(received, b"SHOW\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_instance_guard_removes_port_file_on_drop() {
        let dir = temp_support_dir("drop");
        let port_path = instance_port_path(&dir);
        std::fs::write(&port_path, "12345").unwrap();
        assert!(port_path.exists());

        {
            let _guard = SingleInstanceGuard {
                #[cfg(windows)]
                _handle: windows::Win32::Foundation::HANDLE::default(),
                port_path: port_path.clone(),
            };
        }

        assert!(!port_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn signal_existing_instance_returns_immediately_when_port_file_missing() {
        let dir = temp_support_dir("missing");
        let start = std::time::Instant::now();
        assert!(!signal_existing_instance(&dir));
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "missing port file should not trigger retry sleep"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // WebView2 browser flags are set in lastwave_lib::run() once the UI zoom pref is loaded.
    #[cfg(target_os = "linux")]
    {
        // Cap glibc per-thread arenas across host + WebKit child processes so Tokio,
        // libmpv, and WebKitWebProcess do not fragment freed buffers across dozens of arenas.
        if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
            std::env::set_var("MALLOC_ARENA_MAX", "2");
        }
        // Route GLib small-block allocations on older GLib (<2.76) straight to malloc
        // so periodic malloc_trim(0) can return idle UI-host pages to Linux.
        if std::env::var_os("G_SLICE").is_none() {
            std::env::set_var("G_SLICE", "always-malloc");
        }
        // Avoid WebKitGTK DMABUF renderer SIGABRTs on Wayland (especially in AppImages).
        lastwave_lib::apply_linux_wayland_webkit_workaround();
    }
    lastwave_lib::run();
}

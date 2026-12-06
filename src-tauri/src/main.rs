// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // At fractional scaling (150%), WebView2's GPU tile rasterizer (GaneshGL), Skia Graphite,
    // and DirectComposition DelegatedCompositing snap panes and translucent UI components
    // differently when neighboring surfaces tick or hover. Disable all three together while
    // keeping hardware DComp compositing, video decode, and backdrop-filter active, and
    // preserve wry's own --disable-features entries (only one --disable-features survives).
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-gpu-rasterization --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SkiaGraphite,DelegatedCompositing,SpareRendererForSitePerProcess",
        );
    }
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
    }
    lastwave_lib::run();
}

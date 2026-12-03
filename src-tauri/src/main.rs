// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // At fractional scaling (150%), WebView2's GPU tile rasterizer (GaneshGL) rounds
    // content tiles differently across composited panes and hovers, causing 1-2px frame
    // jitter on panes and text. Disabling GPU rasterization moves 2D tile rasterization to
    // CPU workers while keeping DirectComposition, hardware video decode, and backdrop blur.
    // Preserves wry's own --disable-features defaults because this is a standalone flag.
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-gpu-rasterization",
        );
    }
    lastwave_lib::run();
}

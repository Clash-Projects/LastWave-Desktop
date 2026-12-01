// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // At fractional scaling (150%), WebView2's Skia Graphite renderer and DirectComposition
    // delegated compositing round the body layer differently from the separately composited
    // title bar and player dock between frames, so the rail and page jump 1-2px at random.
    // Fall back to the stable paths. Set before any webview exists so every window (main,
    // sign-in, BotGuard) shares one WebView2 environment; wry's own defaults are repeated
    // because only one --disable-features value survives. A value already in the
    // environment (debugging) wins.
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,SkiaGraphite,DelegatedCompositing",
        );
    }
    lastwave_lib::run();
}

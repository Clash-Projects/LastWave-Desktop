//! Platform-specific YouTube Music sign-in windows.

#[cfg(target_os = "linux")]
#[path = "yt_login_linux.rs"]
mod platform;
#[cfg(target_os = "linux")]
pub use platform::YtLoginWebview;

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use gpui::Window;
    use wry::{PageLoadEvent, WebContext, WebView, WebViewBuilder};

    const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
    const HOME_URL: &str = "https://music.youtube.com/";
    /// Escape inside the page asks the shell to cancel (the webview owns keyboard
    /// focus while it is open, so GPUI never sees the key itself).
    const CANCEL_SCRIPT: &str = "document.addEventListener('keydown', function (e) { \
    if (e.key === 'Escape') { window.ipc.postMessage('lw-cancel'); } \
}, true);";

    pub struct YtLoginWebview {
        webview: WebView,
        /// Keeps the WebView environment (and its data directory) alive with the view.
        _context: WebContext,
        ready: Arc<AtomicBool>,
        cancelled: Arc<AtomicBool>,
    }

    impl YtLoginWebview {
        /// Opens the sign-in webview below the app's top bar. `None` when the
        /// platform cannot host a webview inside the GPUI window.
        pub fn open(
            window: &mut Window,
            app_support_dir: &std::path::Path,
        ) -> Result<Self, String> {
            let profile_dir =
                lastwave_core::extractor::webview_profile::webview_user_data_folder_in(
                    app_support_dir,
                    "auth",
                )
                .ok_or_else(|| "Could not create the sign-in profile directory".to_string())?;

            let mut context = WebContext::new(Some(profile_dir));
            let ready = Arc::new(AtomicBool::new(false));
            let cancelled = Arc::new(AtomicBool::new(false));
            let ready_cb = Arc::clone(&ready);
            let cancel_cb = Arc::clone(&cancelled);

            let viewport = window.viewport_size();
            let scale = window.scale_factor();
            let top = (44.0 * scale).round() as i32;
            let width = (f32::from(viewport.width) * scale).round() as i32;
            let height = ((f32::from(viewport.height) * scale).round() as i32 - top).max(1);
            let bounds = wry::Rect {
                position: wry::dpi::Position::Physical(wry::dpi::PhysicalPosition::new(0, top)),
                size: wry::dpi::Size::Physical(wry::dpi::PhysicalSize::new(
                    width.max(1) as u32,
                    height.max(1) as u32,
                )),
            };

            let builder = WebViewBuilder::new_with_web_context(&mut context)
                .with_url(LOGIN_URL)
                .with_bounds(bounds)
                .with_initialization_script(CANCEL_SCRIPT)
                .with_ipc_handler(move |request| {
                    if request.body().trim() == "lw-cancel" {
                        cancel_cb.store(true, Ordering::SeqCst);
                    }
                })
                .with_on_page_load_handler(move |event, url| {
                    if matches!(event, PageLoadEvent::Finished) && url.starts_with(HOME_URL) {
                        ready_cb.store(true, Ordering::SeqCst);
                    }
                });

            // WKWebView's UA has no Safari token; YouTube Music would refuse it.
            #[cfg(target_os = "macos")]
            let builder = builder.with_user_agent(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
             (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
            );

            let webview = builder
                .build_as_child(window)
                .map_err(|err| err.to_string())?;
            Ok(Self {
                webview,
                _context: context,
                ready,
                cancelled,
            })
        }

        pub fn is_ready(&self) -> bool {
            self.ready.load(Ordering::SeqCst)
        }

        pub fn is_cancelled(&self) -> bool {
            self.cancelled.load(Ordering::SeqCst)
        }

        /// `Cookie` header for youtube.com/google.com, or `None` until a signed-in
        /// session exists (landing on the home page signed-out also fires the
        /// page-load event, so the session cookie is the real signal).
        pub fn cookie_header(&self) -> Option<String> {
            let cookies = self.webview.cookies().ok()?;
            let header = cookies
                .iter()
                .filter(|c| {
                    let domain = c.domain().unwrap_or_default().to_ascii_lowercase();
                    domain.ends_with("youtube.com") || domain.ends_with("google.com")
                })
                .map(|c| format!("{}={}", c.name(), c.value()))
                .collect::<Vec<_>>()
                .join("; ");
            let signed_in = header
                .split("; ")
                .any(|part| part.starts_with("SAPISID=") || part.starts_with("__Secure-3PAPISID="));
            signed_in.then_some(header)
        }
    }
}
#[cfg(not(target_os = "linux"))]
pub use platform::YtLoginWebview;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::innertube_api::{InnerTubeMusicApi, YtConnection};
use super::yt_library_providers::YtLibraryProviders;
use super::yt_web_login::{YtWebLogin, SILENT_REFRESH_TIMEOUT};

pub const ROTATION_INTERVAL: Duration = Duration::from_secs(10 * 60);
pub const MIN_ROTATION_GAP: Duration = Duration::from_secs(60);
const AUTO_RECOVERY_COOLDOWN: Duration = Duration::from_secs(30 * 60);

struct RunningGuard<'a>(&'a AtomicBool);

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Optional callback notified after a silent refresh verifies and persists a new cookie jar.
pub type CaptureSyncCallback = dyn Fn(&str, &str, &YtConnection) + Send + Sync;

/// Silent session maintenance for the YouTube Music connection.
///
/// Reuses the hidden sign-in WebView (or spins it up once on demand via
/// [`Self::auto_recover`]) so Google re-mints rotated `__Secure-*PSIDTS` cookies
/// against the persisted WebView2 profile without disrupting the user.
pub struct YtSessionKeeper {
    running: AtomicBool,
    auto_attempted: AtomicBool,
    auto_attempted_at: Mutex<Option<Instant>>,
    last_rotation_attempt: Mutex<Option<Instant>>,
}

impl Default for YtSessionKeeper {
    fn default() -> Self {
        Self::new()
    }
}

impl YtSessionKeeper {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            auto_attempted: AtomicBool::new(false),
            auto_attempted_at: Mutex::new(None),
            last_rotation_attempt: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Whether this run already spent its automatic recovery attempt.
    pub fn auto_attempted(&self) -> bool {
        self.auto_attempted.load(Ordering::Acquire)
    }

    /// One automatic, zero-UI recovery per cooldown window.
    pub async fn auto_recover(
        &self,
        api: &Arc<InnerTubeMusicApi>,
        web_login: &Arc<YtWebLogin>,
        library_providers: Option<&YtLibraryProviders>,
        on_capture: Option<&CaptureSyncCallback>,
    ) -> bool {
        if self.running.load(Ordering::Acquire) {
            return false;
        }
        if let Ok(mut attempted_at) = self.auto_attempted_at.lock() {
            if attempted_at.is_some_and(|at| at.elapsed() >= AUTO_RECOVERY_COOLDOWN) {
                *attempted_at = None;
                self.auto_attempted.store(false, Ordering::Release);
            }
        }
        if self.auto_attempted.swap(true, Ordering::AcqRel) {
            return false;
        }
        if let Ok(mut attempted_at) = self.auto_attempted_at.lock() {
            *attempted_at = Some(Instant::now());
        }
        self.refresh(api, web_login, library_providers, on_capture, true)
            .await
    }

    /// Attempts a zero-UI refresh. Returns `true` when the server accepted a
    /// freshly captured session and the stored jar was replaced.
    pub async fn refresh(
        &self,
        api: &Arc<InnerTubeMusicApi>,
        web_login: &Arc<YtWebLogin>,
        library_providers: Option<&YtLibraryProviders>,
        on_capture: Option<&CaptureSyncCallback>,
        allow_create_window: bool,
    ) -> bool {
        if self.running.load(Ordering::Acquire) {
            return false;
        }
        let conn = api.connection();
        if !conn.connected {
            return false;
        }
        if self.running.swap(true, Ordering::AcqRel) {
            return false;
        }
        let _guard = RunningGuard(&self.running);
        let now = Instant::now();
        if let Ok(mut last_attempt) = self.last_rotation_attempt.lock() {
            if last_attempt.is_some_and(|at| now.duration_since(at) < MIN_ROTATION_GAP) {
                return false;
            }
            *last_attempt = Some(now);
        }

        // Pure-HTTP cookie rotation first: no WebView, works for pasted
        // cookies too, and keeps the saved session alive across restarts.
        if api.rotate_session_cookies().await && api.verify_connection(true).await.is_ok() {
            if let Some(providers) = library_providers {
                providers.invalidate_account_surfaces();
            }
            return true;
        }
        let current = api.connection();
        if current.generation != conn.generation || !current.connected {
            return false;
        }
        if api.verify_connection(false).await.is_ok() {
            return true;
        }
        if conn.webview_profile.is_empty() {
            return false;
        }
        if !allow_create_window && !web_login.has_cached_window().await {
            return false;
        }

        let Some(header) = web_login
            .refresh_silently(
                SILENT_REFRESH_TIMEOUT,
                allow_create_window,
                &conn.webview_profile,
                &current.cookies,
            )
            .await
        else {
            return false;
        };
        if header.is_empty() {
            return false;
        }
        if api.connection().generation != conn.generation {
            return false;
        }

        if api
            .connect_with_metadata(
                &header,
                &conn.profile_email,
                &conn.active_page_id,
                &conn.webview_profile,
                (!conn.session_metadata.datasync_id.is_empty()).then(|| conn.session_metadata.clone()),
            )
            .await
            .is_err()
        {
            return false;
        }

        let updated_conn = api.connection();
        if let Some(cb) = on_capture {
            cb(&header, &conn.active_page_id, &updated_conn);
        }
        if let Some(providers) = library_providers {
            providers.invalidate_account_surfaces();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractor::http_client::HttpClientFactory;
    use crate::extractor::yt_web_login::{
        BoxFuture, LoginWebviewHost, LoginWebviewSession, YtJarCookie,
    };
    use crate::storage::secure_store::SecureStore;

    struct DummyHost;

    impl LoginWebviewHost for DummyHost {
        fn is_available(&self) -> BoxFuture<'_, bool> {
            Box::pin(async { false })
        }

        fn create_window(
            &self,
            _show: bool,
            _profile_key: &str,
        ) -> BoxFuture<'_, Result<Arc<dyn LoginWebviewSession>, String>> {
            Box::pin(async { Err("unavailable".to_string()) })
        }
    }

    #[tokio::test]
    async fn auto_recover_marks_attempt_once_and_skips_when_disconnected() {
        let client = HttpClientFactory::create().expect("client");
        let secure = Arc::new(SecureStore::in_memory());
        let api = Arc::new(InnerTubeMusicApi::new(client, secure, None));
        let web_login = Arc::new(YtWebLogin::new(Arc::new(DummyHost)));
        let keeper = YtSessionKeeper::new();

        assert!(!keeper.auto_attempted());
        assert!(!keeper.is_running());

        let ok1 = keeper.auto_recover(&api, &web_login, None, None).await;
        assert!(!ok1);
        assert!(keeper.auto_attempted());
        assert!(!keeper.is_running());

        // Second call short-circuits cleanly.
        let ok2 = keeper.auto_recover(&api, &web_login, None, None).await;
        assert!(!ok2);
        let _ = YtJarCookie::default();
    }
}

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tokio::sync::{oneshot, Mutex as AsyncMutex, Notify};
use url::Url;

use super::webview_profile::{reset_webview_profile, webview_user_data_folder};
use super::innertube_api::YtSessionMetadata;
use super::yt_webview_guard::{YtWebviewGuard, YT_SIGN_IN_TITLE};

pub const LOGIN_URL: &str = "https://music.youtube.com/";
pub const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
pub const LOGOUT_URL: &str = "https://accounts.google.com/Logout";
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const DEFAULT_LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const SILENT_REFRESH_TIMEOUT: Duration = Duration::from_secs(75);
pub const WINDOW_TITLE: &str = YT_SIGN_IN_TITLE;

// Keep the native WebKit browser identity consistent in requests and JavaScript.
#[cfg(target_os = "macos")]
const MAC_SAFARI_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// Derive a stable WebKit store ID from the saved account key. Keep this namespace
/// unchanged so app upgrades continue to open the same persistent stores.
#[cfg(any(target_os = "macos", test))]
fn mac_login_store_identifier(profile_key: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    hash.update(b"com.lastwave.lastwave_desktop/yt-login/v1/");
    hash.update(profile_key.as_bytes());
    let digest = hash.finalize();
    let mut identifier = [0; 16];
    identifier.copy_from_slice(&digest[..16]);
    identifier
}

const SAPISID_NAMES: &[&str] = &[
    "__Secure-3PAPISID",
    "__Secure-1PAPISID",
    "SAPISID",
    "APISID",
];

/// Why the last [`YtWebLogin::sign_in`] attempt produced no session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YtSignInFailure {
    #[default]
    None,
    Unavailable,
    StartFailed,
    WindowClosed,
    Timeout,
    BlankPage,
    BrowserBlocked,
    NoSession,
}

/// A cookie as read from the system WebView jar.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YtJarCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtPageState {
    pub url: Option<String>,
    pub signed_in: Option<bool>,
}

impl YtPageState {
    fn allows_cookie_capture(&self) -> bool {
        self.signed_in != Some(false) && YtWebLogin::is_acceptable_host(self.url.as_deref())
    }
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Abstract handle over an interactive login WebView window (backed by Tauri
/// `WebviewWindow` in production and mockable in unit tests).
pub trait LoginWebviewSession: Send + Sync {
    fn launch(&self, url: &str, trigger_url_request: bool) -> BoxFuture<'_, Result<(), String>>;
    fn eval_js(&self, script: &str) -> BoxFuture<'_, Result<Option<String>, String>>;
    fn read_cookies(&self) -> BoxFuture<'_, Option<Vec<YtJarCookie>>>;
    fn set_visible(&self, visible: bool) -> BoxFuture<'_, Result<(), String>>;
    fn bring_to_foreground(&self) -> BoxFuture<'_, Result<(), String>>;
    fn unpark_centered(&self) -> BoxFuture<'_, Result<(), String>>;
    fn is_closed(&self) -> bool;
    fn current_url(&self) -> Option<String> {
        None
    }
    fn loaded_url(&self) -> Option<String> {
        self.current_url()
    }
    fn wait_for_page_load(&self, timeout: Duration) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            tokio::time::sleep(timeout).await;
            false
        })
    }
    fn sync_cookies(&self, _header: &str) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("cookie synchronization unavailable".to_string()) })
    }
    fn release_hidden(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Factory managing the single reusable login WebView window.
pub trait LoginWebviewHost: Send + Sync {
    fn is_available(&self) -> BoxFuture<'_, bool>;
    fn create_window(
        &self,
        show: bool,
        profile_key: &str,
    ) -> BoxFuture<'_, Result<Arc<dyn LoginWebviewSession>, String>>;
}

// Production Tauri Webview Implementation

pub struct TauriLoginWebviewHost {
    app: AppHandle,
}

impl TauriLoginWebviewHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl LoginWebviewHost for TauriLoginWebviewHost {
    fn is_available(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { true })
    }

    fn create_window(
        &self,
        show: bool,
        profile_key: &str,
    ) -> BoxFuture<'_, Result<Arc<dyn LoginWebviewSession>, String>> {
        let profile_key = profile_key.to_string();
        Box::pin(async move {
            let session = TauriLoginWebviewSession::spawn(&self.app, show, &profile_key).await?;
            Ok(Arc::new(session) as Arc<dyn LoginWebviewSession>)
        })
    }
}

#[derive(Default)]
struct LoginPageLoad {
    url: RwLock<Option<String>>,
    changed: Notify,
}

impl LoginPageLoad {
    fn update(&self, url: &str, finished: bool) {
        if let Ok(mut loaded) = self.url.write() {
            *loaded = finished.then(|| url.to_string());
        }
        if finished {
            self.changed.notify_one();
        }
    }

    fn loaded_url(&self) -> Option<String> {
        self.url.read().ok().and_then(|url| url.clone())
    }
}

pub struct TauriLoginWebviewSession {
    window: WebviewWindow,
    closed: Arc<AtomicBool>,
    parked: Arc<AtomicBool>,
    page_load: Arc<LoginPageLoad>,
}

impl TauriLoginWebviewSession {
    async fn spawn(app: &AppHandle, show: bool, profile_key: &str) -> Result<Self, String> {
        let closed = Arc::new(AtomicBool::new(false));
        let page_load = Arc::new(LoginPageLoad::default());
        let page_load_handler = Arc::clone(&page_load);

        let profile_suffix: String = profile_key
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .collect();
        let profile_suffix = if profile_suffix.is_empty() {
            "legacy".to_string()
        } else {
            profile_suffix
        };
        let label = format!("yt_sign_in_{profile_suffix}");
        if let Some(existing) = app.get_webview_window(&label) {
            let _ = existing.destroy();
        }

        let park = !show && cfg!(target_os = "windows");
        let initial = WebviewUrl::External(
            Url::parse("about:blank").map_err(|e| format!("invalid url: {e}"))?,
        );
        let mut builder = WebviewWindowBuilder::new(app, label, initial)
            .title(WINDOW_TITLE)
            .inner_size(480.0, 760.0)
            .visible(show && !park)
            .on_page_load(move |_, payload| {
                page_load_handler.update(
                    payload.url().as_str(),
                    matches!(payload.event(), PageLoadEvent::Finished),
                );
            });

        #[cfg(target_os = "windows")]
        {
            builder = builder.window_classname(super::yt_webview_guard::YT_SIGN_IN_WINDOW_CLASS);
        }

        if park {
            builder = builder.position(-32000.0, -32000.0);
        } else {
            builder = builder.center();
        }

        let folder_slot = if profile_key == "legacy" {
            "auth".to_string()
        } else {
            format!("auth_{profile_suffix}")
        };
        if let Some(folder) = webview_user_data_folder(&folder_slot) {
            builder = builder.data_directory(folder);
        }

        #[cfg(target_os = "macos")]
        {
            // Named persistent stores isolate accounts on macOS 14+. Older macOS
            // versions fall back to WebKit's default persistent store.
            builder = builder
                .user_agent(MAC_SAFARI_USER_AGENT)
                .profile_identifier(mac_login_store_identifier(profile_key))
                .incognito(false);
        }

        let window = builder
            .build()
            .map_err(|e| format!("create sign-in webview: {e}"))?;
        crate::audio::allocator_tuning::tune_linux_webview(&window);

        let closed_clone = Arc::clone(&closed);
        let win_clone = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                closed_clone.store(true, Ordering::Release);
                if cfg!(target_os = "linux") {
                    // Hide, never destroy (upstream Linux GTK/EGL segfault protection).
                    api.prevent_close();
                    let _ = YtWebviewGuard::hide();
                    let _ = win_clone.hide();
                    if let Ok(blank) = Url::parse("about:blank") {
                        let _ = win_clone.navigate(blank);
                    }
                    crate::audio::allocator_tuning::clear_linux_webview_cache(&win_clone);
                }
            } else if let WindowEvent::Destroyed = event {
                closed_clone.store(true, Ordering::Release);
            }
        });

        if !show {
            if cfg!(target_os = "linux") {
                let _ = YtWebviewGuard::hide();
                let _ = window.hide();
            } else {
                let _ = window.hide();
                crate::audio::windows_memory::set_webview_memory_usage_low(&window, true);
            }
        } else if cfg!(target_os = "linux") {
            let _ = YtWebviewGuard::show();
            let _ = window.show();
            let _ = window.set_focus();
        } else {
            crate::audio::windows_memory::suspend_webview(&window, false);
            crate::audio::windows_memory::set_webview_memory_usage_low(&window, false);
            let _ = window.show();
            let _ = window.set_focus();
        }

        Ok(Self {
            window,
            closed,
            parked: Arc::new(AtomicBool::new(park)),
            page_load,
        })
    }

    fn parse_eval_result(raw: &str) -> Result<Option<String>, String> {
        if raw.len() > 262_144 {
            return Err("eval result too large".to_string());
        }
        serde_json::from_str(raw).map_err(|error| format!("invalid eval result: {error}"))
    }
}

impl LoginWebviewSession for TauriLoginWebviewSession {
    fn sync_cookies(&self, header: &str) -> BoxFuture<'_, Result<(), String>> {
        let pairs: Vec<(String, String)> = header
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        Box::pin(async move {
            for existing in self.window.cookies().map_err(|error| error.to_string())? {
                let domain = existing.domain().unwrap_or("").trim_start_matches('.');
                if domain == "youtube.com" || domain.ends_with(".youtube.com") {
                    self.window.delete_cookie(existing).map_err(|error| error.to_string())?;
                }
            }
            for (name, value) in pairs {
                let cookie = tauri::webview::Cookie::build((name, value))
                    .domain(".youtube.com")
                    .path("/")
                    .secure(true)
                    .build();
                self.window.set_cookie(cookie).map_err(|error| error.to_string())?;
            }
            Ok(())
        })
    }

    fn launch(&self, url: &str, _trigger_url_request: bool) -> BoxFuture<'_, Result<(), String>> {
        let target = url.to_string();
        Box::pin(async move {
            let parsed = Url::parse(&target).map_err(|e| format!("invalid url: {e}"))?;
            self.closed.store(false, Ordering::Release);
            self.page_load.update(&target, false);
            self.window
                .navigate(parsed)
                .map_err(|e| format!("navigate failed: {e}"))
        })
    }

    fn eval_js(&self, script: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
        let expr = script.to_string();
        Box::pin(async move {
            let (tx, rx) = oneshot::channel();
            let sender = Mutex::new(Some(tx));
            let wrapped = format!(
                "(function(){{try{{var value=(function(){{return {expr};}})();\
                 return value==null?null:String(value);}}catch(_error){{return null;}}}})()"
            );
            self.window
                .eval_with_callback(wrapped, move |raw| {
                    if let Some(tx) = sender.lock().ok().and_then(|mut sender| sender.take()) {
                        let _ = tx.send(Self::parse_eval_result(&raw));
                    }
                })
                .map_err(|error| format!("eval failed: {error}"))?;

            match tokio::time::timeout(Duration::from_secs(5), rx).await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err("eval callback dropped".to_string()),
                Err(_) => Err("eval_js timeout".to_string()),
            }
        })
    }

    fn read_cookies(&self) -> BoxFuture<'_, Option<Vec<YtJarCookie>>> {
        Box::pin(async move {
            #[cfg(not(target_os = "macos"))]
            let raw = self
                .window
                .cookies_for_url(Url::parse(LOGIN_URL).ok()?)
                .ok()?;
            #[cfg(target_os = "macos")]
            let raw = self.window.cookies().ok()?;
            let mut out = Vec::with_capacity(raw.len());
            for c in raw {
                if !YtWebLogin::is_music_cookie_domain(c.domain().unwrap_or("")) {
                    continue;
                }
                out.push(YtJarCookie {
                    name: YtWebLogin::norm_name(c.name()),
                    value: YtWebLogin::norm_value(c.value()),
                    domain: YtWebLogin::norm_name(c.domain().unwrap_or("")),
                });
            }
            Some(out)
        })
    }

    fn set_visible(&self, visible: bool) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if cfg!(target_os = "linux") {
                if visible {
                    YtWebviewGuard::show();
                } else {
                    YtWebviewGuard::hide();
                }
            }
            if visible {
                self.window.show().map_err(|e| e.to_string())
            } else {
                self.window.hide().map_err(|e| e.to_string())
            }
        })
    }

    fn bring_to_foreground(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.window.set_focus().map_err(|e| e.to_string()) })
    }

    fn unpark_centered(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.parked.swap(false, Ordering::AcqRel) {
                let _ = self.window.set_size(LogicalSize::new(480.0, 760.0));
                let _ = self.window.center();
                let _ = self.window.set_position(LogicalPosition::new(100.0, 80.0));
                let _ = self.window.center();
            }
            Ok(())
        })
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn current_url(&self) -> Option<String> {
        self.window.url().ok().map(|url| url.to_string())
    }

    fn loaded_url(&self) -> Option<String> {
        self.page_load.loaded_url()
    }

    fn wait_for_page_load(&self, timeout: Duration) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            tokio::time::timeout(timeout, self.page_load.changed.notified())
                .await
                .is_ok()
        })
    }

    fn release_hidden(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            #[cfg(target_os = "linux")]
            {
                let _ = self.set_visible(false).await;
                if let Ok(blank) = Url::parse("about:blank") {
                    let _ = self.window.navigate(blank);
                }
                crate::audio::allocator_tuning::clear_linux_webview_cache(&self.window);
                crate::audio::allocator_tuning::trim_linux_heap_default();
            }
            #[cfg(not(target_os = "linux"))]
            {
                // Destroy the secondary auth WebView2/WKWebView process tree once login
                // or silent cookie refresh finishes so it does not sit idle at ~190 MB.
                self.closed.store(true, Ordering::Release);
                let _ = self.window.destroy();
            }
        })
    }
}

// YtWebLogin Coordinator

/// In-app YouTube Music sign-in and silent cookie rotation coordinator.
pub struct YtWebLogin {
    host: Arc<dyn LoginWebviewHost>,
    cached_window: AsyncMutex<Option<Arc<dyn LoginWebviewSession>>>,
    cached_profile_key: AsyncMutex<Option<String>>,
    profile_key: RwLock<String>,
    last_profile_key: RwLock<Option<String>>,
    inflight: AtomicBool,
    expect_visible: AtomicBool,
    last_failure: RwLock<YtSignInFailure>,
    window_failure: RwLock<YtSignInFailure>,
    last_captured_page_id: RwLock<Option<String>>,
    last_session_metadata: RwLock<Option<YtSessionMetadata>>,
}

impl YtWebLogin {
    pub fn new(host: Arc<dyn LoginWebviewHost>) -> Self {
        Self {
            host,
            cached_window: AsyncMutex::new(None),
            cached_profile_key: AsyncMutex::new(None),
            profile_key: RwLock::new("legacy".to_string()),
            last_profile_key: RwLock::new(None),
            inflight: AtomicBool::new(false),
            expect_visible: AtomicBool::new(false),
            last_failure: RwLock::new(YtSignInFailure::None),
            window_failure: RwLock::new(YtSignInFailure::Unavailable),
            last_captured_page_id: RwLock::new(None),
            last_session_metadata: RwLock::new(None),
        }
    }

    pub fn for_app(app: AppHandle) -> Self {
        Self::new(Arc::new(TauriLoginWebviewHost::new(app)))
    }

    pub fn last_failure(&self) -> YtSignInFailure {
        self.last_failure
            .read()
            .map(|g| *g)
            .unwrap_or(YtSignInFailure::None)
    }

    pub fn last_captured_page_id(&self) -> Option<String> {
        self.last_captured_page_id
            .read()
            .ok()
            .and_then(|g| g.clone())
    }

    pub fn last_profile_key(&self) -> String {
        self.last_profile_key
            .read()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "legacy".to_string())
    }

    pub fn last_session_metadata(&self) -> Option<YtSessionMetadata> {
        self.last_session_metadata.read().ok().and_then(|metadata| metadata.clone())
    }

    pub fn select_profile_key(&self, profile_key: &str) {
        let profile_key = if profile_key.trim().is_empty() {
            "legacy"
        } else {
            profile_key.trim()
        };
        if let Ok(mut selected) = self.profile_key.write() {
            *selected = profile_key.to_string();
        }
    }

    fn begin_new_profile(&self) {
        let key = format!("account-{}", uuid::Uuid::new_v4().simple());
        self.select_profile_key(&key);
        if let Ok(mut last) = self.last_profile_key.write() {
            *last = Some(key);
        }
    }

    fn selected_profile_key(&self) -> String {
        self.profile_key
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "legacy".to_string())
    }

    pub async fn has_cached_window(&self) -> bool {
        self.cached_window.lock().await.is_some()
    }

    fn set_last_failure(&self, failure: YtSignInFailure) {
        if let Ok(mut g) = self.last_failure.write() {
            *g = failure;
        }
    }

    fn set_window_failure(&self, failure: YtSignInFailure) {
        if let Ok(mut g) = self.window_failure.write() {
            *g = failure;
        }
    }

    fn get_window_failure(&self) -> YtSignInFailure {
        self.window_failure
            .read()
            .map(|g| *g)
            .unwrap_or(YtSignInFailure::Unavailable)
    }

    pub async fn sign_in(self: &Arc<Self>) -> Option<String> {
        if self.inflight.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.begin_new_profile();
        let res = self.run().await;
        self.inflight.store(false, Ordering::Release);
        res
    }

    pub async fn sign_in_fresh(self: &Arc<Self>) -> Option<String> {
        self.sign_in().await
    }

    pub async fn sign_out_webview(self: &Arc<Self>) {
        if self.inflight.load(Ordering::Acquire) {
            return;
        }
        let Some(w) = self.ensure_window(false).await else {
            return;
        };
        let _ = w.launch(LOGOUT_URL, false).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        self.hide_window().await;
    }

    pub async fn hide_window(&self) {
        self.expect_visible.store(false, Ordering::Release);
        let guard = self.cached_window.lock().await;
        if let Some(w) = guard.as_ref() {
            let _ = w.set_visible(false).await;
        }
    }

    pub async fn reload_login_page(self: &Arc<Self>) {
        let w = self.cached_window.lock().await.clone();
        if let Some(win) = w {
            let _ = win.launch(SIGN_IN_URL, false).await;
            self.foreground(&win).await;
        }
    }

    pub async fn ensure_window(&self, show: bool) -> Option<Arc<dyn LoginWebviewSession>> {
        let profile_key = self.selected_profile_key();
        {
            let mut guard = self.cached_window.lock().await;
            if let Some(cached) = guard.clone() {
                let cached_key = self.cached_profile_key.lock().await.clone();
                if cached_key.as_deref() == Some(profile_key.as_str()) && !cached.is_closed() {
                    if !show {
                        return Some(cached);
                    }
                    if cached.set_visible(true).await.is_ok() {
                        self.expect_visible.store(true, Ordering::Release);
                        let _ = cached.unpark_centered().await;
                        let _ = cached.bring_to_foreground().await;
                        return Some(cached);
                    }
                }
                let _ = cached.set_visible(false).await;
                cached.release_hidden().await;
                *guard = None;
                *self.cached_profile_key.lock().await = None;
            }
        }

        if !self.host.is_available().await {
            self.set_window_failure(YtSignInFailure::Unavailable);
            return None;
        }

        for attempt in 1..=2 {
            if let Ok(created) = self.host.create_window(show, &profile_key).await {
                let mut guard = self.cached_window.lock().await;
                *guard = Some(Arc::clone(&created));
                *self.cached_profile_key.lock().await = Some(profile_key.clone());
                if show {
                    self.expect_visible.store(true, Ordering::Release);
                }
                return Some(created);
            }
            if attempt == 1 {
                // A fresh profile only for an interactive sign-in: a silent
                // background refresh must never wipe the saved Google login
                // over a transient WebView2 lock.
                if cfg!(target_os = "windows") && show {
                    reset_webview_profile(&format!("auth_{profile_key}"));
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
        }

        self.set_window_failure(YtSignInFailure::StartFailed);
        None
    }

    async fn foreground(self: &Arc<Self>, w: &Arc<dyn LoginWebviewSession>) {
        self.expect_visible.store(true, Ordering::Release);
        if cfg!(target_os = "linux") {
            self.foreground_once(w).await;
            return;
        }
        self.foreground_once(w).await;
        let me = Arc::clone(self);
        let win = Arc::clone(w);
        tokio::spawn(async move {
            for _ in 0..2 {
                tokio::time::sleep(Duration::from_millis(900)).await;
                if !me.expect_visible.load(Ordering::Acquire) {
                    return;
                }
                me.foreground_once(&win).await;
            }
        });
    }

    async fn foreground_once(&self, w: &Arc<dyn LoginWebviewSession>) {
        if !self.expect_visible.load(Ordering::Acquire) {
            return;
        }
        let _ = w.unpark_centered().await;
        let _ = w.set_visible(true).await;
        if !self.expect_visible.load(Ordering::Acquire) {
            return;
        }
        let _ = w.bring_to_foreground().await;
    }

    pub async fn refresh_silently(
        self: &Arc<Self>,
        timeout: Duration,
        allow_create: bool,
        profile_key: &str,
        cookies: &str,
    ) -> Option<String> {
        if self.inflight.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.select_profile_key(profile_key);
        let profile_key = self.selected_profile_key();
        let result = async {
            let existing = self.cached_window.lock().await.clone();
            let cached_key = self.cached_profile_key.lock().await.clone();
            let w = match existing.filter(|_| cached_key.as_deref() == Some(profile_key.as_str())) {
                Some(w) if !w.is_closed() => w,
                _ if allow_create => self.ensure_window(false).await?,
                _ => return None,
            };
            self.expect_visible.store(false, Ordering::Release);
            let _ = w.set_visible(false).await;
            if w.sync_cookies(cookies).await.is_err() {
                w.release_hidden().await;
                return None;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            if w.launch(LOGIN_URL, false).await.is_err() {
                return None;
            }
            let r = tokio::time::timeout(timeout, self.wait_for_login(&w, true))
                .await
                .unwrap_or((None, YtSignInFailure::Timeout));
            w.release_hidden().await;
            #[cfg(not(target_os = "linux"))]
            {
                *self.cached_window.lock().await = None;
                *self.cached_profile_key.lock().await = None;
            }
            r.0
        }
        .await;

        self.expect_visible.store(false, Ordering::Release);
        self.inflight.store(false, Ordering::Release);
        result
    }

    pub async fn wait_for_login_session(
        self: &Arc<Self>,
        webview: &Arc<dyn LoginWebviewSession>,
        timeout: Duration,
    ) -> Option<String> {
        let (header, failure) = tokio::time::timeout(timeout, self.wait_for_login(webview, false))
            .await
            .unwrap_or((None, YtSignInFailure::Timeout));
        let resolved_fail = if header.is_some() {
            YtSignInFailure::None
        } else if failure == YtSignInFailure::None {
            YtSignInFailure::NoSession
        } else {
            failure
        };
        self.set_last_failure(resolved_fail);
        header
    }

    async fn run(self: &Arc<Self>) -> Option<String> {
        self.set_last_failure(YtSignInFailure::None);
        if let Ok(mut metadata) = self.last_session_metadata.write() { *metadata = None; }
        if let Ok(mut g) = self.last_captured_page_id.write() {
            *g = None;
        }
        let Some(w) = self.ensure_window(true).await else {
            self.set_last_failure(self.get_window_failure());
            return None;
        };

        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = w.launch(SIGN_IN_URL, false).await;
        self.foreground(&w).await;

        let (header, failure) =
            tokio::time::timeout(DEFAULT_LOGIN_TIMEOUT, self.wait_for_login(&w, false))
                .await
                .unwrap_or((None, YtSignInFailure::Timeout));

        let resolved_fail = if header.is_some() {
            YtSignInFailure::None
        } else if failure == YtSignInFailure::None {
            YtSignInFailure::NoSession
        } else {
            failure
        };
        self.set_last_failure(resolved_fail);

        self.expect_visible.store(false, Ordering::Release);
        let _ = w.set_visible(false).await;
        if header.is_some() {
            let raw = w.eval_js("JSON.stringify({sessionIndex:Number(ytcfg.get('SESSION_INDEX')),datasyncId:ytcfg.get('DATASYNC_ID')||ytcfg.get('datasyncId')||'',visitorData:ytcfg.get('VISITOR_DATA')||''})")
                .await.ok().flatten();
            let captured = raw.and_then(|raw| serde_json::from_str::<YtSessionMetadata>(&raw).ok())
                .filter(|metadata| !metadata.account_id().is_empty() && !metadata.visitor_data.is_empty());
            if let Ok(mut metadata) = self.last_session_metadata.write() { *metadata = captured; }
            let pid = Self::read_delegated_page_id(&*w).await;
            if let Ok(mut g) = self.last_captured_page_id.write() {
                *g = pid;
            }
        }
        if header.is_none() {
            if let Ok(mut last) = self.last_profile_key.write() {
                *last = None;
            }
        }

        w.release_hidden().await;
        #[cfg(not(target_os = "linux"))]
        {
            *self.cached_window.lock().await = None;
            *self.cached_profile_key.lock().await = None;
        }
        header
    }

    async fn wait_for_login(
        self: &Arc<Self>,
        webview: &Arc<dyn LoginWebviewSession>,
        silent: bool,
    ) -> (Option<String>, YtSignInFailure) {
        let gone = || async {
            if webview.is_closed() {
                return true;
            }
            if silent {
                return false;
            }
            if cfg!(target_os = "linux") && !YtWebviewGuard::is_visible() {
                return true;
            }
            false
        };

        let mut stuck_cycles = 0u32;
        let mut auto_reloads = 0u32;
        let mut blank_cycles = 0u32;
        let mut blank_reloads = 0u32;
        let mut silent_miss_cycles = 0u32;

        while !webview.is_closed() {
            if gone().await {
                return (None, YtSignInFailure::WindowClosed);
            }

            let cookies = webview.read_cookies().await;
            let header = cookies.as_deref().and_then(Self::build_cookie_header);
            let page = match webview.current_url() {
                Some(url) => YtPageState {
                    url: Some(url),
                    signed_in: None,
                },
                None => Self::page_state(&**webview).await,
            };
            let url = page.url.as_deref();

            if gone().await {
                return (None, YtSignInFailure::WindowClosed);
            }

            let is_blank = url.is_some_and(|u| Self::is_blank_url(u) || Self::is_error_url(u));
            if is_blank {
                blank_cycles += 1;
                if blank_cycles >= 2 {
                    blank_cycles = 0;
                    blank_reloads += 1;
                    if blank_reloads > 3 {
                        return (None, YtSignInFailure::BlankPage);
                    }
                    let retry_url = Self::retry_login_url(silent);
                    let _ = webview.launch(retry_url, false).await;
                    let _ = webview
                        .eval_js(&format!("window.location.href = \"{retry_url}\";"))
                        .await;
                    if !silent && !gone().await {
                        self.foreground(webview).await;
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }
            } else {
                blank_cycles = 0;
            }

            let on_google = url.is_none_or(|u| u.contains("google.com"));
            let mut text: Option<String> = None;
            if (header.is_none() || on_google) && !silent {
                text =
                    tokio::time::timeout(Duration::from_millis(250), Self::page_text(&**webview))
                        .await
                        .ok()
                        .flatten();
                if on_google {
                    if let Some(ref t) = text {
                        if Self::is_browser_blocked_page(t) {
                            return (None, YtSignInFailure::BrowserBlocked);
                        }
                    }
                }
                if gone().await {
                    return (None, YtSignInFailure::WindowClosed);
                }
            }

            if let Some(ref h) = header {
                if page.allows_cookie_capture()
                    && Self::is_acceptable_host(webview.loaded_url().as_deref())
                {
                    return (Some(h.clone()), YtSignInFailure::None);
                }
            } else if silent
                && Self::is_acceptable_host(url)
                && Self::is_acceptable_host(webview.loaded_url().as_deref())
            {
                // Silent background refresh landed on music.youtube.com without an active
                // SAPISID session; bail early instead of holding the hidden WebView open.
                silent_miss_cycles += 1;
                if silent_miss_cycles >= 3 {
                    return (None, YtSignInFailure::NoSession);
                }
            } else {
                silent_miss_cycles = 0;
            }

            let stuck = text
                .as_deref()
                .is_some_and(Self::is_passkey_verification_stall);
            if webview.is_closed() {
                return (None, YtSignInFailure::WindowClosed);
            }
            if stuck {
                stuck_cycles += 1;
                if stuck_cycles >= 5 && auto_reloads < 2 {
                    auto_reloads += 1;
                    stuck_cycles = 0;
                    let _ = webview.launch(Self::retry_login_url(silent), false).await;
                    self.foreground(webview).await;
                    tokio::time::sleep(Duration::from_secs(8)).await;
                    continue;
                }
            } else {
                stuck_cycles = 0;
            }

            let started = Instant::now();
            while started.elapsed() < POLL_INTERVAL {
                if webview.is_closed() {
                    return (None, YtSignInFailure::WindowClosed);
                }
                if webview.wait_for_page_load(Duration::from_millis(250)).await {
                    break;
                }
            }
        }

        (None, YtSignInFailure::WindowClosed)
    }

    pub async fn read_delegated_page_id(webview: &dyn LoginWebviewSession) -> Option<String> {
        let raw = tokio::time::timeout(
            Duration::from_secs(8),
            webview.eval_js(
                "window.ytcfg ? String(window.ytcfg.data_.DELEGATED_SESSION_ID ?? \"\") : \"\"",
            ),
        )
        .await
        .ok()?
        .ok()??;
        Self::parse_delegated_page_id(&raw)
    }

    pub fn parse_delegated_page_id(raw: &str) -> Option<String> {
        static RE_PAGE_ID: OnceLock<Regex> = OnceLock::new();
        let unquoted = Self::unquote(raw);
        let v = unquoted.trim();
        if v.is_empty() || v == "null" || v == "undefined" {
            return None;
        }
        let re = RE_PAGE_ID.get_or_init(|| Regex::new(r"^\d{15,25}$").unwrap());
        if re.is_match(v) {
            Some(v.to_string())
        } else {
            None
        }
    }

    async fn page_text(webview: &dyn LoginWebviewSession) -> Option<String> {
        let raw = tokio::time::timeout(
            Duration::from_secs(4),
            webview.eval_js("document.body ? document.body.innerText.slice(0, 1200) : \"\""),
        )
        .await
        .ok()?
        .ok()??;
        Some(Self::unquote(&raw))
    }

    async fn page_state(webview: &dyn LoginWebviewSession) -> YtPageState {
        let res = tokio::time::timeout(
            Duration::from_secs(4),
            webview.eval_js(
                "(function(){var config=window.ytcfg;\
                 var loggedIn=config && typeof config.get===\"function\"\
                 ?config.get(\"LOGGED_IN\"):config && config.data_ && config.data_.LOGGED_IN;\
                 var flag=loggedIn===true || loggedIn===\"true\"?\"1\"\
                 :loggedIn===false || loggedIn===\"false\"?\"0\":\"\";\
                 return flag+\"|\"+window.location.href;})()",
            ),
        )
        .await;
        let mut page = match res {
            Ok(Ok(Some(raw))) => Self::parse_page_state(&raw),
            _ => YtPageState {
                url: None,
                signed_in: None,
            },
        };
        if let Some(url) = webview.current_url() {
            if page.url.as_deref() != Some(url.as_str()) {
                page.signed_in = None;
            }
            page.url = Some(url);
        }
        page
    }

    pub fn parse_page_state(raw: &str) -> YtPageState {
        let v = Self::unquote(raw);
        if v.is_empty() {
            return YtPageState {
                url: None,
                signed_in: None,
            };
        }
        let (flag, url) = match v.find('|') {
            Some(bar) => (v[..bar].trim(), v[bar + 1..].trim()),
            None => ("", v.trim()),
        };
        let signed_in = match flag {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        YtPageState {
            url: if url.is_empty() {
                None
            } else {
                Some(url.to_string())
            },
            signed_in,
        }
    }

    pub fn unquote(raw: &str) -> String {
        let v = raw.trim();
        if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            v[1..v.len() - 1].to_string()
        } else {
            v.to_string()
        }
    }

    pub fn is_passkey_verification_stall(page_text: &str) -> bool {
        let t = page_text.to_lowercase();
        t.contains("verifying") && t.contains("passkey")
    }

    pub fn is_browser_blocked_page(page_text: &str) -> bool {
        let t = page_text.to_lowercase();
        t.contains("may not be secure")
            || t.contains("disallowed_useragent")
            || t.contains("this browser or app")
            || t.contains("try using a different browser")
            || t.contains("couldn't sign you in")
            || t.contains("couldn’t sign you in")
    }

    pub fn is_blank_url(url: &str) -> bool {
        let u = url.trim().to_lowercase();
        u.is_empty() || u == "about:blank" || u.starts_with("data:,")
    }

    fn retry_login_url(silent: bool) -> &'static str {
        if silent {
            LOGIN_URL
        } else {
            SIGN_IN_URL
        }
    }

    pub fn is_error_url(url: &str) -> bool {
        let u = url.trim().to_lowercase();
        u.starts_with("chrome-error:")
            || u.starts_with("edge-error:")
            || u.starts_with("webkit-error")
            || u.contains("chromewebdata")
    }

    pub fn is_acceptable_host(url: Option<&str>) -> bool {
        let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        Url::parse(u).ok().is_some_and(|parsed| {
            parsed.scheme() == "https" && parsed.host_str() == Some("music.youtube.com")
        })
    }

    fn is_music_cookie_domain(domain: &str) -> bool {
        let domain = Self::norm_name(domain).to_ascii_lowercase();
        let domain = domain.trim_start_matches('.');
        !domain.is_empty()
            && (domain == "music.youtube.com"
                || "music.youtube.com".ends_with(&format!(".{domain}")))
    }

    pub fn missing_marker_names<'a, I>(names: I) -> Vec<&'static str>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let set: HashSet<String> = names.into_iter().map(Self::norm_name).collect();
        let mut out = Vec::new();
        if !SAPISID_NAMES.iter().any(|n| set.contains(*n)) {
            out.push("SAPISID or __Secure-3PAPISID");
        }
        out
    }

    fn domain_rank(domain: &str) -> i32 {
        let d = domain.trim().to_lowercase();
        let bare = d.strip_prefix('.').unwrap_or(&d);
        if bare.is_empty() {
            return 4;
        }
        if bare == "youtube.com" {
            return 0;
        }
        if bare.ends_with(".youtube.com") {
            return 1;
        }
        if bare == "google.com" {
            return 2;
        }
        if bare.ends_with(".google.com") {
            return 3;
        }
        -1
    }

    /// Builds a deterministic Cookie header from `cookies`, preferring
    /// YouTube-scoped duplicates over `.google.com` duplicates, or returns
    /// `None` if YouTube-scoped markers are incomplete.
    pub fn build_cookie_header(cookies: &[YtJarCookie]) -> Option<String> {
        let mut best: BTreeMap<String, (i32, String)> = BTreeMap::new();
        let mut has_youtube_scoped = false;

        for c in cookies {
            let name = Self::norm_name(&c.name);
            let value = Self::norm_value(&c.value);
            if name.is_empty() || value.is_empty() {
                continue;
            }
            if !Self::is_music_cookie_domain(&c.domain) {
                continue;
            }
            let rank = Self::domain_rank(&c.domain);
            if rank < 0 {
                continue;
            }
            if rank <= 1 {
                has_youtube_scoped = true;
            }
            match best.get(&name) {
                Some((prev_rank, _)) if *prev_rank <= rank => {}
                _ => {
                    best.insert(name, (rank, value));
                }
            }
        }

        if best.is_empty() || !has_youtube_scoped {
            return None;
        }
        if !Self::missing_marker_names(best.keys().map(String::as_str)).is_empty() {
            return None;
        }
        Some(
            best.into_iter()
                .map(|(n, (_, v))| format!("{n}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    pub fn norm_name(raw: &str) -> String {
        let mut s = raw.trim_end_matches('\0').trim();
        while let Some(stripped) = s.strip_suffix('=') {
            s = stripped;
        }
        s.to_string()
    }

    pub fn norm_value(raw: &str) -> String {
        raw.trim_end_matches('\0').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_login_store_is_stable_and_isolates_profile_keys() {
        assert_eq!(
            mac_login_store_identifier("account-one"),
            mac_login_store_identifier(&String::from("account-one"))
        );
        assert_ne!(
            mac_login_store_identifier("account-one"),
            mac_login_store_identifier("account-two")
        );
        assert_ne!(
            mac_login_store_identifier("legacy"),
            mac_login_store_identifier("account-one")
        );
    }

    struct TestLoginHost;

    impl LoginWebviewHost for TestLoginHost {
        fn is_available(&self) -> BoxFuture<'_, bool> {
            Box::pin(async { false })
        }

        fn create_window(
            &self,
            _show: bool,
            _profile_key: &str,
        ) -> BoxFuture<'_, Result<Arc<dyn LoginWebviewSession>, String>> {
            Box::pin(async { Err("no native window in tests".to_string()) })
        }
    }

    struct TestLoginSession {
        page_result: Result<Option<String>, String>,
        url: String,
        cookies: Vec<YtJarCookie>,
        page_load: Option<Arc<LoginPageLoad>>,
        script_evaluated: AtomicBool,
    }

    impl LoginWebviewSession for TestLoginSession {
        fn launch(
            &self,
            _url: &str,
            _trigger_url_request: bool,
        ) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn eval_js(&self, _script: &str) -> BoxFuture<'_, Result<Option<String>, String>> {
            Box::pin(async {
                self.script_evaluated.store(true, Ordering::Release);
                self.page_result.clone()
            })
        }

        fn read_cookies(&self) -> BoxFuture<'_, Option<Vec<YtJarCookie>>> {
            Box::pin(async { Some(self.cookies.clone()) })
        }

        fn set_visible(&self, _visible: bool) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn bring_to_foreground(&self) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn unpark_centered(&self) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn is_closed(&self) -> bool {
            false
        }

        fn current_url(&self) -> Option<String> {
            Some(self.url.clone())
        }

        fn loaded_url(&self) -> Option<String> {
            match &self.page_load {
                Some(page_load) => page_load.loaded_url(),
                None => self.current_url(),
            }
        }

        fn wait_for_page_load(&self, timeout: Duration) -> BoxFuture<'_, bool> {
            Box::pin(async move {
                match &self.page_load {
                    Some(page_load) => tokio::time::timeout(timeout, page_load.changed.notified())
                        .await
                        .is_ok(),
                    None => {
                        tokio::time::sleep(timeout).await;
                        false
                    }
                }
            })
        }
    }

    fn signed_in_cookies() -> Vec<YtJarCookie> {
        vec![
            YtJarCookie {
                name: "SAPISID".to_string(),
                value: "test-sapisid".to_string(),
                domain: ".youtube.com".to_string(),
            },
            YtJarCookie {
                name: "SID".to_string(),
                value: "test-sid".to_string(),
                domain: ".youtube.com".to_string(),
            },
        ]
    }

    #[tokio::test]
    async fn auto_captures_cookies_when_script_callback_is_unavailable() {
        let login = Arc::new(YtWebLogin::new(Arc::new(TestLoginHost)));
        let session = Arc::new(TestLoginSession {
            page_result: Err("script callback unavailable".to_string()),
            url: LOGIN_URL.to_string(),
            cookies: signed_in_cookies(),
            page_load: None,
            script_evaluated: AtomicBool::new(false),
        });
        let webview: Arc<dyn LoginWebviewSession> = session.clone();

        let captured = login
            .wait_for_login_session(&webview, Duration::from_secs(1))
            .await;

        assert_eq!(
            captured.as_deref(),
            Some("SAPISID=test-sapisid; SID=test-sid")
        );
        assert_eq!(login.last_failure(), YtSignInFailure::None);
        assert!(!session.script_evaluated.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn page_finished_wakes_cookie_capture_without_waiting_for_poll_interval() {
        let login = Arc::new(YtWebLogin::new(Arc::new(TestLoginHost)));
        let page_load = Arc::new(LoginPageLoad::default());
        page_load.update(LOGIN_URL, false);
        let session = Arc::new(TestLoginSession {
            page_result: Err("page scripts must not be required".to_string()),
            url: LOGIN_URL.to_string(),
            cookies: signed_in_cookies()[..1].to_vec(),
            page_load: Some(Arc::clone(&page_load)),
            script_evaluated: AtomicBool::new(false),
        });
        let webview: Arc<dyn LoginWebviewSession> = session.clone();
        let finish_page = async {
            tokio::task::yield_now().await;
            page_load.update(LOGIN_URL, true);
        };

        let (captured, ()) = tokio::join!(
            login.wait_for_login_session(&webview, Duration::from_secs(1)),
            finish_page,
        );

        assert_eq!(captured.as_deref(), Some("SAPISID=test-sapisid"));
        assert!(!session.script_evaluated.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn page_load_notification_survives_until_capture_starts_waiting() {
        let page_load = LoginPageLoad::default();
        page_load.update(LOGIN_URL, true);

        assert_eq!(page_load.loaded_url().as_deref(), Some(LOGIN_URL));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), page_load.changed.notified())
                .await
                .is_ok()
        );

        page_load.update(SIGN_IN_URL, false);
        assert_eq!(page_load.loaded_url(), None);
    }

    #[tokio::test]
    async fn page_state_uses_native_url_after_navigation() {
        let session = TestLoginSession {
            page_result: Ok(Some("1|https://music.youtube.com/".to_string())),
            url: "https://accounts.google.com/".to_string(),
            cookies: signed_in_cookies(),
            page_load: None,
            script_evaluated: AtomicBool::new(false),
        };

        let page = YtWebLogin::page_state(&session).await;

        assert_eq!(page.url.as_deref(), Some("https://accounts.google.com/"));
        assert!(!page.allows_cookie_capture());
    }

    #[tokio::test]
    async fn page_state_preserves_explicit_signed_out_status() {
        let session = TestLoginSession {
            page_result: Ok(Some(format!("0|{LOGIN_URL}"))),
            url: LOGIN_URL.to_string(),
            cookies: signed_in_cookies(),
            page_load: None,
            script_evaluated: AtomicBool::new(false),
        };

        let page = YtWebLogin::page_state(&session).await;

        assert_eq!(page.signed_in, Some(false));
        assert!(!page.allows_cookie_capture());
    }

    #[test]
    fn native_eval_result_decodes_json_strings_and_null() {
        let expected = "line one\n\"quoted\" and \\ slash";
        let raw = serde_json::to_string(expected).expect("JSON string");
        assert_eq!(
            TauriLoginWebviewSession::parse_eval_result(&raw).expect("decoded string"),
            Some(expected.to_string())
        );
        assert_eq!(
            TauriLoginWebviewSession::parse_eval_result("null"),
            Ok(None)
        );
        assert_eq!(
            TauriLoginWebviewSession::parse_eval_result("\"\""),
            Ok(Some(String::new()))
        );
        assert!(TauriLoginWebviewSession::parse_eval_result("not JSON").is_err());
        assert!(
            TauriLoginWebviewSession::parse_eval_result("{\"value\":\"unsolicited\"}").is_err()
        );
        assert!(TauriLoginWebviewSession::parse_eval_result(&format!(
            "\"{}\"",
            "x".repeat(262_144)
        ))
        .is_err());
    }

    #[test]
    fn build_cookie_header_accepts_session_without_optional_login_info() {
        assert_eq!(
            YtWebLogin::build_cookie_header(&signed_in_cookies()).as_deref(),
            Some("SAPISID=test-sapisid; SID=test-sid")
        );
        assert_eq!(
            YtWebLogin::build_cookie_header(&signed_in_cookies()[..1]).as_deref(),
            Some("SAPISID=test-sapisid")
        );
        assert!(YtWebLogin::build_cookie_header(&signed_in_cookies()[1..]).is_none());
    }

    #[test]
    fn build_cookie_header_prefers_youtube_scope_and_strips_nuls() {
        let cookies = vec![
            YtJarCookie {
                name: "SAPISID\0".to_string(),
                value: "google_sapi".to_string(),
                domain: "accounts.google.com".to_string(),
            },
            YtJarCookie {
                name: "SAPISID\0".to_string(),
                value: "yt_sapi".to_string(),
                domain: ".youtube.com".to_string(),
            },
            YtJarCookie {
                name: "__Secure-3PSID".to_string(),
                value: "psid3\0".to_string(),
                domain: ".youtube.com".to_string(),
            },
            YtJarCookie {
                name: "LOGIN_INFO".to_string(),
                value: "li=val==".to_string(),
                domain: ".youtube.com".to_string(),
            },
            YtJarCookie {
                name: "UNRELATED".to_string(),
                value: "drop".to_string(),
                domain: ".youtube.com".to_string(),
            },
        ];

        let header = YtWebLogin::build_cookie_header(&cookies).expect("complete session");
        assert_eq!(
            header,
            "LOGIN_INFO=li=val==; SAPISID=yt_sapi; UNRELATED=drop; __Secure-3PSID=psid3"
        );
    }

    #[test]
    fn build_cookie_header_rejects_google_only_or_missing_markers() {
        let mut google_only = vec![
            YtJarCookie {
                name: "SAPISID".to_string(),
                value: "a".to_string(),
                domain: "accounts.google.com".to_string(),
            },
            YtJarCookie {
                name: "SID".to_string(),
                value: "b".to_string(),
                domain: ".google.com".to_string(),
            },
            YtJarCookie {
                name: "LOGIN_INFO".to_string(),
                value: "c".to_string(),
                domain: ".google.com".to_string(),
            },
        ];
        assert!(YtWebLogin::build_cookie_header(&google_only).is_none());
        google_only.push(YtJarCookie {
            name: "PREF".to_string(),
            value: "unrelated-preference".to_string(),
            domain: ".youtube.com".to_string(),
        });
        assert!(YtWebLogin::build_cookie_header(&google_only).is_none());

        let missing = YtWebLogin::missing_marker_names(["SID"]);
        assert_eq!(missing, ["SAPISID or __Secure-3PAPISID"]);
    }

    #[test]
    fn page_checks_and_delegated_id_match_expected_rules() {
        assert!(YtWebLogin::is_passkey_verification_stall(
            "Verifying that it's you with a passkey..."
        ));
        assert!(YtWebLogin::is_browser_blocked_page(
            "This browser or app may not be secure."
        ));
        assert!(YtWebLogin::is_blank_url("about:blank"));
        assert!(YtWebLogin::is_error_url("chrome-error://chromewebdata/"));
        assert!(YtWebLogin::is_acceptable_host(Some(
            "https://music.youtube.com/"
        )));
        assert!(!YtWebLogin::is_acceptable_host(Some(
            "https://accounts.google.com/"
        )));
        assert_eq!(
            YtWebLogin::parse_delegated_page_id("\"108456789012345678901\""),
            Some("108456789012345678901".to_string())
        );
        assert_eq!(YtWebLogin::parse_delegated_page_id("\"null\""), None);
    }

    #[test]
    fn cookie_capture_accepts_unknown_config_but_rejects_signed_out_or_wrong_host() {
        for raw in [
            "",
            "1|",
            "0|https://music.youtube.com/",
            "1|https://accounts.google.com/",
            "1|https://www.youtube.com/accounts/SetSID",
            "1|http://music.youtube.com/",
            "1|https://music.youtube.com.example.test/",
            "1|about:blank",
        ] {
            assert!(
                !YtWebLogin::parse_page_state(raw).allows_cookie_capture(),
                "{raw}"
            );
        }
        for raw in [
            "https://music.youtube.com/",
            "|https://music.youtube.com/",
            "1|https://music.youtube.com/",
        ] {
            assert!(
                YtWebLogin::parse_page_state(raw).allows_cookie_capture(),
                "{raw}"
            );
        }
    }

    #[test]
    fn interactive_and_silent_login_retries_use_their_respective_urls() {
        assert_eq!(YtWebLogin::retry_login_url(false), SIGN_IN_URL);
        assert_eq!(YtWebLogin::retry_login_url(true), LOGIN_URL);
    }
}

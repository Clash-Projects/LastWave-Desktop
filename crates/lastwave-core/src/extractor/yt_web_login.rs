//! Minimal YouTube auth/cookie interface for `lastwave-core`.
//! Replaces the 1,460-line Tauri WebView login window.

use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const SILENT_REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

pub struct YtWebLogin;

impl YtWebLogin {
    pub async fn has_cached_window(&self) -> bool {
        false
    }

    pub async fn refresh_silently(
        &self,
        _timeout: Duration,
        _allow_create: bool,
        _profile: &str,
        _cookies: &str,
    ) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WebLoginCookieResult {
    pub cookie_header: String,
    pub sapisid: Option<String>,
}

pub async fn open_yt_web_login() -> Result<WebLoginCookieResult, String> {
    Err("WebView login is disabled in GPUI; use cookie import or OAuth.".to_string())
}

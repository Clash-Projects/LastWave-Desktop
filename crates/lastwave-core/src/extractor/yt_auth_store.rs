use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::storage::secure_store::SecureStore;

/// Persisted YouTube session bundle for instant headless boot.
///
/// Eliminates the need to spawn a WebView on startup when valid session
/// credentials are cached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtSessionBundle {
    #[serde(default)]
    pub cookies: String,
    #[serde(default)]
    pub visitor_data: String,
    #[serde(default)]
    pub data_sync_id: String,
    #[serde(default = "default_account_type")]
    pub account_type: String,
}

fn default_account_type() -> String {
    "guest".to_string()
}

impl Default for YtSessionBundle {
    fn default() -> Self {
        Self {
            cookies: String::new(),
            visitor_data: String::new(),
            data_sync_id: String::new(),
            account_type: default_account_type(),
        }
    }
}

impl YtSessionBundle {
    /// Returns `true` if cookies contain a `SAPISID` entry.
    pub fn is_signed_in(&self) -> bool {
        !self.cookies.is_empty() && self.cookies.contains("SAPISID")
    }

    /// Returns `true` when `account_type == "premium"`.
    pub fn is_premium(&self) -> bool {
        self.account_type == "premium"
    }
}

/// Disk persistence manager for [`YtSessionBundle`] backed by [`SecureStore`].
pub struct YtAuthStore {
    secure_store: Arc<SecureStore>,
    cached: Mutex<YtSessionBundle>,
}

impl YtAuthStore {
    pub const SESSION_KEY: &'static str = "yt_session_bundle";

    pub fn new(secure_store: Arc<SecureStore>) -> Self {
        Self {
            secure_store,
            cached: Mutex::new(YtSessionBundle::default()),
        }
    }

    /// Returns the currently cached [`YtSessionBundle`] in memory.
    pub fn current(&self) -> YtSessionBundle {
        self.cached
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Loads the persisted session bundle from [`SecureStore`] into memory.
    pub fn load(&self) -> YtSessionBundle {
        let mut loaded = self
            .secure_store
            .read(Self::SESSION_KEY)
            .filter(|raw| !raw.is_empty())
            .and_then(|raw| serde_json::from_str::<YtSessionBundle>(&raw).ok())
            .unwrap_or_default();

        if !loaded.cookies.is_empty() && self.secure_store.read_yt_cookies().is_none() {
            self.secure_store.write_yt_cookies(Some(&loaded.cookies));
        }
        if loaded.cookies.is_empty() {
            loaded.cookies = self
                .secure_store
                .read_yt_active()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .and_then(|pointer| {
                    pointer
                        .get("accountId")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .and_then(|account_id| {
                    self.secure_store
                        .read(&crate::commands::extractor::yt_profile_cookie_key(
                            &account_id,
                        ))
                })
                .or_else(|| self.secure_store.read_yt_cookies())
                .unwrap_or_default();
        }

        if let Ok(mut guard) = self.cached.lock() {
            *guard = loaded.clone();
        }
        loaded
    }

    /// Persists `bundle` to [`SecureStore`] and updates the in-memory cache.
    pub fn save(&self, bundle: YtSessionBundle) {
        if let Ok(mut guard) = self.cached.lock() {
            *guard = bundle.clone();
        }
        let mut persisted = bundle.clone();
        persisted.cookies.clear();
        if let Ok(json_str) = serde_json::to_string(&persisted) {
            self.secure_store.write(Self::SESSION_KEY, Some(&json_str));
        }
    }

    /// Updates cookies and persists the bundle.
    pub fn update_cookies(&self, cookies: String) {
        let mut next = self.current();
        next.cookies = cookies;
        self.save(next);
    }

    /// Updates `visitor_data` and persists the bundle.
    pub fn update_visitor_data(&self, visitor_data: String) {
        let mut next = self.current();
        next.visitor_data = visitor_data;
        self.save(next);
    }

    /// Clears the stored session bundle on sign out.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.cached.lock() {
            *guard = YtSessionBundle::default();
        }
        self.secure_store.delete(Self::SESSION_KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_roundtrip_checks() {
        let store = Arc::new(SecureStore::in_memory());
        let auth = YtAuthStore::new(store);
        assert_eq!(auth.current(), YtSessionBundle::default());

        let bundle = YtSessionBundle {
            cookies: "SID=1; SAPISID=abc".to_string(),
            visitor_data: "Cgt...".to_string(),
            data_sync_id: "sync".to_string(),
            account_type: "premium".to_string(),
        };
        assert!(bundle.is_signed_in());
        assert!(bundle.is_premium());

        auth.secure_store.write_yt_cookies(Some(&bundle.cookies));
        auth.save(bundle.clone());
        let auth2 = YtAuthStore::new(Arc::clone(&auth.secure_store));
        assert_eq!(auth2.load(), bundle);

        auth.clear();
        auth.secure_store.write_yt_cookies(None);
        assert_eq!(auth2.load(), YtSessionBundle::default());
    }
}

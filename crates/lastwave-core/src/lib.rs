pub use firebird_models as models;
pub mod audio;
pub mod companion;
#[cfg(windows)]
pub mod companion_firewall;
mod companion_library;
pub mod extractor;
pub mod integrations;
pub mod plugins;
pub mod state;
pub mod storage;

/// `SecureStore`-backed compatibility helpers for `crate::commands::extractor` profile persistence.
pub mod commands {
    pub mod extractor {
        pub use crate::extractor::innertube_api::YtProfile;
        use std::sync::Mutex;

        pub static YT_PROFILE_LOCK: Mutex<()> = Mutex::new(());

        pub fn yt_profile_cookie_key(account_id: &str) -> String {
            let safe_id: String = account_id
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
                .collect();
            format!("lastwave.yt_profile_cookie.{safe_id}")
        }

        pub fn load_yt_profiles(
            secure: &crate::storage::secure_store::SecureStore,
        ) -> Vec<YtProfile> {
            let raw = secure.read_yt_profiles().unwrap_or_default();
            if raw.is_empty() {
                return Vec::new();
            }
            let mut profiles = YtProfile::list_from_json(&raw);
            let mut migrated = false;
            for profile in &mut profiles {
                if profile.account_id.is_empty() {
                    profile.account_id = format!("account-{}", uuid::Uuid::new_v4().simple());
                    migrated = true;
                }
                let cookie_key = yt_profile_cookie_key(&profile.account_id);
                if profile.cookies.is_empty() {
                    profile.cookies = secure.read(&cookie_key).unwrap_or_default();
                } else {
                    secure.write(&cookie_key, Some(&profile.cookies));
                    migrated = true;
                }
            }
            if migrated
                && profiles.iter().all(|profile| {
                    secure.is_persisted(
                        &yt_profile_cookie_key(&profile.account_id),
                        &profile.cookies,
                    )
                })
            {
                secure.write_yt_profiles(Some(&YtProfile::list_to_json(&profiles)));
            }
            profiles
        }

        pub fn save_yt_profiles(
            secure: &crate::storage::secure_store::SecureStore,
            profiles: &mut [YtProfile],
        ) -> bool {
            let mut durable = true;
            for profile in profiles.iter_mut() {
                if profile.account_id.is_empty() {
                    profile.account_id = format!("account-{}", uuid::Uuid::new_v4().simple());
                }
                let cookie_key = yt_profile_cookie_key(&profile.account_id);
                if !profile.cookies.is_empty() {
                    secure.write(&cookie_key, Some(&profile.cookies));
                    durable &= secure.is_persisted(&cookie_key, &profile.cookies);
                } else {
                    profile.cookies = secure.read(&cookie_key).unwrap_or_default();
                }
            }
            let roster = YtProfile::list_to_json(profiles);
            if durable {
                secure.write_yt_profiles(Some(&roster));
            } else {
                secure.write_session_only(crate::storage::secure_store::YT_PROFILES, &roster);
            }
            durable && secure.is_persisted(crate::storage::secure_store::YT_PROFILES, &roster)
        }
    }
}

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Events emitted by `lastwave-core` to any frontend (GPUI, CLI, tests).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CoreEvent {
    PlayerStateChanged(serde_json::Value),
    QueueUpdated(serde_json::Value),
    LyricsResolved {
        track_id: String,
        payload: serde_json::Value,
    },
    DownloadProgress {
        id: String,
        progress: f32,
        status: String,
    },
    AuthStateChanged(bool),
    Toast {
        level: String,
        message: String,
    },
    PluginEvent {
        plugin_id: String,
        payload: serde_json::Value,
    },
}

/// Broadcast event bus replacing `tauri::AppHandle::emit`.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<CoreEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn emit(&self, event: CoreEvent) {
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(256)
    }
}

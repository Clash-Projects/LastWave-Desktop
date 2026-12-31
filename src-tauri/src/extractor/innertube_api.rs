use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::get;
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use chrono::{DateTime, NaiveDateTime, Utc};
use futures_util::stream::{self, StreamExt};
use rand::Rng;
use regex::Regex;
use reqwest::header::{COOKIE, ORIGIN, REFERER, USER_AGENT};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex as AsyncMutex};
use url::Url;

use crate::audio::play_diag::PlayDiag;
use crate::integrations::podcasts::podcast_parser::PodcastParser;
use crate::models::match_vocab::MatchVocab;
use crate::models::podcast_models::{
    PodcastEpisode, PodcastEpisodePage, PodcastShelf, PodcastShowPage,
};
use crate::models::stream_models::{MusicVideoStream, ResolvedStream};
use crate::storage::app_database::AppDatabase;
use crate::storage::diagnostics_log::DiagnosticsLog;
use crate::storage::secure_store::SecureStore;

use super::album_match::{
    AlbumCandidate, AlbumLookupApi, BoxFuture as AlbumBoxFuture, SongAlbumCandidate,
};
use super::auth_crypto::AuthCrypto;
use super::http_client::HttpClientFactory;
use super::potoken_engine::{PoTokenEngine, PoTokenResult};
use super::signature_decipher::{PlayerScript, SignatureDecipher};
use super::yt_auth_store::YtAuthStore;

// Constants & Stream Logging

pub const MUSIC_API: &str = "https://music.youtube.com/youtubei/v1";
pub const YOUTUBE_API: &str = "https://www.youtube.com/youtubei/v1";
pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";

/// Google's short-lived session cookies: adopted on rotation even when the
/// saved jar doesn't have them yet.
const ROTATION_COOKIE_NAMES: [&str; 5] = [
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "SIDCC",
];

/// The rotation token in a `RotateCookiesPage` response.
fn rotate_cookies_token(html: &str) -> Option<String> {
    static CALL_ARG: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\(\s*'(\d{6,})'\s*,").unwrap());
    static QUOTED: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#""(\d{10,})""#).unwrap());
    CALL_ARG
        .captures(html)
        .or_else(|| QUOTED.captures(html))
        .map(|c| c[1].to_string())
}
pub const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
pub const WEB_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";

pub const FALLBACK_WEB_KEY: &str = "AIzaSyC9XL3ZjWddXya6X74dJoCTL-WEYFDNX30";
pub const FALLBACK_WEB_VERSION: &str = "1.20260707.12.00";

pub const LIBRARY_PLAYLISTS_BROWSE_ID: &str = "FEmusic_liked_playlists";
pub const HISTORY_BROWSE_ID: &str = "FEmusic_history";
pub const LIKED_BROWSE_ID: &str = "VLLM";
pub const HOME_BROWSE_ID: &str = "FEmusic_home";
pub const NEW_RELEASES_BROWSE_ID: &str = "FEmusic_new_releases";
pub const CHARTS_BROWSE_ID: &str = "FEmusic_charts";
pub const PODCASTS_BROWSE_ID: &str = "FEmusic_podcasts";

pub const LIKE_ENDPOINT: &str = "like/like";
pub const REMOVE_LIKE_ENDPOINT: &str = "like/removelike";

pub const SONGS_SEARCH_FILTER: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
pub const VIDEOS_SEARCH_FILTER: &str = "EgWKAQIQAWoKEAkQBRAKEAMQBA==";
pub const ARTIST_SEARCH_FILTER: &str = "EgWKAQIgAWoKEAkQBRAKEAMQBA==";
pub const ALBUM_SEARCH_FILTER: &str = "EgWKAQIYAWoKEAkQBRAKEAMQBA==";
pub const PLAYLIST_SEARCH_FILTER: &str = "Eg-KAQwIABAAGAAgACgB";

const MAX_CONTINUATION_PAGES: usize = 600;
const MAX_PLAYER_REQUEST_ATTEMPTS: usize = 1;
const CLIENT_COOLDOWN_MS: i64 = 60_000;
const MAX_STREAM_CACHE_ENTRIES: usize = 256;
const STREAM_TTL_MS: i64 = 4 * 60 * 60 * 1000;
const MAX_MATCH_CACHE_ENTRIES: usize = 1024;
const MAX_LAST_RESOLVED_ENTRIES: usize = 256;
const URL_EXPIRY_MARGIN_MS: i64 = 2 * 60 * 1000;
const UNKNOWN_EXPIRY_TTL_MS: i64 = 5 * 60 * 1000;
const PREFETCH_DEADLINE_SECS: u64 = 120;
const FAST_PREFERRED_CLIENT: &str = "VISIONOS";
const MAX_STREAM_CLIENTS: usize = 3;
const FAST_CLIENT_TIMEOUT: Duration = Duration::from_secs(8);

const MATCH_NOISE_WORDS: &[&str] = &[
    "official",
    "audio",
    "video",
    "visualizer",
    "lyrics",
    "lyric",
    "hd",
    "hq",
    "4k",
    "track",
    "music",
];

const CONFIRMED_UNAVAILABLE_REASONS: &[&str] = &[
    "video has been removed",
    "video has been deleted",
    "video was removed",
    "video was deleted",
    "this video is private",
    "this is a private video",
    "not available in your country",
    "blocked in your country",
    "copyright claim",
];

fn log_stream(
    stage: &str,
    video_id: &str,
    client: &str,
    itag: i64,
    mime: &str,
    expiry: &str,
    retry: i32,
    http: u16,
    detail: &str,
) {
    let d: String = detail.chars().take(80).collect();
    let line = format!(
        "stream stage={stage} videoId={video_id} client={client} \
         itag={itag} mime={mime} expiry={expiry} retry={retry} http={http} {d}"
    );
    DiagnosticsLog::detail(&line);
}

// Errors

#[derive(Debug, Error)]
pub enum InnerTubeError {
    #[error("signedOut: Sign in to YouTube Music again")]
    SignedOut,

    #[error("unexpectedResponse: YouTube returned an unrecognized response; retry later")]
    UnexpectedResponse,
    #[error("InnerTube HTTP {0}")]
    Http(u16),

    #[error("ConfirmedUnplayable: {0}")]
    ConfirmedUnplayable(String),

    #[error("{0}")]
    NoReliableMatch(String),

    #[error("Invalid cookie input: {0}")]
    InvalidFormat(String),

    #[error("Invalid state: {0}")]
    InvalidState(String),

    #[error("Transport error: {0}")]
    Transport(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInObservation {
    SignedIn,
    SignedOut,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtSessionMetadata {
    pub session_index: u32,
    pub datasync_id: String,
    pub visitor_data: String,
}

impl YtSessionMetadata {
    pub fn account_id(&self) -> String {
        use sha2::Digest;
        let owner = self
            .datasync_id
            .split("||")
            .filter(|part| !part.is_empty())
            .last()
            .unwrap_or_default();
        if owner.is_empty() {
            return String::new();
        }
        format!("account-{:x}", sha2::Sha256::digest(owner.as_bytes()))
    }
}

// Public Models

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeMusicTrack {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub duration_seconds: i64,
    #[serde(default)]
    pub album_browse_id: String,
    #[serde(default)]
    pub is_explicit: bool,
    /// As YouTube Music words it for the app language, e.g. "227M plays". Empty when not shown.
    #[serde(default)]
    pub play_count: String,
}

#[derive(Debug, Clone)]
struct MusicVideoCandidate {
    track: YouTubeMusicTrack,
    view_count: u64,
    verified: bool,
    from_ytm: bool,
    rank: usize,
    is_omv: bool,
    meta_hint: String,
}

impl SongAlbumCandidate for YouTubeMusicTrack {
    fn album_browse_id(&self) -> &str {
        &self.album_browse_id
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn artist(&self) -> &str {
        &self.artist
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YouTubeEntityKind {
    Artist,
    Album,
    Playlist,
    Mix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeMusicEntity {
    pub kind: YouTubeEntityKind,
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub browse_id: String,
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub artwork_url: String,
}

impl AlbumCandidate for YouTubeMusicEntity {
    fn browse_id(&self) -> &str {
        &self.browse_id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn artist(&self) -> &str {
        &self.artist
    }

    fn subtitle(&self) -> &str {
        &self.subtitle
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtHomeShelf {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub tracks: Vec<YouTubeMusicTrack>,
    #[serde(default)]
    pub track_cards: Vec<YouTubeMusicTrack>,
    #[serde(default)]
    pub entities: Vec<YouTubeMusicEntity>,
}

impl YtHomeShelf {
    pub fn is_track_shelf(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn is_track_card_shelf(&self) -> bool {
        !self.track_cards.is_empty()
    }

    pub fn is_card_shelf(&self) -> bool {
        !self.entities.is_empty()
    }

    pub fn is_renderable(&self) -> bool {
        self.is_track_shelf() || self.is_track_card_shelf() || self.is_card_shelf()
    }
}

/// A mood chip from the YT Music home header (Relax, Party, Focus...): opens its own browse page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtMoodChip {
    pub title: String,
    pub browse_id: String,
    pub params: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtArtistPage {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub monthly_listeners: String,
    #[serde(default)]
    pub banner_url: String,
    #[serde(default)]
    pub songs: Vec<YouTubeMusicTrack>,
    #[serde(default)]
    pub shelves: Vec<YtHomeShelf>,
    /// Channel behind the Subscribe button (Follow), and whether the signed-in account follows it.
    #[serde(default)]
    pub channel_id: String,
    #[serde(default)]
    pub subscribed: bool,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum YtArtistPageUpdate {
    Preview(YtArtistPage),
    Songs(Vec<YouTubeMusicTrack>),
    Shelf { index: usize, shelf: YtHomeShelf },
}

enum ArtistExpansion {
    Songs(Vec<YouTubeMusicTrack>),
    Shelf {
        index: usize,
        entities: Vec<YouTubeMusicEntity>,
    },
}

struct ArtistContinuation {
    shelf_index: Option<usize>,
    browse_id: String,
    params: Option<String>,
}

impl ArtistContinuation {
    fn new(endpoint: Map<String, Value>, shelf_index: Option<usize>) -> Option<Self> {
        let browse_id = val_str(endpoint.get("browseId"));
        if browse_id.is_empty() {
            return None;
        }
        Some(Self {
            shelf_index,
            browse_id,
            params: endpoint
                .get("params")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtOwnedPlaylistItem {
    pub video_id: String,
    #[serde(default)]
    pub set_video_id: String,
    #[serde(default)]
    pub track: Option<YouTubeMusicTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtOwnedPlaylist {
    pub items: Vec<YtOwnedPlaylistItem>,
    #[serde(default = "default_true")]
    pub complete: bool,
    #[serde(default)]
    pub editable: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubePlaylistResult {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub track_count: usize,
    #[serde(default)]
    pub tracks: Vec<YouTubeMusicTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeAlbumResult {
    pub browse_id: String,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub tracks: Vec<YouTubeMusicTrack>,
}

/// YouTube Music's "Top result" card from an unfiltered search.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeTopResult {
    /// `artist`, `album`, `song`, `video` or `playlist`.
    pub kind: String,
    pub name: String,
    /// Type label shown by YouTube Music (e.g. "Artist", "Single", "Song").
    pub type_label: String,
    /// Remaining subtitle runs without the type label, joined by " • ".
    pub subtitle: String,
    pub artist: String,
    pub artist_browse_id: String,
    pub browse_id: String,
    pub video_id: String,
    pub playlist_id: String,
    pub artwork_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubePlaylistSummary {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub track_count_text: String,
    #[serde(default)]
    pub artwork_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtAccount {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub photo_url: String,
}

impl YtAccount {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.handle.is_empty() && self.photo_url.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtConnection {
    #[serde(skip)]
    pub legacy_account_id: String,
    #[serde(default)]
    pub credentials_persisted: bool,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub session_metadata: YtSessionMetadata,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub cookies: String,
    #[serde(default)]
    pub account_name: String,
    #[serde(default)]
    pub channel_handle: String,
    #[serde(default)]
    pub photo_url: String,
    #[serde(default)]
    pub connected_at_millis: i64,
    #[serde(default)]
    pub profile_email: String,
    #[serde(default)]
    pub active_page_id: String,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub webview_profile: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtChannel {
    #[serde(default)]
    pub page_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub photo_url: String,
}

impl YtChannel {
    pub fn is_main(&self) -> bool {
        self.page_id.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YtProfile {
    #[serde(default)]
    pub account_name: String,
    #[serde(default)]
    pub photo_url: String,
    #[serde(default)]
    pub session_metadata: YtSessionMetadata,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub webview_profile: String,
    #[serde(default, skip_serializing)]
    pub cookies: String,
    #[serde(default)]
    pub channels: Vec<YtChannel>,
    #[serde(default)]
    pub active_page_id: String,
    #[serde(default)]
    pub last_used_millis: i64,
}

impl YtProfile {
    pub fn list_from_json(raw: &str) -> Vec<YtProfile> {
        let Ok(list) = serde_json::from_str::<Vec<YtProfile>>(raw) else {
            return Vec::new();
        };
        list.into_iter()
            .filter(|p| !p.email.is_empty() || !p.account_id.is_empty() || !p.cookies.is_empty())
            .collect()
    }

    pub fn list_to_json(profiles: &[YtProfile]) -> String {
        serde_json::to_string(profiles).unwrap_or_else(|_| "[]".to_string())
    }

    pub fn update_rotated_cookies(
        profiles: &mut [YtProfile],
        previous: &YtConnection,
        next: &str,
    ) -> bool {
        let profile = profiles.iter_mut().find(|profile| {
            profile.cookies == previous.cookies
                && if !previous.account_id.is_empty() {
                    profile.account_id == previous.account_id
                } else if !previous.webview_profile.is_empty() {
                    profile.webview_profile == previous.webview_profile
                } else {
                    profile.email == previous.profile_email
                }
        });
        let Some(profile) = profile else {
            return false;
        };
        profile.cookies = next.to_string();
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptCue {
    pub time_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YouTubeTimedLyricEntry {
    pub start_ms: i64,
    pub duration_ms: i64,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct YouTubeMusicTabLyrics {
    pub timed_entries: Vec<YouTubeTimedLyricEntry>,
    pub untimed_text: Option<String>,
}

// Player Client Table (14 clients)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum YtClientKind {
    VisionOs,
    AndroidVr,
    Ios,
    Android,
    AndroidTestsuite,
    AndroidMusic,
    IosMusic,
    TvHtml5,
    TvHtml5SimplyEmbeddedPlayer,
    AndroidCreator,
    IosCreator,
    WebRemix,
    WebEmbeddedPlayer,
    Mweb,
}

#[derive(Debug, Clone, Copy)]
pub struct PlayerClient {
    pub kind: YtClientKind,
    pub name: &'static str,
    pub client_id: &'static str,
    pub version: &'static str,
    pub api_key: &'static str,
    pub user_agent: &'static str,
    pub os_name: Option<&'static str>,
    pub os_version: Option<&'static str>,
    pub device_make: Option<&'static str>,
    pub device_model: Option<&'static str>,
    pub android_sdk_version: Option<&'static str>,
}

impl PlayerClient {
    pub fn key(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    pub fn origin(&self) -> &'static str {
        if self.name == "WEB_REMIX" {
            MUSIC_ORIGIN
        } else {
            YOUTUBE_ORIGIN
        }
    }

    pub fn referer(&self) -> String {
        match self.name {
            "WEB_REMIX" => format!("{MUSIC_ORIGIN}/"),
            "TVHTML5" | "TVHTML5_SIMPLY_EMBEDDED_PLAYER" => format!("{YOUTUBE_ORIGIN}/tv"),
            "WEB_EMBEDDED_PLAYER" => format!("{YOUTUBE_ORIGIN}/embed"),
            _ => format!("{YOUTUBE_ORIGIN}/"),
        }
    }

    pub fn requires_cipher(&self) -> bool {
        matches!(self.name, "WEB_REMIX" | "WEB_EMBEDDED_PLAYER" | "MWEB")
    }

    pub fn stream_request_headers(&self) -> HashMap<String, String> {
        let mut h = HashMap::new();
        h.insert("User-Agent".to_string(), self.user_agent.to_string());
        h.insert(
            "X-YouTube-Client-Name".to_string(),
            self.client_id.to_string(),
        );
        h.insert(
            "X-YouTube-Client-Version".to_string(),
            self.version.to_string(),
        );
        if matches!(
            self.name,
            "WEB_REMIX"
                | "TVHTML5"
                | "TVHTML5_SIMPLY_EMBEDDED_PLAYER"
                | "WEB_EMBEDDED_PLAYER"
                | "MWEB"
        ) {
            h.insert("Origin".to_string(), self.origin().to_string());
            h.insert("Referer".to_string(), self.referer());
        }
        h
    }
}

pub fn client_id_for_name(name: &str) -> &str {
    match name {
        "WEB_REMIX" => "67",
        "IOS" => "5",
        "IOS_MUSIC" => "26",
        "IOS_CREATOR" => "15",
        "ANDROID" => "3",
        "ANDROID_MUSIC" => "21",
        "ANDROID_VR" => "28",
        "ANDROID_TESTSUITE" => "30",
        "ANDROID_CREATOR" => "14",
        "TVHTML5" => "7",
        "TVHTML5_SIMPLY_EMBEDDED_PLAYER" => "85",
        "VISIONOS" => "101",
        "WEB_EMBEDDED_PLAYER" => "56",
        "MWEB" => "62",
        _ => name,
    }
}

pub const PLAYER_CLIENTS: &[PlayerClient] = &[
    PlayerClient {
        kind: YtClientKind::VisionOs,
        name: "VISIONOS",
        client_id: "101",
        version: "0.1",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
        os_name: Some("visionOS"),
        os_version: Some("1.3.21O771"),
        device_make: Some("Apple"),
        device_model: Some("RealityDevice14,1"),
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::AndroidVr,
        name: "ANDROID_VR",
        client_id: "28",
        version: "1.65.10",
        api_key: "AIzaSyD-p045F_WzU-vA_YgX20SCx4KAo",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        os_name: Some("Android"),
        os_version: Some("12L"),
        device_make: Some("Oculus"),
        device_model: Some("Quest 3"),
        android_sdk_version: Some("32"),
    },
    PlayerClient {
        kind: YtClientKind::Ios,
        name: "IOS",
        client_id: "5",
        version: "21.26.4",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2;)",
        os_name: Some("iPhone"),
        os_version: Some("18.3.2.22D82"),
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::Android,
        name: "ANDROID",
        client_id: "3",
        version: "21.26.364",
        api_key: "AIzaSyA8eiZmM1FaDVjRy-df2KTyQ_vz_yYM39w",
        user_agent: "com.google.android.youtube/21.26.364 (Linux; U; Android 11) gzip",
        os_name: Some("Android"),
        os_version: Some("11"),
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::AndroidTestsuite,
        name: "ANDROID_TESTSUITE",
        client_id: "30",
        version: "1.9",
        api_key: "AIzaSyD-p045F_WzU-vA_YgX20SCx4KAo",
        user_agent: "com.google.android.youtube/1.9 (Linux; U; Android 12) gzip",
        os_name: Some("Android"),
        os_version: Some("12"),
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::AndroidMusic,
        name: "ANDROID_MUSIC",
        client_id: "21",
        version: "7.27.52",
        api_key: "AIzaSyA8eiZmM1FaDVjRy-df2KTyQ_vz_yYM39w",
        user_agent: "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14; en_US; Pixel 8; Build/UD1A.230803.041) gzip",
        os_name: Some("Android"),
        os_version: Some("14"),
        device_make: Some("Google"),
        device_model: Some("Pixel 8"),
        android_sdk_version: Some("34"),
    },
    PlayerClient {
        kind: YtClientKind::IosMusic,
        name: "IOS_MUSIC",
        client_id: "26",
        version: "7.27.0",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.ios.youtubemusic/7.27.0 (iPhone16,2; U; CPU iOS 17_5_1 like Mac OS X;)",
        os_name: Some("iOS"),
        os_version: Some("17.5.1.21F90"),
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::TvHtml5,
        name: "TVHTML5",
        client_id: "7",
        version: "7.20260308.08.00",
        api_key: "AIzaSyAO_FJ2SlqAz8GlBg1fA54p0wDE7Xk80mU",
        user_agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/4.0 Chrome/76.0.3809.146 TV Safari/537.36",
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::TvHtml5SimplyEmbeddedPlayer,
        name: "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
        client_id: "85",
        version: "2.0",
        api_key: "AIzaSyAO_FJ2SlqAz8GlBg1fA54p0wDE7Xk80mU",
        user_agent: "Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/4.0 Chrome/76.0.3809.146 TV Safari/537.36",
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::AndroidCreator,
        name: "ANDROID_CREATOR",
        client_id: "14",
        version: "24.32.100",
        api_key: "AIzaSyA8eiZmM1FaDVjRy-df2KTyQ_vz_yYM39w",
        user_agent: "com.google.android.apps.youtube.creator/24.32.100 (Linux; U; Android 13; en_US) gzip",
        os_name: Some("Android"),
        os_version: Some("13"),
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::IosCreator,
        name: "IOS_CREATOR",
        client_id: "15",
        version: "24.32.100",
        api_key: "AIzaSyB-63vPrdThhKuerbB2N_l7Kwwcxj6yUAc",
        user_agent: "com.google.ios.creator/24.32.100 (iPhone16,2; U; CPU iOS 17_5_1 like Mac OS X;)",
        os_name: Some("iOS"),
        os_version: Some("17.5.1.21F90"),
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::WebRemix,
        name: "WEB_REMIX",
        client_id: "67",
        version: FALLBACK_WEB_VERSION,
        api_key: FALLBACK_WEB_KEY,
        user_agent: WEB_USER_AGENT,
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::WebEmbeddedPlayer,
        name: "WEB_EMBEDDED_PLAYER",
        client_id: "56",
        version: FALLBACK_WEB_VERSION,
        api_key: FALLBACK_WEB_KEY,
        user_agent: WEB_USER_AGENT,
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
    PlayerClient {
        kind: YtClientKind::Mweb,
        name: "MWEB",
        client_id: "62",
        version: "2.20260707.01.00",
        api_key: FALLBACK_WEB_KEY,
        user_agent: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1",
        os_name: None,
        os_version: None,
        device_make: None,
        device_model: None,
        android_sdk_version: None,
    },
];

// Local HTTP Loopback Stream Proxy

#[derive(Clone)]
struct LoopbackProxyState {
    client: Client,
    routes: Arc<RwLock<HashMap<String, ResolvedStream>>>,
}

/// Ephemeral loopback HTTP proxy allowing local audio engines (`libmpv`) to
/// stream YouTube URLs with custom `User-Agent`, `Referer`, `Cookie`, and
/// `Range` forwarding over `127.0.0.1`.
pub struct LocalLoopbackStreamServer {
    port: u16,
    routes: Arc<RwLock<HashMap<String, ResolvedStream>>>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
}

impl LocalLoopbackStreamServer {
    /// Starts an HTTP proxy bound to `127.0.0.1:0`.
    pub async fn start(client: Client) -> Result<Self, InnerTubeError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| InnerTubeError::Transport(e.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|e| InnerTubeError::Transport(e.to_string()))?
            .port();
        let routes = Arc::new(RwLock::new(HashMap::new()));
        let state = LoopbackProxyState {
            client,
            routes: Arc::clone(&routes),
        };
        let app = Router::new()
            .route("/stream/{token}", get(proxy_stream_handler))
            .with_state(state);

        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async {
                let _ = rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            port,
            routes,
            shutdown: Some(tx),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Registers `stream` under `token` and returns its local loopback URL.
    pub fn register(&self, token: &str, stream: ResolvedStream) -> String {
        if let Ok(mut guard) = self.routes.write() {
            if guard.len() > 64 {
                guard.clear();
            }
            guard.insert(token.to_string(), stream);
        }
        format!("http://127.0.0.1:{}/stream/{token}", self.port)
    }

    pub fn unregister(&self, token: &str) {
        if let Ok(mut guard) = self.routes.write() {
            guard.remove(token);
        }
    }
}

impl Drop for LocalLoopbackStreamServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

async fn proxy_stream_handler(
    AxumState(state): AxumState<LoopbackProxyState>,
    AxumPath(token): AxumPath<String>,
    req_headers: HeaderMap,
) -> AxumResponse {
    let stream = state
        .routes
        .read()
        .ok()
        .and_then(|g| g.get(&token).cloned());
    let Some(stream) = stream else {
        return (StatusCode::NOT_FOUND, "stream token not found").into_response();
    };

    let mut req = state.client.get(&stream.url);
    for (k, v) in &stream.request_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(range) = req_headers.get("range").and_then(|v| v.to_str().ok()) {
        req = req.header("Range", range);
    }

    let Ok(upstream) = req.send().await else {
        return (StatusCode::BAD_GATEWAY, "upstream request failed").into_response();
    };

    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out_headers = HeaderMap::new();
    for name in [
        "content-type",
        "content-length",
        "content-range",
        "accept-ranges",
    ] {
        if let Some(val) = upstream.headers().get(name) {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(val.as_bytes()),
            ) {
                out_headers.insert(hn, hv);
            }
        }
    }

    let body = Body::from_stream(upstream.bytes_stream());
    (status, out_headers, body).into_response()
}

// Internal Cache & State Types

#[allow(dead_code)]
#[derive(Debug, Clone)]
struct CachedStream {
    stream: ResolvedStream,
    client_profile: String,
    itag: i64,
    adaptive: bool,
    auth_scope: String,
    cached_at_ms: i64,
}

#[derive(Debug, Clone)]
struct StreamCandidate {
    stream: ResolvedStream,
    adaptive: bool,
    bitrate: i64,
    itag: i64,
    is_audio_only: bool,
}

#[derive(Debug, Clone)]
struct ResolvedRef {
    client_profile: String,
    auth_scope: String,
}

#[derive(Debug, Clone)]
struct AccountCacheEntry {
    account: YtAccount,
    fetched_at_ms: i64,
}

#[derive(Debug, Clone)]
struct WebConfigState {
    api_key: String,
    client_version: String,
    visitor_data: Option<String>,
    initialized: bool,
}

impl Default for WebConfigState {
    fn default() -> Self {
        Self {
            api_key: FALLBACK_WEB_KEY.to_string(),
            client_version: FALLBACK_WEB_VERSION.to_string(),
            visitor_data: None,
            initialized: false,
        }
    }
}

#[derive(Debug, Clone)]
struct OrderedMap<V> {
    map: HashMap<String, V>,
    order: VecDeque<String>,
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<V> OrderedMap<V> {
    fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key)
    }

    fn insert_lru(&mut self, key: String, value: V, max_len: usize) {
        if self.map.contains_key(&key) {
            self.order.retain(|k| k != &key);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value);
        self.trim(max_len);
    }

    fn remove(&mut self, key: &str) -> Option<V> {
        let removed = self.map.remove(key);
        if removed.is_some() {
            self.order.retain(|k| k != key);
        }
        removed
    }

    fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&str, &V) -> bool,
    {
        self.map.retain(|k, v| keep(k, v));
        self.order.retain(|k| self.map.contains_key(k));
    }

    fn trim(&mut self, max_len: usize) {
        while self.map.len() > max_len {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

type CookieRotationCallback = Arc<dyn Fn(&YtConnection, &str) + Send + Sync>;
type AuthStaleCallback = Arc<dyn Fn(bool) + Send + Sync>;

// InnerTubeMusicApi

pub struct InnerTubeMusicApi {
    client: Client,
    secure: Arc<SecureStore>,
    decipher: SignatureDecipher,
    po_tokens: Option<Arc<PoTokenEngine>>,
    pub auth_store: Arc<YtAuthStore>,
    disk: RwLock<Option<Arc<AppDatabase>>>,
    disk_loaded: AtomicBool,
    po_token_enabled: AtomicBool,
    web_config: RwLock<WebConfigState>,
    config_lock: AsyncMutex<()>,
    stream_cache: RwLock<HashMap<String, CachedStream>>,
    inflight: AsyncMutex<HashMap<String, watch::Receiver<Option<Option<ResolvedStream>>>>>,
    failed_clients_until: RwLock<OrderedMap<i64>>,
    match_cache: RwLock<OrderedMap<YouTubeMusicTrack>>,
    last_resolved: RwLock<OrderedMap<ResolvedRef>>,
    last_successful_client_name: RwLock<Option<String>>,
    connection: RwLock<YtConnection>,
    persisted_cookies: RwLock<String>,
    rotation_lock: AsyncMutex<()>,
    /// One `rotate_session_cookies` at a time.
    rotate_lock: AsyncMutex<Option<Instant>>,
    on_cookies_rotated: RwLock<Option<CookieRotationCallback>>,
    auth_stale: AtomicBool,
    auth_retries: AtomicU32,
    on_auth_stale_changed: RwLock<Option<AuthStaleCallback>>,
    hl: RwLock<String>,
    gl: RwLock<String>,
    account_caches: RwLock<HashMap<String, AccountCacheEntry>>,
    podcast_episode_filter: RwLock<Option<String>>,
    loopback_server: AsyncMutex<Option<Arc<LocalLoopbackStreamServer>>>,
}

impl InnerTubeMusicApi {
    pub fn new(
        client: Client,
        secure: Arc<SecureStore>,
        po_tokens: Option<Arc<PoTokenEngine>>,
    ) -> Self {
        let auth_store = po_tokens
            .as_ref()
            .and_then(|p| p.auth_store().cloned())
            .unwrap_or_else(|| Arc::new(YtAuthStore::new(Arc::clone(&secure))));
        let _ = auth_store.load();
        let decipher = SignatureDecipher::new(client.clone(), None);
        Self {
            client,
            secure,
            decipher,
            po_tokens,
            auth_store,
            disk: RwLock::new(None),
            disk_loaded: AtomicBool::new(false),
            po_token_enabled: AtomicBool::new(true),
            web_config: RwLock::new(WebConfigState::default()),
            config_lock: AsyncMutex::new(()),
            stream_cache: RwLock::new(HashMap::new()),
            inflight: AsyncMutex::new(HashMap::new()),
            failed_clients_until: RwLock::new(OrderedMap::default()),
            match_cache: RwLock::new(OrderedMap::default()),
            last_resolved: RwLock::new(OrderedMap::default()),
            last_successful_client_name: RwLock::new(None),
            connection: RwLock::new(YtConnection::default()),
            persisted_cookies: RwLock::new(String::new()),
            rotation_lock: AsyncMutex::new(()),
            rotate_lock: AsyncMutex::new(None),
            on_cookies_rotated: RwLock::new(None),
            auth_stale: AtomicBool::new(false),
            auth_retries: AtomicU32::new(0),
            on_auth_stale_changed: RwLock::new(None),
            hl: RwLock::new("en".to_string()),
            gl: RwLock::new("US".to_string()),
            account_caches: RwLock::new(HashMap::new()),
            podcast_episode_filter: RwLock::new(None),
            loopback_server: AsyncMutex::new(None),
        }
    }

    pub fn with_defaults() -> Result<Self, InnerTubeError> {
        let client =
            HttpClientFactory::create().map_err(|e| InnerTubeError::Transport(e.to_string()))?;
        let secure = Arc::new(SecureStore::new());
        Ok(Self::new(client, secure, None))
    }

    pub fn set_on_cookies_rotated<F>(&self, cb: Option<F>)
    where
        F: Fn(&YtConnection, &str) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.on_cookies_rotated.write() {
            *guard = cb.map(|f| Arc::new(f) as CookieRotationCallback);
        }
    }

    pub fn set_on_auth_stale_changed<F>(&self, cb: Option<F>)
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.on_auth_stale_changed.write() {
            *guard = cb.map(|f| Arc::new(f) as AuthStaleCallback);
        }
    }

    pub fn po_token_enabled(&self) -> bool {
        self.po_token_enabled.load(Ordering::Relaxed)
    }

    pub fn set_po_token_enabled(&self, enabled: bool) {
        self.po_token_enabled.store(enabled, Ordering::Relaxed);
        if let Some(engine) = &self.po_tokens {
            engine.set_enabled(enabled);
        }
    }

    pub fn pre_warm_botguard(&self) {
        if !self.po_token_enabled() {
            return;
        }
        if let Some(engine) = &self.po_tokens {
            engine.pre_warm();
        }
    }

    pub fn connection(&self) -> YtConnection {
        self.connection
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_connection(&self, c: YtConnection) {
        if let Ok(mut g) = self.connection.write() {
            *g = c;
        }
    }

    pub fn hl(&self) -> String {
        self.hl
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "en".to_string())
    }

    pub fn set_hl(&self, val: &str) {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(mut g) = self.hl.write() {
            if *g != trimmed {
                *g = trimmed.to_string();
            }
        }
    }

    pub fn gl(&self) -> String {
        self.gl
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "US".to_string())
    }

    pub fn set_gl(&self, val: &str) {
        let trimmed = val.trim().to_ascii_uppercase();
        if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
            if let Ok(mut g) = self.gl.write() {
                if *g != trimmed {
                    *g = trimmed;
                }
            }
        }
    }

    pub fn auth_stale(&self) -> bool {
        self.auth_stale.load(Ordering::Relaxed)
    }

    fn set_auth_stale(&self, stale: bool) {
        let prev = self.auth_stale.swap(stale, Ordering::SeqCst);
        if prev == stale {
            return;
        }
        if let Ok(guard) = self.on_auth_stale_changed.read() {
            if let Some(cb) = guard.as_ref() {
                cb(stale);
            }
        }
    }

    /// Lazily starts a local `127.0.0.1` loopback HTTP proxy for wrapping a
    /// resolved stream URL into a header-free local URL for audio decoders.
    pub async fn ensure_loopback_proxy(&self) -> Option<Arc<LocalLoopbackStreamServer>> {
        let mut guard = self.loopback_server.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Some(Arc::clone(existing));
        }
        let started = LocalLoopbackStreamServer::start(self.client.clone())
            .await
            .ok()?;
        let arc = Arc::new(started);
        *guard = Some(Arc::clone(&arc));
        Some(arc)
    }

    // Disk Cache Attachment

    pub fn attach_disk_cache(self: &Arc<Self>, db: Arc<AppDatabase>) {
        if let Ok(mut guard) = self.disk.write() {
            *guard = Some(Arc::clone(&db));
        }

        if let Some(raw_cfg) = db.kv_get("yt_web_config") {
            if let Ok(decoded) = serde_json::from_str::<Value>(&raw_cfg) {
                if let Some(obj) = decoded.as_object() {
                    let key = val_str(obj.get("apiKey"));
                    let version = val_str(obj.get("clientVersion"));
                    let visitor = val_str(obj.get("visitorData"));
                    let saved_at = obj.get("savedAtMs").and_then(Value::as_i64).unwrap_or(0);
                    let mut stale_cfg = false;
                    if let Ok(mut cfg) = self.web_config.write() {
                        if !key.is_empty() {
                            cfg.api_key = key;
                        }
                        if !version.is_empty() {
                            cfg.client_version = version;
                        }
                        if !visitor.is_empty() {
                            cfg.visitor_data = Some(visitor);
                        }
                        if saved_at > 0 {
                            cfg.initialized = true;
                            let age_ms = now_unix_ms().saturating_sub(saved_at);
                            stale_cfg = age_ms > 24 * 60 * 60 * 1000;
                        }
                    }
                    if stale_cfg {
                        let me = Arc::clone(self);
                        tauri::async_runtime::spawn(async move {
                            me.fetch_web_config().await;
                        });
                    }
                }
            }
        }

        if self.disk_loaded.swap(true, Ordering::SeqCst) {
            return;
        }

        let now_ms = now_unix_ms();
        db.prune_expired_streams(now_ms + URL_EXPIRY_MARGIN_MS);
        let rows = db.load_stream_entries(256);
        if let Ok(mut cache) = self.stream_cache.write() {
            for r in rows {
                if r.video_id.is_empty() || r.url.is_empty() {
                    continue;
                }
                let expires_at = if r.expires_at_ms > 0 {
                    DateTime::from_timestamp_millis(r.expires_at_ms)
                } else {
                    None
                };
                if let Some(exp) = expires_at {
                    if exp.timestamp_millis() - now_ms <= URL_EXPIRY_MARGIN_MS {
                        continue;
                    }
                }
                let headers: HashMap<String, String> =
                    serde_json::from_str(&r.headers_json).unwrap_or_default();
                let auth_scope = if r.auth_scope.is_empty() {
                    "anonymous".to_string()
                } else {
                    r.auth_scope.clone()
                };
                let mime = if r.mime.is_empty() {
                    "audio/webm".to_string()
                } else {
                    r.mime.clone()
                };
                let codec = if r.codec.is_empty() {
                    "OPUS".to_string()
                } else {
                    r.codec.clone()
                };
                let cache_key = format!(
                    "youtube:{}:{}:{}:{}:{}",
                    r.video_id, r.client_profile, r.itag, auth_scope, r.expires_at_ms
                );
                let stream = ResolvedStream {
                    url: r.url,
                    mime_type: mime.clone(),
                    bitrate_kbps: r.bitrate_kbps as i32,
                    audio_codec: codec,
                    cache_key,
                    request_headers: headers,
                    expires_at,
                    watchtime_url: r.watchtime_url,
                    ..Default::default()
                };
                let adaptive =
                    !(mime.to_lowercase().contains("mp4") && r.itag >= 0 && r.itag < 300);
                let entry_key = format!(
                    "{}|{}|{}|{}|{}",
                    r.video_id, r.client_profile, r.itag, auth_scope, r.expires_at_ms
                );
                cache.insert(
                    entry_key,
                    CachedStream {
                        stream,
                        client_profile: r.client_profile,
                        itag: r.itag,
                        adaptive,
                        auth_scope,
                        cached_at_ms: if r.cached_at_ms > 0 {
                            r.cached_at_ms
                        } else {
                            now_ms
                        },
                    },
                );
            }
        }
    }

    fn current_disk(&self) -> Option<Arc<AppDatabase>> {
        self.disk.read().ok().and_then(|g| g.clone())
    }

    // Cookie Normalization & Set-Cookie Rotation

    /// Merges `Set-Cookie` header lines into a `Cookie` header `jar`.
    /// Updates keys already in `jar` and adopts Google's short-lived rotation
    /// cookies (`__Secure-*PSIDTS`, `__Secure-*PSIDCC`, `SIDCC`); tracking
    /// cookies are ignored. Scoped to youtube.com/google.com, ignoring
    /// deletions (`Max-Age <= 0`, expired, empty/`EXPIRED`/`deleted`) so a
    /// rotation can never shrink the session.
    pub fn merge_rotated_cookies(jar: &str, set_cookies: &[String], host: &str) -> Option<String> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut index_by_name: HashMap<String, usize> = HashMap::new();
        for part in jar.split(';') {
            let t = part.trim();
            let Some(eq) = t.find('=') else {
                continue;
            };
            if eq == 0 {
                continue;
            }
            let name = t[..eq].trim().to_string();
            let val = t[eq + 1..].trim().to_string();
            if let Some(&idx) = index_by_name.get(&name) {
                pairs[idx].1 = val;
            } else {
                index_by_name.insert(name.clone(), pairs.len());
                pairs.push((name, val));
            }
        }
        if pairs.is_empty() {
            return None;
        }

        let now = Utc::now();
        let mut changed = false;
        for line in set_cookies {
            let mut segments = line.split(';');
            let Some(first) = segments.next() else {
                continue;
            };
            let first = first.trim();
            let Some(eq) = first.find('=') else {
                continue;
            };
            if eq == 0 {
                continue;
            }
            let name = first[..eq].trim();
            let value = first[eq + 1..].trim();
            let idx = index_by_name.get(name).copied();
            if idx.is_none() && !ROTATION_COOKIE_NAMES.contains(&name) {
                continue;
            }
            if value.is_empty() || value == "EXPIRED" || value == "deleted" {
                continue;
            }
            let mut domain = host.to_lowercase();
            let mut deleted = false;
            for attr in segments {
                let a = attr.trim();
                let (key, val) = match a.find('=') {
                    Some(aeq) => (a[..aeq].trim().to_lowercase(), a[aeq + 1..].trim()),
                    None => (a.to_lowercase(), ""),
                };
                if key == "domain" && !val.is_empty() {
                    domain = val.to_lowercase();
                    if let Some(stripped) = domain.strip_prefix('.') {
                        domain = stripped.to_string();
                    }
                } else if key == "max-age" {
                    if let Ok(age) = val.parse::<i64>() {
                        if age <= 0 {
                            deleted = true;
                        }
                    }
                } else if key == "expires" {
                    if let Some(exp) = parse_http_date(val) {
                        if exp < now {
                            deleted = true;
                        }
                    }
                }
            }
            if deleted {
                continue;
            }
            let scoped = domain == "youtube.com"
                || domain.ends_with(".youtube.com")
                || domain == "google.com"
                || domain.ends_with(".google.com");
            if !scoped {
                continue;
            }
            match idx {
                Some(i) => {
                    if pairs[i].1 != value {
                        pairs[i].1 = value.to_string();
                        changed = true;
                    }
                }
                None => {
                    index_by_name.insert(name.to_string(), pairs.len());
                    pairs.push((name.to_string(), value.to_string()));
                    changed = true;
                }
            }
        }

        if !changed {
            return None;
        }
        Some(
            pairs
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// Absorbs `Set-Cookie`s from an InnerTube reply to a request that
    /// carried the current jar.
    async fn absorb_rotated_cookies(
        &self,
        sent_cookie: Option<&str>,
        set_cookies: &[String],
        host: &str,
        session: &YtConnection,
    ) {
        if !self.is_current_session(session)
            || sent_cookie.is_none()
            || sent_cookie != Some(self.connection().cookies.as_str())
        {
            return;
        }
        self.apply_rotated_set_cookies(set_cookies, host, session).await;
    }

    /// Merges `set_cookies` into the live jar and persists the result
    /// (secure store, auth store, rotation callback).
    async fn apply_rotated_set_cookies(&self, set_cookies: &[String], host: &str, session: &YtConnection) {
        if set_cookies.is_empty() {
            return;
        }
        let _guard = self.rotation_lock.lock().await;
        if !self.is_current_session(session) {
            return;
        }
        let current = self.connection();
        if !current.connected || current.cookies.is_empty() {
            return;
        }
        let persisted = self
            .persisted_cookies
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        if current.cookies != persisted {
            return;
        }
        let Some(next) = Self::merge_rotated_cookies(&current.cookies, set_cookies, host) else {
            return;
        };
        if next == current.cookies {
            return;
        }

        let persisted = self
            .persisted_cookies
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        if persisted != current.cookies {
            return;
        }
        {
            let Ok(mut conn_g) = self.connection.write() else {
                return;
            };
            if !conn_g.connected
                || conn_g.cookies != current.cookies
                || conn_g.connected_at_millis != current.connected_at_millis
                || conn_g.generation != current.generation
            {
                return;
            }
            conn_g.cookies = next.clone();
        }
        if let Ok(mut pers_g) = self.persisted_cookies.write() {
            *pers_g = next.clone();
        }
        if current.account_id.is_empty() {
            self.secure.write_yt_cookies(Some(&next));
        }
        if let Ok(cb_guard) = self.on_cookies_rotated.read() {
            if let Some(cb) = cb_guard.as_ref() {
                cb(&current, &next);
            }
        }
        self.auth_store.update_cookies(next.clone());
    }

    pub async fn flush_pending_writes(&self) {
        let _guard = self.rotation_lock.lock().await;
    }

    async fn absorb_response_cookies(&self, res: &reqwest::Response, session: &YtConnection) {
        if !self.is_current_session(session) {
            return;
        }
        let set_cookies: Vec<String> = res
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_string))
            .collect();
        let host = res.url().host_str().unwrap_or_default().to_string();
        self.apply_rotated_set_cookies(&set_cookies, &host, session).await;
    }

    /// Pure-HTTP refresh of the short-lived `__Secure-*PSIDTS` / `SIDCC`
    /// cookies: `accounts.youtube.com/RotateCookiesPage` + `/RotateCookies`,
    /// falling back to an authenticated GET of music.youtube.com. Needs no
    /// WebView, so it also works for pasted cookies. `true` when the jar
    /// changed (or a concurrent call already rotated it).
    pub async fn rotate_session_cookies(&self) -> bool {
        let initial = self.connection().cookies;
        let mut last_attempt = self.rotate_lock.lock().await;
        let conn = self.connection();
        if conn.cookies != initial {
            return true;
        }
        if !conn.connected || initial.is_empty() {
            return false;
        }
        if last_attempt.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
            return false;
        }
        *last_attempt = Some(Instant::now());
        let timeout = Duration::from_secs(8);

        let page = self
            .client
            .get(format!(
                "https://accounts.youtube.com/RotateCookiesPage?origin={MUSIC_ORIGIN}&yt_pid=1"
            ))
            .header(USER_AGENT, WEB_USER_AGENT)
            .header(REFERER, format!("{MUSIC_ORIGIN}/"))
            .header(COOKIE, &conn.cookies)
            .send();
        let html = match tokio::time::timeout(timeout, page).await {
            Ok(Ok(res)) => {
                self.absorb_response_cookies(&res, &conn).await;
                res.text().await.unwrap_or_default()
            }
            _ => String::new(),
        };

        if !self.is_current_session(&conn) {
            return false;
        }

        if let Some(token) = rotate_cookies_token(&html) {
            let post = self
                .client
                .post("https://accounts.youtube.com/RotateCookies")
                .header(USER_AGENT, WEB_USER_AGENT)
                .header(ORIGIN, MUSIC_ORIGIN)
                .header(REFERER, "https://accounts.youtube.com/")
                .header("Content-Type", "application/json; charset=utf-8")
                .header(COOKIE, self.connection().cookies)
                .body(json!([null, token, 1]).to_string())
                .send();
            if let Ok(Ok(res)) = tokio::time::timeout(timeout, post).await {
                self.absorb_response_cookies(&res, &conn).await;
            }
        }

        if !self.is_current_session(&conn) {
            return false;
        }
        if self.connection().cookies == initial {
            let home = self
                .client
                .get(format!("{MUSIC_ORIGIN}/"))
                .header(USER_AGENT, WEB_USER_AGENT)
                .header(COOKIE, self.connection().cookies)
                .send();
            if let Ok(Ok(res)) = tokio::time::timeout(timeout, home).await {
                self.absorb_response_cookies(&res, &conn).await;
            }
        }
        self.is_current_session(&conn) && self.connection().cookies != initial
    }

    /// A signed-out or 401 reply: refresh the cookies over HTTP and check
    /// again before declaring the session dead.
    async fn try_rotate_then_verify(self: &Arc<Self>) -> bool {
        self.auth_retries.store(0, Ordering::Relaxed);
        let session = self.connection();
        if !self.rotate_session_cookies().await {
            if self.is_current_session(&session) {
                self.set_auth_stale(true);
            }
            return false;
        }
        match self.verify_connection(true).await {
            Ok(()) => true,
            Err(InnerTubeError::SignedOut) => {
                self.set_auth_stale(true);
                false
            }
            Err(_) => {
                self.schedule_auth_retry();
                !self.auth_stale()
            }
        }
    }

    /// Normalizes raw cookie exports (header string, Netscape cookies.txt TSV,
    /// or JSON object/array) into a deterministic `Cookie` header string.
    pub fn normalize_cookies(raw: &str) -> Result<String, InnerTubeError> {
        let input = raw.trim();
        if input.is_empty() {
            return Err(InnerTubeError::InvalidFormat("Empty cookies".to_string()));
        }

        let mut pairs: BTreeMap<String, String> = BTreeMap::new();

        if input.starts_with('[') || input.starts_with('{') {
            if let Ok(decoded) = serde_json::from_str::<Value>(input) {
                match decoded {
                    Value::Array(list) => {
                        for e in list {
                            if let Some(obj) = e.as_object() {
                                let n = val_str(obj.get("name"));
                                let v = val_str(obj.get("value"));
                                add_cookie_pair(&mut pairs, &n, &v);
                            }
                        }
                    }
                    Value::Object(obj) => {
                        if let Some(Value::Array(list)) = obj.get("cookies") {
                            for e in list {
                                if let Some(item) = e.as_object() {
                                    let n = val_str(item.get("name"));
                                    let v = val_str(item.get("value"));
                                    add_cookie_pair(&mut pairs, &n, &v);
                                }
                            }
                        } else {
                            for (k, v) in obj {
                                if k == "cookies" {
                                    continue;
                                }
                                add_cookie_pair(&mut pairs, &k, &scalar_to_string(&v));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if pairs.is_empty() {
            for raw_line in input.lines() {
                let mut line = raw_line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("#HttpOnly") {
                    line = rest.trim().to_string();
                } else if line.starts_with('#') {
                    continue;
                }
                if line.to_lowercase().starts_with("cookie:") {
                    line = line[7..].trim().to_string();
                }
                if line.contains('\t') {
                    let cols: Vec<&str> = line.split('\t').collect();
                    if cols.len() >= 7 {
                        add_cookie_pair(&mut pairs, cols[5], cols[6]);
                        continue;
                    }
                    line = line.replace('\t', "; ");
                }
                for part in line.split(';') {
                    let chunk = part.trim();
                    if chunk.is_empty() || chunk.starts_with('#') {
                        continue;
                    }
                    if let Some(idx) = chunk.find('=') {
                        if idx > 0 {
                            add_cookie_pair(&mut pairs, &chunk[..idx], &chunk[idx + 1..]);
                        }
                    }
                }
            }
        }

        if pairs.is_empty() {
            return Err(InnerTubeError::InvalidFormat(
                "No cookies found — paste the Cookie header or cookies.txt".to_string(),
            ));
        }

        let has_sapisid = ["__Secure-3PAPISID", "SAPISID", "APISID"]
            .iter()
            .any(|k| pairs.contains_key(*k));
        if !has_sapisid {
            return Err(InnerTubeError::InvalidFormat(
                "Missing SAPISID — export cookies from music.youtube.com while signed in (need __Secure-3PAPISID/SAPISID)"
                    .to_string(),
            ));
        }

        Ok(pairs
            .into_iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect::<Vec<_>>()
            .join("; "))
    }

    // Session / Auth Management

    pub async fn load_persisted_connection(&self) {
        let pointer = self
            .secure
            .read_yt_active()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .unwrap_or_default();
        let account_id = val_str(pointer.get("accountId"));
        let profiles = crate::commands::extractor::load_yt_profiles(&self.secure);
        let profile = profiles.iter().find(|profile| {
            if !account_id.is_empty() {
                profile.account_id == account_id
            } else {
                !val_str(pointer.get("email")).is_empty()
                    && profile.email == val_str(pointer.get("email"))
            }
        });
        let Some(stored) = profile
            .map(|profile| profile.cookies.clone())
            .filter(|cookies| !cookies.is_empty())
            .or_else(|| self.secure.read_yt_cookies())
        else {
            return;
        };
        if stored.is_empty() {
            return;
        }
        let cookies =
            Self::normalize_cookies(&stored).unwrap_or_else(|_| stored.trim().to_string());
        if cookies.is_empty() {
            return;
        }
        if let Ok(mut p) = self.persisted_cookies.write() {
            *p = cookies.clone();
        }
        let mut profile_email = String::new();
        let mut active_page_id = String::new();
        let mut webview_profile = String::new();
        if let Some(raw_active) = self.secure.read_yt_active() {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_active) {
                profile_email = val_str(map.get("email"));
                active_page_id = val_str(map.get("pageId"));
                webview_profile = val_str(map.get("webviewProfile"));
            }
        }
        self.set_connection(YtConnection {
            account_id: profile
                .map(|profile| profile.account_id.clone())
                .unwrap_or(account_id),
            session_metadata: profile
                .map(|profile| profile.session_metadata.clone())
                .or_else(|| {
                    serde_json::from_value(
                        pointer.get("sessionMetadata").cloned().unwrap_or_default(),
                    )
                    .ok()
                })
                .unwrap_or_default(),
            connected: true,
            cookies,
            connected_at_millis: now_unix_ms(),
            profile_email,
            active_page_id,
            webview_profile,
            ..Default::default()
        });
    }

    fn persist_active_pointer(&self) {
        let c = self.connection();
        let payload = json!({
            "accountId": c.account_id,
            "sessionMetadata": c.session_metadata,
            "email": c.profile_email,
            "pageId": c.active_page_id,
            "webviewProfile": c.webview_profile,
        });
        self.secure.write_yt_active(Some(&payload.to_string()));
    }

    pub fn update_enriched_connection(&self, conn: YtConnection) {
        let Ok(mut current) = self.connection.write() else {
            return;
        };
        if current.generation != conn.generation
            || current.connected_at_millis != conn.connected_at_millis
            || !current.connected
        {
            return;
        }
        current.account_name = conn.account_name;
        current.channel_handle = conn.channel_handle;
        current.photo_url = conn.photo_url;
        current.profile_email = conn.profile_email;
        current.account_id = conn.account_id;
        current.session_metadata = conn.session_metadata;
        current.credentials_persisted = conn.credentials_persisted;
        drop(current);
        self.persist_active_pointer();
    }

    pub fn is_current_session(&self, session: &YtConnection) -> bool {
        let current = self.connection();
        current.connected == session.connected
            && current.generation == session.generation
            && current.connected_at_millis == session.connected_at_millis
    }

    pub async fn connect(&self, raw_cookies: &str) -> Result<(), InnerTubeError> {
        self.connect_as(raw_cookies, "", "").await
    }

    pub async fn connect_as(
        &self,
        cookies: &str,
        profile_email: &str,
        page_id: &str,
    ) -> Result<(), InnerTubeError> {
        self.connect_as_with_webview_profile(cookies, profile_email, page_id, "")
            .await
    }

    pub async fn connect_as_with_webview_profile(
        &self,
        cookies: &str,
        profile_email: &str,
        page_id: &str,
        webview_profile: &str,
    ) -> Result<(), InnerTubeError> {
        self.connect_with_metadata(cookies, profile_email, page_id, webview_profile, None).await
    }

    pub async fn connect_with_metadata(
        &self,
        cookies: &str,
        profile_email: &str,
        page_id: &str,
        webview_profile: &str,
        metadata: Option<YtSessionMetadata>,
    ) -> Result<(), InnerTubeError> {
        let previous = self.connection();
        let normalized = Self::normalize_cookies(cookies)?;
        let saved = crate::commands::extractor::load_yt_profiles(&self.secure)
            .into_iter()
            .find(|profile| profile.cookies == normalized);
        let next = YtConnection {
            legacy_account_id: saved
                .as_ref()
                .map(|profile| profile.account_id.clone())
                .unwrap_or_default(),
            session_metadata: metadata.clone().or_else(|| saved.map(|profile| profile.session_metadata))
                .unwrap_or_default(),
            connected: true,
            cookies: normalized.clone(),
            connected_at_millis: now_unix_ms(),
            profile_email: profile_email.to_string(),
            active_page_id: page_id.to_string(),
            webview_profile: webview_profile.to_string(),
            ..Default::default()
        };
        let candidate = self.candidate_api(next.clone());
        if let Some(metadata) = metadata {
            if metadata.account_id().is_empty() || metadata.visitor_data.is_empty() {
                return Err(InnerTubeError::UnexpectedResponse);
            }
            candidate.connection.write().map_err(|_| InnerTubeError::UnexpectedResponse)?.account_id = metadata.account_id();
        } else {
            candidate.bootstrap_session_metadata().await?;
        }
        if !next.session_metadata.datasync_id.is_empty()
            && candidate.connection().account_id != next.session_metadata.account_id() {
            return Err(InnerTubeError::InvalidState("YouTube returned a different account".to_string()));
        }
        if let Err(error) = candidate.verify_connection(false).await {
            if !matches!(error, InnerTubeError::SignedOut | InnerTubeError::Http(401))
                || !candidate.rotate_session_cookies().await
            {
                return Err(error);
            }
            candidate.verify_connection(false).await?;
        }

        let _rotation = self.rotation_lock.lock().await;
        let _profiles = crate::commands::extractor::YT_PROFILE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !self.is_current_session(&previous) {
            return Err(InnerTubeError::InvalidState(
                "account session changed during sign-in".to_string(),
            ));
        }
        if !next.legacy_account_id.is_empty()
            && !crate::commands::extractor::load_yt_profiles(&self.secure)
                .iter()
                .any(|profile| profile.account_id == next.legacy_account_id)
        {
            return Err(InnerTubeError::InvalidState(
                "account was removed during sign-in".to_string(),
            ));
        }
        let mut active = candidate.connection();
        let normalized = active.cookies.clone();
        if active.account_id != previous.account_id {
            self.auth_store.clear();
            if let Some(store) = self.po_tokens.as_ref().and_then(|engine| engine.auth_store()) {
                store.clear();
            }
        }
        let mut current = self.connection.write().map_err(|_| {
            InnerTubeError::InvalidState("connection lock unavailable".to_string())
        })?;
        if current.generation != previous.generation {
            return Err(InnerTubeError::InvalidState("account session changed during sign-in".to_string()));
        }
        active.generation = current.generation.wrapping_add(1);
        *current = active;
        drop(current);
        self.clear_account_cache();
        self.set_auth_stale(false);
        self.secure.write_yt_cookies(Some(&normalized));
        if let Ok(mut p) = self.persisted_cookies.write() {
            *p = normalized.clone();
        }
        self.auth_store.update_cookies(normalized);
        self.persist_active_pointer();
        Ok(())
    }

    fn candidate_api(&self, connection: YtConnection) -> Self {
        let candidate = Self::new(
            self.client.clone(),
            Arc::new(SecureStore::in_memory()),
            None,
        );
        if let Ok(mut persisted) = candidate.persisted_cookies.write() {
            *persisted = connection.cookies.clone();
        }
        candidate.set_connection(connection);
        if let Ok(config) = self.web_config.read() {
            if let Ok(mut candidate_config) = candidate.web_config.write() {
                *candidate_config = config.clone();
            }
        }
        candidate.set_hl(&self.hl());
        candidate.set_gl(&self.gl());
        candidate
    }

    async fn bootstrap_session_metadata(&self) -> Result<(), InnerTubeError> {
        let session = self.connection();
        let response = self
            .client
            .get(format!("{MUSIC_ORIGIN}/"))
            .query(&[(
                "authuser",
                session.session_metadata.session_index.to_string(),
            )])
            .header(USER_AGENT, WEB_USER_AGENT)
            .header(COOKIE, &session.cookies)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| InnerTubeError::Transport(error.to_string()))?;
        if !response.status().is_success() {
            return Err(InnerTubeError::Http(response.status().as_u16()));
        }
        let html = response
            .text()
            .await
            .map_err(|error| InnerTubeError::Transport(error.to_string()))?;
        let metadata = Self::session_metadata_from_html(&html)?;
        let mut connection = self
            .connection
            .write()
            .map_err(|_| InnerTubeError::InvalidState("connection lock unavailable".to_string()))?;
        connection.account_id = metadata.account_id();
        connection.session_metadata = metadata;
        Ok(())
    }

    fn session_metadata_from_html(html: &str) -> Result<YtSessionMetadata, InnerTubeError> {
        let session_index = find_config(html, "SESSION_INDEX")
            .and_then(|index| index.parse().ok())
            .ok_or(InnerTubeError::UnexpectedResponse)?;
        let metadata = YtSessionMetadata {
            session_index,
            datasync_id: find_config(html, "DATASYNC_ID")
                .or_else(|| find_config(html, "datasyncId"))
                .unwrap_or_default(),
            visitor_data: find_config(html, "VISITOR_DATA").unwrap_or_default(),
        };
        if metadata.account_id().is_empty() || metadata.visitor_data.is_empty() {
            return Err(InnerTubeError::UnexpectedResponse);
        }
        Ok(metadata)
    }

    pub fn switch_channel(&self, page_id: &str) -> Result<YtConnection, InnerTubeError> {
        let mut guard = self
            .connection
            .write()
            .map_err(|_| InnerTubeError::InvalidState("connection lock unavailable".to_string()))?;
        if !guard.connected {
            return Err(InnerTubeError::InvalidState("Not connected".to_string()));
        }
        guard.active_page_id = page_id.to_string();
        guard.account_name.clear();
        guard.channel_handle.clear();
        guard.photo_url.clear();
        guard.generation = guard.generation.wrapping_add(1);
        let updated = guard.clone();
        drop(guard);
        self.clear_account_cache();
        self.persist_active_pointer();
        Ok(updated)
    }

    pub async fn verify_connection(&self, mark_stale: bool) -> Result<(), InnerTubeError> {
        if !self.connection().connected {
            return Err(InnerTubeError::SignedOut);
        }
        let session = self.connection();
        for attempt in 0..2 {
            let root = match self.browse_root(LIBRARY_PLAYLISTS_BROWSE_ID, true).await {
                Ok(root) => root,
                Err(InnerTubeError::UnexpectedResponse) if attempt == 0 => continue,
                Err(error) => return Err(error),
            };
            if !self.is_current_session(&session) {
                return Err(InnerTubeError::InvalidState(
                    "account session changed".to_string(),
                ));
            }
            match Self::sign_in_observation(&root) {
                SignInObservation::SignedIn => {
                    if mark_stale {
                        self.set_auth_stale(false);
                    }
                    return Ok(());
                }
                SignInObservation::SignedOut => {
                    if mark_stale {
                        self.set_auth_stale(true);
                    }
                    return Err(InnerTubeError::SignedOut);
                }
                SignInObservation::Unknown if attempt == 0 => {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                SignInObservation::Unknown => return Err(InnerTubeError::UnexpectedResponse),
            }
        }
        Err(InnerTubeError::UnexpectedResponse)
    }

    pub async fn check_auth(self: &Arc<Self>) -> bool {
        if !self.connection().connected {
            self.set_auth_stale(false);
            return false;
        }
        let session = self.connection();
        if session.session_metadata.datasync_id.is_empty() {
            if self
                .connect_as_with_webview_profile(
                    &session.cookies,
                    &session.profile_email,
                    &session.active_page_id,
                    &session.webview_profile,
                )
                .await
                .is_err()
            {
                self.schedule_auth_retry();
                return !self.auth_stale();
            }
        }
        match self.verify_connection(false).await {
            Ok(()) => {
                self.auth_retries.store(0, Ordering::Relaxed);
                self.set_auth_stale(false);
                true
            }
            // Signed out or 401: usually just expired short-lived cookies.
            Err(InnerTubeError::SignedOut) => self.try_rotate_then_verify().await,
            Err(_) => {
                self.schedule_auth_retry();
                !self.auth_stale()
            }
        }
    }

    fn schedule_auth_retry(self: &Arc<Self>) {
        let current = self.auth_retries.load(Ordering::Relaxed);
        if current >= 4 {
            return;
        }
        let next = self.auth_retries.fetch_add(1, Ordering::Relaxed) + 1;
        if next > 4 {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20 * u64::from(next))).await;
            if me.connection().connected {
                let _ = me.check_auth().await;
            }
        });
    }

    pub async fn sign_out(&self) {
        let _rotation = self.rotation_lock.lock().await;
        let _profiles = crate::commands::extractor::YT_PROFILE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for profile in crate::commands::extractor::load_yt_profiles(&self.secure) {
            self.secure
                .delete(&crate::commands::extractor::yt_profile_cookie_key(
                    &profile.account_id,
                ));
        }
        if let Ok(mut p) = self.persisted_cookies.write() {
            p.clear();
        }
        self.secure.write_yt_cookies(None);
        self.secure.write_yt_profiles(None);
        self.secure.write_yt_active(None);
        self.auth_store.clear();
        if let Some(store) = self
            .po_tokens
            .as_ref()
            .and_then(|engine| engine.auth_store())
        {
            store.clear();
        }
        let generation = self.connection().generation.wrapping_add(1);
        self.set_connection(YtConnection { generation, ..Default::default() });
        self.clear_account_cache();
        if let Some(disk) = self.disk.read().ok().and_then(|disk| disk.clone()) {
            for group in ["library", "home", "playlist"] {
                disk.cache_clear(Some(group));
            }
        }
        self.set_auth_stale(false);
    }

    pub async fn remove_account(
        &self,
        account_id: &str,
    ) -> Result<Option<YtProfile>, InnerTubeError> {
        let _rotation = self.rotation_lock.lock().await;
        let _profiles = crate::commands::extractor::YT_PROFILE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut profiles = crate::commands::extractor::load_yt_profiles(&self.secure);
        if !profiles
            .iter()
            .any(|profile| profile.account_id == account_id)
        {
            return Err(InnerTubeError::InvalidState(
                "Profile not found".to_string(),
            ));
        }
        profiles.retain(|profile| profile.account_id != account_id);
        if let Some(disk) = self.disk.read().ok().and_then(|disk| disk.clone()) {
            disk.cache_delete_identity(account_id);
        }
        self.secure
            .write_yt_profiles(Some(&YtProfile::list_to_json(&profiles)));
        self.secure
            .delete(&crate::commands::extractor::yt_profile_cookie_key(
                account_id,
            ));
        if self.connection().account_id != account_id {
            return Ok(None);
        }
        let generation = self.connection().generation.wrapping_add(1);
        self.set_connection(YtConnection {
            generation,
            ..Default::default()
        });
        self.secure.write_yt_active(None);
        self.secure.write_yt_cookies(None);
        self.auth_store.clear();
        if let Some(store) = self
            .po_tokens
            .as_ref()
            .and_then(|engine| engine.auth_store())
        {
            store.clear();
        }
        if let Ok(mut persisted) = self.persisted_cookies.write() {
            persisted.clear();
        }
        self.clear_account_cache();
        self.set_auth_stale(false);
        Ok(profiles
            .into_iter()
            .filter(|profile| !profile.cookies.is_empty())
            .max_by_key(|profile| profile.last_used_millis))
    }

    pub async fn activate_saved_account(&self, profile: &YtProfile) -> Result<(), InnerTubeError> {
        let _rotation = self.rotation_lock.lock().await;
        let _profiles = crate::commands::extractor::YT_PROFILE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.connection().connected
            || !crate::commands::extractor::load_yt_profiles(&self.secure)
                .iter()
                .any(|saved| {
                    saved.account_id == profile.account_id && saved.cookies == profile.cookies
                })
        {
            return Err(InnerTubeError::InvalidState(
                "account session changed".to_string(),
            ));
        }
        let generation = self.connection().generation.wrapping_add(1);
        self.set_connection(YtConnection {
            connected: true,
            account_id: profile.account_id.clone(),
            session_metadata: profile.session_metadata.clone(),
            cookies: profile.cookies.clone(),
            account_name: profile.account_name.clone(),
            photo_url: profile.photo_url.clone(),
            profile_email: profile.email.clone(),
            active_page_id: profile.active_page_id.clone(),
            webview_profile: profile.webview_profile.clone(),
            connected_at_millis: now_unix_ms(),
            generation,
            credentials_persisted: self.secure.is_persisted(
                &crate::commands::extractor::yt_profile_cookie_key(&profile.account_id),
                &profile.cookies,
            ),
            ..Default::default()
        });
        if let Ok(mut persisted) = self.persisted_cookies.write() {
            *persisted = profile.cookies.clone();
        }
        self.persist_active_pointer();
        self.auth_store.update_cookies(profile.cookies.clone());
        Ok(())
    }

    pub fn logged_in_flag(root: &Value) -> Option<bool> {
        let services = root
            .get("responseContext")?
            .get("serviceTrackingParams")?
            .as_array()?;
        for service in services {
            let Some(params) = service.get("params").and_then(Value::as_array) else {
                continue;
            };
            for param in params {
                if param.get("key").and_then(Value::as_str) == Some("logged_in") {
                    match param.get("value").and_then(Value::as_str) {
                        Some("1") => return Some(true),
                        Some("0") => return Some(false),
                        _ => {}
                    }
                }
            }
        }
        None
    }

    pub fn sign_in_observation(root: &Value) -> SignInObservation {
        match Self::logged_in_flag(root) {
            Some(true) => SignInObservation::SignedIn,
            Some(false) => SignInObservation::SignedOut,
            None => SignInObservation::Unknown,
        }
    }

    fn observe_authenticated_browse(&self, root: &Value) {
        match Self::sign_in_observation(root) {
            SignInObservation::SignedIn => self.set_auth_stale(false),
            SignInObservation::SignedOut => self.set_auth_stale(true),
            SignInObservation::Unknown => {}
        }
    }

    fn cookie_value(&self, name: &str) -> Option<String> {
        let conn = self.connection();
        Self::cookie_value_in(&conn.cookies, name)
    }

    fn cookie_value_in(cookies: &str, name: &str) -> Option<String> {
        for part in cookies.split(';') {
            let Some(idx) = part.find('=') else {
                continue;
            };
            if idx > 0 && part[..idx].trim() == name {
                let val = part[idx + 1..].trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
        None
    }

    fn sapisid(&self) -> Option<String> {
        self.cookie_value("__Secure-3PAPISID")
            .or_else(|| self.cookie_value("SAPISID"))
            .or_else(|| self.cookie_value("APISID"))
    }

    fn cookie_header_value(&self) -> Option<String> {
        let c = self.connection();
        if c.cookies.is_empty() {
            None
        } else {
            Some(c.cookies)
        }
    }

    fn authorization_header_value(&self, origin: Option<&str>) -> Option<String> {
        let conn = self.connection();
        Self::authorization_header_for_cookies(&conn.cookies, origin)
    }

    fn authorization_header_for_cookies(cookies: &str, origin: Option<&str>) -> Option<String> {
        let orig = origin.unwrap_or(MUSIC_ORIGIN);
        let sapisid = Self::cookie_value_in(cookies, "SAPISID");
        let sapisid_1p = Self::cookie_value_in(cookies, "__Secure-1PAPISID");
        let sapisid_3p = Self::cookie_value_in(cookies, "__Secure-3PAPISID");
        if let Some(combined) = AuthCrypto::sapisid_authorization_header(
            sapisid.as_deref(),
            sapisid_1p.as_deref(),
            sapisid_3p.as_deref(),
            orig,
        ) {
            return Some(combined);
        }
        Self::cookie_value_in(cookies, "APISID").map(|ap| AuthCrypto::sapisid_hash(&ap, orig))
    }

    fn playback_auth_scope(&self) -> String {
        let conn = self.connection();
        if !conn.connected {
            return "anonymous".to_string();
        }
        let sapisid = self.sapisid().unwrap_or_else(|| conn.cookies.clone());
        let mut hasher = Sha256::new();
        hasher.update(format!("{sapisid}|{}", conn.active_page_id).as_bytes());
        let bytes = hasher.finalize();
        let digest = hex::encode(&bytes[..8]);
        format!("account:{}:{digest}", conn.connected_at_millis)
    }

    // Web Config Bootstrap

    async fn ensure_config(&self) {
        if self
            .web_config
            .read()
            .map(|g| g.initialized)
            .unwrap_or(false)
        {
            return;
        }
        let _lock = self.config_lock.lock().await;
        if self
            .web_config
            .read()
            .map(|g| g.initialized)
            .unwrap_or(false)
        {
            return;
        }
        self.fetch_web_config().await;
    }

    async fn fetch_web_config(&self) {
        let res = tokio::time::timeout(
            Duration::from_secs(4),
            self.client
                .get(format!("{MUSIC_ORIGIN}/"))
                .header(USER_AGENT, WEB_USER_AGENT)
                // Without consent the page is a consent wall with no VISITOR_DATA (Native sends the same).
                .header(
                    COOKIE,
                    "CONSENT=YES+cb.20210328-17-p0.en+FX+100; SOCS=CAISEwgDEgk0ODE3Nzk3MjQaAmVuIAEaBgiA_LyaBg",
                )
                .send(),
        )
        .await;

        let html = match res {
            Ok(Ok(r)) => r.text().await.unwrap_or_default(),
            _ => String::new(),
        };

        let key = find_config(&html, "INNERTUBE_API_KEY");
        let version = find_config(&html, "INNERTUBE_CONTEXT_CLIENT_VERSION");
        let visitor = find_config(&html, "VISITOR_DATA");

        let snapshot = if let Ok(mut cfg) = self.web_config.write() {
            if let Some(v) = visitor.filter(|s| !s.is_empty()) {
                cfg.visitor_data = Some(v);
            }
            if let Some(k) = key.filter(|s| !s.is_empty()) {
                cfg.api_key = k;
            }
            if let Some(ver) = version.filter(|s| !s.is_empty()) {
                cfg.client_version = ver;
            }
            cfg.initialized = true;
            Some((
                cfg.api_key.clone(),
                cfg.client_version.clone(),
                cfg.visitor_data.clone().unwrap_or_default(),
            ))
        } else {
            None
        };

        if let (Some(disk), Some((api_key, client_version, visitor_data))) =
            (self.current_disk(), snapshot)
        {
            if !visitor_data.is_empty() {
                self.auth_store.update_visitor_data(visitor_data.clone());
            }
            let payload = json!({
                "apiKey": api_key,
                "clientVersion": client_version,
                "visitorData": visitor_data,
                "savedAtMs": now_unix_ms(),
            });
            disk.kv_set("yt_web_config", &payload.to_string());
        }
    }

    fn clear_web_config(&self) {
        if let Ok(mut cfg) = self.web_config.write() {
            cfg.initialized = false;
        }
    }

    fn current_web_config(&self) -> (String, String, Option<String>) {
        self.web_config
            .read()
            .map(|g| {
                (
                    g.api_key.clone(),
                    g.client_version.clone(),
                    g.visitor_data.clone(),
                )
            })
            .unwrap_or_else(|_| {
                (
                    FALLBACK_WEB_KEY.to_string(),
                    FALLBACK_WEB_VERSION.to_string(),
                    None,
                )
            })
    }

    // Request Plumbing

    #[allow(clippy::too_many_arguments)]
    fn build_context(
        &self,
        name: &str,
        version: &str,
        visitor_data: Option<&str>,
        os_name: Option<&str>,
        os_version: Option<&str>,
        device_make: Option<&str>,
        device_model: Option<&str>,
        android_sdk_version: Option<&str>,
        po_token: Option<&str>,
    ) -> Value {
        let mut client_map = Map::new();
        client_map.insert("clientName".to_string(), json!(name));
        client_map.insert("clientVersion".to_string(), json!(version));
        client_map.insert("hl".to_string(), json!(self.hl()));
        client_map.insert("gl".to_string(), json!(self.gl()));

        if let Some(v) = visitor_data.filter(|s| !s.is_empty()) {
            client_map.insert("visitorData".to_string(), json!(v));
        }
        if let Some(v) = os_name.filter(|s| !s.is_empty()) {
            client_map.insert("osName".to_string(), json!(v));
        }
        if let Some(v) = os_version.filter(|s| !s.is_empty()) {
            client_map.insert("osVersion".to_string(), json!(v));
        }
        if let Some(v) = device_make.filter(|s| !s.is_empty()) {
            client_map.insert("deviceMake".to_string(), json!(v));
        }
        if let Some(v) = device_model.filter(|s| !s.is_empty()) {
            client_map.insert("deviceModel".to_string(), json!(v));
        }
        if let Some(v) = android_sdk_version.filter(|s| !s.is_empty()) {
            client_map.insert("androidSdkVersion".to_string(), json!(v));
        }

        let mut root = Map::new();
        root.insert("client".to_string(), Value::Object(client_map));
        if let Some(pot) = po_token.filter(|s| !s.is_empty()) {
            root.insert(
                "serviceIntegrityDimensions".to_string(),
                json!({ "poToken": pot }),
            );
        }
        Value::Object(root)
    }

    fn web_context(&self, version: &str, visitor: Option<&str>) -> Value {
        self.build_context(
            "WEB_REMIX",
            version,
            visitor,
            None,
            None,
            None,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    async fn post_json(
        &self,
        url: &str,
        body: &Value,
        client_name: &str,
        client_version: &str,
        user_agent: &str,
        authenticated: bool,
        origin: Option<&str>,
        referer: Option<&str>,
        visitor_data: Option<&str>,
        max_attempts: usize,
        call_timeout: Option<Duration>,
        page_id: Option<&str>,
    ) -> Result<Value, InnerTubeError> {
        let conn = self.connection();
        self.ensure_config().await;
        if authenticated && !self.is_current_session(&conn) {
            return Err(InnerTubeError::InvalidState("account session changed".to_string()));
        }
        let orig = origin.unwrap_or(if client_name == "WEB_REMIX" {
            MUSIC_ORIGIN
        } else {
            YOUTUBE_ORIGIN
        });
        let ref_owned;
        let ref_val = match referer {
            Some(r) => r,
            None => {
                ref_owned = if client_name == "WEB_REMIX" {
                    format!("{MUSIC_ORIGIN}/")
                } else {
                    format!("{YOUTUBE_ORIGIN}/")
                };
                &ref_owned
            }
        };
        let request_generation = conn.generation;
        let request_connected_at = conn.connected_at_millis;
        let effective_page_id = page_id.unwrap_or(&conn.active_page_id);
        let visitor_data = if authenticated && conn.connected {
            Some(conn.session_metadata.visitor_data.as_str()).filter(|value| !value.is_empty())
        } else {
            visitor_data
        };
        let mut body = body.clone();
        if let Some(visitor) = visitor_data {
            if let Some(client) = body
                .pointer_mut("/context/client")
                .and_then(Value::as_object_mut)
            {
                client.insert("visitorData".to_string(), json!(visitor));
            }
        }
        let sent_cookie = if authenticated && conn.connected && !conn.cookies.is_empty() {
            Some(conn.cookies.clone())
        } else {
            None
        };
        let auth_hdr = if authenticated && conn.connected {
            Self::authorization_header_for_cookies(&conn.cookies, Some(orig))
        } else {
            None
        };
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();

        let timeout = call_timeout.unwrap_or(Duration::from_secs(15));
        let attempts = max_attempts.max(1);
        let hl = self.hl();

        let mut last_err = InnerTubeError::Http(0);
        // Set after a 400 (stale visitor id or a locale InnerTube rejects): resend once, free,
        // with a clean en/US context and no visitor id, like Native's post().
        let mut clean_context_retry = false;
        let mut visitor_data = visitor_data;
        let mut hl = hl;
        let mut attempt = 0;
        while attempt < attempts {
            attempt += 1;
            if authenticated && !self.is_current_session(&conn) {
                return Err(InnerTubeError::InvalidState("account session changed".to_string()));
            }
            let mut req = self
                .client
                .post(url)
                .header("Content-Type", "application/json")
                .header(USER_AGENT, user_agent)
                .header(ORIGIN, orig)
                .header("X-Origin", orig)
                .header(REFERER, ref_val)
                .header("X-Goog-Api-Format-Version", "1")
                .header("X-YouTube-Client-Name", client_id_for_name(client_name))
                .header("X-YouTube-Client-Version", client_version)
                .header("Accept-Language", format!("{hl}, *;q=0.5"))
                .json(&body);

            if let Some(vis) = visitor_data.filter(|s| !s.is_empty()) {
                req = req.header("X-Goog-Visitor-Id", vis);
            }
            if authenticated && conn.connected {
                req = req.header(
                    "X-Goog-AuthUser",
                    conn.session_metadata.session_index.to_string(),
                );
                if let Some(c) = sent_cookie.as_deref() {
                    req = req.header(COOKIE, c);
                }
                if let Some(a) = auth_hdr.as_deref() {
                    req = req.header("Authorization", a);
                }
                if !effective_page_id.is_empty() {
                    req = req.header("X-Goog-PageId", effective_page_id);
                }
            }

            let resp = tokio::time::timeout(timeout, req.send()).await;
            if authenticated && !self.is_current_session(&conn) {
                return Err(InnerTubeError::InvalidState("account session changed".to_string()));
            }
            match resp {
                Ok(Ok(res)) => {
                    let set_cookies: Vec<String> = res
                        .headers()
                        .get_all(reqwest::header::SET_COOKIE)
                        .iter()
                        .filter_map(|v| v.to_str().ok().map(str::to_string))
                        .collect();
                    self.absorb_rotated_cookies(sent_cookie.as_deref(), &set_cookies, &host, &conn)
                        .await;

                    let current = self.connection();
                    if authenticated
                        && conn.connected
                        && (current.generation != request_generation
                            || current.connected_at_millis != request_connected_at)
                    {
                        return Err(InnerTubeError::InvalidState(
                            "account session changed while request was in flight".to_string(),
                        ));
                    }

                    let status = res.status().as_u16();
                    if status >= 200 && status < 300 {
                        let text = res
                            .text()
                            .await
                            .map_err(|error| InnerTubeError::Transport(error.to_string()))?;
                        if authenticated && !self.is_current_session(&conn) {
                            return Err(InnerTubeError::InvalidState("account session changed".to_string()));
                        }
                        let parsed = serde_json::from_str::<Value>(&text)
                            .map_err(|_| InnerTubeError::UnexpectedResponse)?;
                        if clean_context_retry && client_name == "WEB_REMIX" {
                            // YouTube Music isn't offered in this region: every call would 400 first.
                            self.set_gl("US");
                        }
                        return if parsed.is_object() {
                            Ok(parsed)
                        } else {
                            Err(InnerTubeError::UnexpectedResponse)
                        };
                    }

                    if matches!(status, 400 | 403 | 429) {
                        self.clear_web_config();
                    }
                    if status == 400 && !clean_context_retry {
                        clean_context_retry = true;
                        attempt -= 1;
                        visitor_data = None;
                        hl = "en".to_string();
                        if let Some(client) = body
                            .pointer_mut("/context/client")
                            .and_then(Value::as_object_mut)
                        {
                            client.remove("visitorData");
                            client.insert("hl".to_string(), json!("en"));
                            client.insert("gl".to_string(), json!("US"));
                        }
                        continue;
                    }
                    let transient = status == 408 || status == 429 || status >= 500;
                    if attempt >= attempts || !transient {
                        return Err(InnerTubeError::Http(status));
                    }
                    last_err = InnerTubeError::Http(status);
                }
                Ok(Err(e)) => {
                    let transient = e.is_timeout() || e.is_connect();
                    if attempt >= attempts || !transient {
                        return Err(InnerTubeError::Transport(e.to_string()));
                    }
                    last_err = InnerTubeError::Transport(e.to_string());
                }
                Err(_) => {
                    if attempt >= attempts {
                        return Err(InnerTubeError::Transport("request timed out".to_string()));
                    }
                    last_err = InnerTubeError::Transport("request timed out".to_string());
                }
            }

            let backoff_ms = 250u64 * (1u64 << (attempt - 1));
            let jitter_ms = rand::thread_rng().gen_range(0..=180u64);
            tokio::time::sleep(Duration::from_millis(backoff_ms + jitter_ms)).await;
        }

        Err(last_err)
    }

    // Account Surfaces (Liked / History / Playlists / Identity / Channels)

    pub async fn fetch_liked_songs(
        &self,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        self.fetch_library_tracks(LIKED_BROWSE_ID, limit).await
    }

    pub async fn like_video(&self, video_id: &str) -> bool {
        self.set_video_liked(video_id, true).await
    }

    pub async fn remove_video_like(&self, video_id: &str) -> bool {
        self.set_video_liked(video_id, false).await
    }

    async fn set_video_liked(&self, video_id: &str, liked: bool) -> bool {
        let clean = video_id.trim();
        if clean.is_empty() || !self.connection().connected {
            return false;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let endpoint = if liked {
            LIKE_ENDPOINT
        } else {
            REMOVE_LIKE_ENDPOINT
        };
        let url = format!("{MUSIC_API}/{endpoint}?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.build_context("WEB_REMIX", &client_ver, visitor.as_deref(), None, None, None, None, None, None),
            "target": { "videoId": clean },
        });
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            true,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
        .is_ok()
    }

    /// File a play in the account's YouTube Music watch history (LastWave Desktop
    /// `recordWatchHistory` parity). The history-registering URL is the
    /// `playbackTracking.videostatsPlaybackUrl` minted by an *authenticated* WEB_REMIX
    /// player call (anonymous bases are accepted but filed nowhere); it is pinged once
    /// with `ver=2&c=WEB_REMIX&cpn=…`. Falls back to the forged web `watchtime` GET.
    /// Fail-soft: never disturbs playback. True when YouTube answered 2xx.
    /// Files a play in the account's YouTube history. User uploads and non-music videos are left
    /// out: LastWave picks those itself when a song has no official upload, and YouTube would
    /// build recommendations from videos the listener never chose.
    pub async fn record_watch_history(
        &self,
        video_id: &str,
        watched_secs: u64,
        duration_secs: u64,
    ) -> bool {
        let conn = self.connection();
        let video_id = video_id.trim();
        if !conn.connected || video_id.is_empty() || watched_secs < 15 {
            return false;
        }
        let Some(cookie) = self.cookie_header_value() else {
            return false;
        };
        self.ensure_config().await;
        let (api_key, client_ver, _) = self.current_web_config();
        let visitor = Some(conn.session_metadata.visitor_data.clone());

        // shortcut: no poToken retry when the bare player call yields no base (Flutter mints one); forged fallback covers it.
        let player_url = format!("{MUSIC_API}/player?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        let player = self
            .post_json(
                &player_url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                visitor.as_deref(),
                1,
                None,
                None,
            )
            .await
            .ok();
        let video_type = match player
            .as_ref()
            .and_then(|root| root.pointer("/videoDetails/musicVideoType"))
            .and_then(Value::as_str)
        {
            Some(kind) => Some(kind.to_string()),
            None => self.fetch_music_video_type(video_id).await,
        };
        if !counts_as_music(video_type.as_deref()) {
            return false;
        }
        let base = player
            .and_then(|root| {
                let raw = root.get("playbackTracking")?.get("videostatsPlaybackUrl")?;
                let s = raw
                    .get("baseUrl")
                    .and_then(Value::as_str)
                    .or_else(|| raw.as_str())?;
                let u = Url::parse(s).ok()?;
                (u.host_str()?.contains("youtube.com") && u.path().starts_with("/api/stats/"))
                    .then_some(u)
            });

        let cpn: String = {
            const CHARS: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut r = rand::thread_rng();
            (0..16)
                .map(|_| CHARS[r.gen_range(0..CHARS.len())] as char)
                .collect()
        };
        let watch_page = format!("{MUSIC_ORIGIN}/watch?v={video_id}");
        let url = match base {
            Some(mut u) => {
                // Minted query untouched plus ver/c/cpn (Android YtMusicHistorySyncManager shape).
                let mut pairs: Vec<(String, String)> = u
                    .query_pairs()
                    .filter(|(k, _)| !matches!(k.as_ref(), "ver" | "c" | "cpn"))
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                if !pairs.iter().any(|(k, _)| k == "referrer") {
                    pairs.push(("referrer".into(), watch_page.clone()));
                }
                pairs.extend([
                    ("ver".into(), "2".into()),
                    ("c".into(), "WEB_REMIX".into()),
                    ("cpn".into(), cpn),
                ]);
                u.query_pairs_mut().clear().extend_pairs(pairs);
                u
            }
            None => {
                let et = watched_secs.to_string();
                let len = if duration_secs > 0 {
                    duration_secs
                } else {
                    watched_secs
                }
                .to_string();
                let cl = rand::thread_rng()
                    .gen_range(100_000_000u32..1_000_000_000)
                    .to_string();
                let hl_stat = self.hl().replace('-', "_");
                let gl_stat = self.gl();
                let Ok(u) = Url::parse_with_params(
                    &format!("{MUSIC_ORIGIN}/api/stats/watchtime"),
                    &[
                        ("ns", "yt"),
                        ("el", "detailpage"),
                        ("cpn", cpn.as_str()),
                        ("st", "0"),
                        ("et", et.as_str()),
                        ("cmt", et.as_str()),
                        ("rt", et.as_str()),
                        ("state", "playing"),
                        ("len", len.as_str()),
                        ("docid", video_id),
                        ("fmt", "0"),
                        ("fs", "0"),
                        ("cl", cl.as_str()),
                        ("volume", "100"),
                        ("c", "WEB_REMIX"),
                        ("cver", client_ver.as_str()),
                        ("cplayer", "UNIPLAYER"),
                        ("cos", "Windows"),
                        ("cosver", "10.0"),
                        ("cplatform", "DESKTOP"),
                        ("hl", hl_stat.as_str()),
                        ("cr", gl_stat.as_str()),
                        ("muted", "0"),
                        ("referrer", watch_page.as_str()),
                    ],
                ) else {
                    return false;
                };
                u
            }
        };

        let now_ms = Utc::now().timestamp_millis().to_string();
        let mut req = self
            .client
            .get(url)
            .header(USER_AGENT, WEB_USER_AGENT)
            .header(ORIGIN, MUSIC_ORIGIN)
            .header(REFERER, &watch_page)
            .header(COOKIE, cookie)
            .header("X-YouTube-Client-Name", client_id_for_name("WEB_REMIX"))
            .header("X-YouTube-Client-Version", &client_ver)
            .header("X-Goog-Event-Time", &now_ms)
            .header("X-Goog-Request-Time", &now_ms)
            .header(
                "X-Goog-AuthUser",
                conn.session_metadata.session_index.to_string(),
            );
        if let Some(v) = visitor.as_deref().filter(|s| !s.is_empty()) {
            req = req.header("X-Goog-Visitor-Id", v);
        }
        // Brand channels: without the page id the play lands on the main channel's history.
        if !conn.active_page_id.is_empty() {
            req = req.header("X-Goog-PageId", &conn.active_page_id);
        }
        matches!(
            tokio::time::timeout(Duration::from_secs(10), req.send()).await,
            Ok(Ok(res)) if res.status().is_success()
        )
    }

    /// Follow / unfollow an artist: subscribe the signed-in account to the artist's channel
    /// (YouTube Music's Subscribe button, `subscription/subscribe|unsubscribe`).
    pub async fn set_channel_subscribed(&self, channel_id: &str, subscribed: bool) -> bool {
        let clean = channel_id.trim();
        if clean.is_empty() || !self.connection().connected {
            return false;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let endpoint = if subscribed {
            "subscription/subscribe"
        } else {
            "subscription/unsubscribe"
        };
        let url = format!("{MUSIC_API}/{endpoint}?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "channelIds": [clean],
        });
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            true,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
        .is_ok()
    }

    pub async fn fetch_yt_history(
        &self,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        self.fetch_library_tracks(HISTORY_BROWSE_ID, limit).await
    }

    async fn fetch_library_tracks(
        &self,
        browse_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        if !self.connection().connected {
            return Err(InnerTubeError::SignedOut);
        }
        let root = match self.browse_root(browse_id, true).await {
            Ok(root) if Self::sign_in_observation(&root) != SignInObservation::Unknown => root,
            Ok(_) | Err(InnerTubeError::UnexpectedResponse) => {
                self.verify_connection(false).await?;
                self.browse_root(browse_id, true).await?
            }
            Err(error) => return Err(error),
        };
        Self::validate_library_response(&root)?;
        let (tracks, _) = self
            .collect_browse_song_pages(&root, Some(limit), true)
            .await?;
        if tracks.is_empty() {
            let mut rows = Vec::new();
            collect_objects(&root, "musicResponsiveListItemRenderer", &mut rows);
            if !rows.is_empty() {
                return Err(InnerTubeError::UnexpectedResponse);
            }
        }
        Ok(tracks)
    }

    fn validate_library_response(root: &Value) -> Result<(), InnerTubeError> {
        if Self::sign_in_observation(root) == SignInObservation::SignedOut {
            return Err(InnerTubeError::SignedOut);
        }
        let mut shelves = Vec::new();
        for renderer in [
            "musicPlaylistShelfRenderer",
            "musicShelfRenderer",
            "messageRenderer",
            "musicDescriptionShelfRenderer",
        ] {
            collect_objects(root, renderer, &mut shelves);
        }
        if root.get("error").is_some()
            || shelves.is_empty()
            || Self::sign_in_observation(root) != SignInObservation::SignedIn
        {
            return Err(InnerTubeError::UnexpectedResponse);
        }
        Ok(())
    }

    pub async fn fetch_account_playlists(&self) -> Vec<YouTubePlaylistSummary> {
        self.fetch_account_playlists_or_null()
            .await
            .unwrap_or_default()
    }

    pub async fn fetch_account_playlists_or_null(&self) -> Option<Vec<YouTubePlaylistSummary>> {
        if !self.connection().connected {
            return None;
        }
        self.ensure_config().await;
        let root = self
            .browse_root(LIBRARY_PLAYLISTS_BROWSE_ID, true)
            .await
            .ok()?;
        self.observe_authenticated_browse(&root);
        let mut parsed = self.parse_playlist_renderers(&root);
        let mut seen_ids: HashSet<String> = parsed.iter().map(|p| p.id.clone()).collect();
        let mut seen_tokens: HashSet<String> = HashSet::new();
        let mut token = self.library_grid_token(&root);
        for _ in 0..20 {
            let Some(tok) = token.take() else {
                break;
            };
            if !seen_tokens.insert(tok.clone()) {
                break;
            }
            let Ok(next) = self.browse_continuation(&tok, true).await else {
                break;
            };
            for p in self.parse_playlist_renderers(&next) {
                if seen_ids.insert(p.id.clone()) {
                    parsed.push(p);
                }
            }
            token = self.library_grid_token(&next);
        }
        Some(
            parsed
                .into_iter()
                .filter(|p| {
                    !p.id.starts_with("UC")
                        && !p.id.starts_with("MPRE")
                        && !Self::is_liked_music_id(&p.id)
                })
                .collect(),
        )
    }

    fn library_grid_token(&self, page: &Value) -> Option<String> {
        let mut grids = Vec::new();
        collect_objects(page, "gridRenderer", &mut grids);
        collect_objects(page, "gridContinuation", &mut grids);
        for grid in grids {
            if let Some(conts) = grid.get("continuations") {
                if let Some(tok) = find_string(conts, "continuation") {
                    if !tok.is_empty() {
                        return Some(tok);
                    }
                }
            }
        }
        let mut items = Vec::new();
        collect_objects(page, "continuationItemRenderer", &mut items);
        for item in items {
            if let Some(tok) = find_string(&Value::Object(item), "token") {
                if !tok.is_empty() {
                    return Some(tok);
                }
            }
        }
        None
    }

    fn clear_account_cache(&self) {
        if let Ok(mut guard) = self.account_caches.write() {
            guard.clear();
        }
    }

    fn cached_account(&self, page_id: &str) -> Option<YtAccount> {
        let now_ms = now_unix_ms();
        if let Ok(guard) = self.account_caches.read() {
            if let Some(entry) = guard.get(page_id) {
                if now_ms.saturating_sub(entry.fetched_at_ms) <= 3_600_000 {
                    return Some(entry.account.clone());
                }
            }
        }
        if let Ok(mut guard) = self.account_caches.write() {
            guard.remove(page_id);
        }
        None
    }

    pub async fn fetch_account_info(
        &self,
        force_refresh: bool,
        page_id: &str,
    ) -> Option<YtAccount> {
        if !self.connection().connected {
            return None;
        }
        if !force_refresh {
            if let Some(hit) = self.cached_account(page_id) {
                return Some(hit);
            }
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let mut merged = YtAccount::default();

        for (api, origin) in [(MUSIC_API, MUSIC_ORIGIN), (YOUTUBE_API, YOUTUBE_ORIGIN)] {
            let url = format!("{api}/account/account_menu?key={api_key}&prettyPrint=false");
            let body = json!({ "context": self.web_context(&client_ver, visitor.as_deref()) });
            let ref_url = format!("{origin}/");
            let Ok(root) = self
                .post_json(
                    &url,
                    &body,
                    "WEB_REMIX",
                    &client_ver,
                    WEB_USER_AGENT,
                    true,
                    Some(origin),
                    Some(&ref_url),
                    None,
                    2,
                    None,
                    Some(page_id),
                )
                .await
            else {
                continue;
            };
            let account = self.parse_account(&root);
            if merged.name.is_empty() && !account.name.is_empty() {
                merged.name = account.name;
            }
            if merged.handle.is_empty() && !account.handle.is_empty() {
                merged.handle = account.handle;
            }
            if merged.email.is_empty() && !account.email.is_empty() {
                merged.email = account.email;
            }
            if merged.photo_url.is_empty() && !account.photo_url.is_empty() {
                merged.photo_url = account.photo_url;
            }
            if !merged.name.is_empty() && !merged.photo_url.is_empty() && !merged.handle.is_empty()
            {
                break;
            }
        }

        if merged.is_empty() {
            return None;
        }
        if let Ok(mut guard) = self.account_caches.write() {
            guard.insert(
                page_id.to_string(),
                AccountCacheEntry {
                    account: merged.clone(),
                    fetched_at_ms: now_unix_ms(),
                },
            );
        }
        Some(merged)
    }

    fn parse_account(&self, root: &Value) -> YtAccount {
        let mut active = Vec::new();
        let mut generic = Vec::new();
        let mut items = Vec::new();
        collect_objects(root, "activeAccountHeaderRenderer", &mut active);
        collect_objects(root, "accountHeader", &mut generic);
        collect_objects(root, "accountItemRenderer", &mut items);

        let handle = self.channel_handle_text(root);
        let mut name_only: Option<YtAccount> = None;

        for h in active.into_iter().chain(generic).chain(items) {
            let name = h
                .get("accountName")
                .and_then(|n| n.get("runs"))
                .and_then(runs_text)
                .unwrap_or_default()
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let photo = self.account_photo(&h);
            let email = account_email(&h);
            if !photo.is_empty() {
                return YtAccount {
                    name,
                    handle,
                    email,
                    photo_url: photo,
                };
            }
            if name_only.is_none() {
                name_only = Some(YtAccount {
                    name,
                    handle: handle.clone(),
                    email,
                    photo_url: String::new(),
                });
            }
        }
        name_only.unwrap_or_default()
    }

    fn channel_handle_text(&self, root: &Value) -> String {
        let mut handles = Vec::new();
        collect_objects(root, "channelHandle", &mut handles);
        for h in handles {
            if let Some(hit) = search_handle_text(&Value::Object(h)) {
                return hit;
            }
        }
        String::new()
    }

    fn account_photo(&self, h: &Map<String, Value>) -> String {
        match h.get("accountPhoto") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(node) => extract_thumbnails_url(node).unwrap_or_default(),
            None => String::new(),
        }
    }

    pub async fn resolve_identity_for(&self, cookies: &str, page_id: &str) -> Option<YtAccount> {
        let normalized = Self::normalize_cookies(cookies).ok()?;
        let candidate = self.candidate_api(YtConnection {
            connected: true,
            cookies: normalized,
            connected_at_millis: now_unix_ms(),
            active_page_id: page_id.to_string(),
            ..Default::default()
        });
        candidate.bootstrap_session_metadata().await.ok()?;
        candidate.fetch_account_info(true, page_id).await
    }

    pub async fn fetch_channels_for(&self, cookies: &str) -> Vec<YtChannel> {
        let Ok(normalized) = Self::normalize_cookies(cookies) else {
            return Vec::new();
        };
        let candidate = self.candidate_api(YtConnection {
            connected: true,
            cookies: normalized,
            connected_at_millis: now_unix_ms(),
            ..Default::default()
        });
        if candidate.bootstrap_session_metadata().await.is_err() {
            return Vec::new();
        }
        candidate.fetch_available_channels().await
    }

    pub async fn fetch_available_channels(&self) -> Vec<YtChannel> {
        let conn = self.connection();
        if !conn.connected {
            return Vec::new();
        }
        self.ensure_config().await;
        if self.connection().generation != conn.generation {
            return Vec::new();
        }
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/account/accounts_list?key={api_key}&prettyPrint=false");
        let body = json!({ "context": self.web_context(&client_ver, visitor.as_deref()) });
        let referer = format!("{MUSIC_ORIGIN}/");
        let Ok(decoded) = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                Some(MUSIC_ORIGIN),
                Some(&referer),
                visitor.as_deref(),
                2,
                Some(Duration::from_secs(8)),
                Some(""),
            )
            .await
        else {
            return Vec::new();
        };
        if self.connection().generation != conn.generation {
            return Vec::new();
        }
        self.parse_switcher_channels(&decoded)
    }

    fn parse_switcher_channels(&self, root: &Value) -> Vec<YtChannel> {
        let mut items = Vec::new();
        collect_objects(root, "accountItem", &mut items);
        let listed: Vec<(bool, Option<String>, YtChannel)> = items
            .into_iter()
            .filter_map(|item| {
                let page_id = switcher_page_id(&item);
                let owner = switcher_datasync_owner(&item);
                let name_node = item.get("accountName");
                let name = name_node
                    .and_then(|n| n.get("runs"))
                    .and_then(runs_text)
                    .or_else(|| name_node.and_then(runs_text))
                    .or_else(|| {
                        name_node
                            .and_then(|n| n.get("simpleText"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let handle = switcher_handle(&item);
                if name.is_empty() && handle.is_empty() {
                    return None;
                }
                Some((
                    item.get("isSelected")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    owner,
                    YtChannel {
                        page_id,
                        name,
                        handle,
                        photo_url: self.account_photo(&item),
                    },
                ))
            })
            .collect();

        let Some((_, selected_owner, _)) = listed
            .iter()
            .find(|(selected, _, _)| *selected)
        else {
            return Vec::new();
        };
        let selected_owner = selected_owner.clone();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (selected, owner, channel) in listed {
            let belongs_to_selected_account = match (selected_owner.as_deref(), owner.as_deref()) {
                (Some(selected), Some(channel)) => selected == channel,
                _ => false,
            };
            if (selected || belongs_to_selected_account)
                && seen.insert(channel.page_id.clone())
            {
                out.push(channel);
            }
        }
        out.sort_by_key(|channel| !channel.is_main());
        out
    }

    // Search

    pub async fn search_songs(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        self.search_with_filter(query, SONGS_SEARCH_FILTER, limit)
            .await
    }

    pub async fn search_videos(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        self.search_with_filter(query, VIDEOS_SEARCH_FILTER, limit)
            .await
    }

    /// One search request. An error or an answer without results is asked once more, as the
    /// signed-in account when there is one: YouTube can refuse anonymous search on a network
    /// where the account's own Home still loads.
    async fn search_root(&self, query: &str, params: Option<&str>) -> Result<Value, InnerTubeError> {
        let first = self.search_attempt(query, params, false).await;
        if first.as_ref().is_ok_and(has_search_results) {
            return first;
        }
        if let Err(err) = &first {
            DiagnosticsLog::info(&format!("search failed, retrying: {err}"));
        }
        match self.search_attempt(query, params, true).await {
            Ok(root) if first.is_err() || has_search_results(&root) => Ok(root),
            _ => first,
        }
    }

    async fn search_attempt(
        &self,
        query: &str,
        params: Option<&str>,
        retry: bool,
    ) -> Result<Value, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/search?key={api_key}&prettyPrint=false");
        let mut body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref().filter(|_| !retry)),
            "query": query,
        });
        if let Some(params) = params {
            body["params"] = json!(params);
        }
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            retry && self.connection().connected,
            None,
            None,
            None,
            1,
            Some(Duration::from_secs(8)),
            None,
        )
        .await
    }

    async fn search_with_filter(
        &self,
        query: &str,
        params: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.search_root(q, Some(params)).await?;
        Ok(self
            .parse_song_renderers(&root)
            .into_iter()
            .take(limit)
            .collect())
    }

    pub async fn search_mixed(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.search_root(q, None).await?;
        Ok(self
            .parse_song_renderers(&root)
            .into_iter()
            .take(limit)
            .collect())
    }

    /// YouTube Music's own Top result for `query` (the card above an unfiltered search).
    pub async fn search_top_result(
        &self,
        query: &str,
    ) -> Result<Option<YouTubeTopResult>, InnerTubeError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(None);
        }
        let root = self.search_root(q, None).await?;
        Ok(parse_top_result(&root))
    }

    pub async fn search_artists(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        self.search_entities(
            query,
            YouTubeEntityKind::Artist,
            ARTIST_SEARCH_FILTER,
            limit,
        )
        .await
    }

    pub async fn search_albums(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        self.search_entities(query, YouTubeEntityKind::Album, ALBUM_SEARCH_FILTER, limit)
            .await
    }

    async fn search_entities(
        &self,
        query: &str,
        kind: YouTubeEntityKind,
        filter: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.search_root(q, Some(filter)).await?;
        Ok(self
            .parse_entity_renderers(&root, kind)
            .into_iter()
            .take(limit)
            .collect())
    }

    pub async fn search_playlists(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<YouTubePlaylistSummary>, InnerTubeError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.search_root(q, Some(PLAYLIST_SEARCH_FILTER)).await?;
        Ok(self
            .parse_playlist_renderers(&root)
            .into_iter()
            .take(limit)
            .collect())
    }

    pub async fn get_suggestions(&self, query: &str) -> Vec<String> {
        let q = query.trim();
        if q.chars().count() < 2 {
            return Vec::new();
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url =
            format!("{MUSIC_API}/music/get_search_suggestions?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "input": q,
        });
        let Ok(root) = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
        else {
            return Vec::new();
        };

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        fn walk(node: &Value, out: &mut Vec<String>, seen: &mut HashSet<String>) {
            match node {
                Value::Object(obj) => {
                    let endpoint = obj.get("searchEndpoint").or_else(|| {
                        obj.get("navigationEndpoint")
                            .and_then(|n| n.get("searchEndpoint"))
                    });
                    if let Some(Value::Object(ep)) = endpoint {
                        let text = val_str(ep.get("query")).trim().to_string();
                        if !text.is_empty() && seen.insert(text.to_lowercase()) {
                            out.push(text);
                        }
                    }
                    for v in obj.values() {
                        walk(v, out, seen);
                    }
                }
                Value::Array(arr) => {
                    for v in arr {
                        walk(v, out, seen);
                    }
                }
                _ => {}
            }
        }
        walk(root.get("contents").unwrap_or(&root), &mut out, &mut seen);
        out
    }

    // Browse (Home / Artist / Songs / Album / Related / Details)

    pub async fn fetch_home_shelves(
        &self,
        max_shelves: usize,
        max_items_per_shelf: usize,
        max_pages: usize,
        authenticated: bool,
    ) -> Vec<YtHomeShelf> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": HOME_BROWSE_ID,
        });
        let Ok(root) = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                authenticated,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
        else {
            return Vec::new();
        };

        let mut shelves = self.parse_home_shelves(&root, max_shelves, max_items_per_shelf);
        let mut page = root;
        let mut seen_tokens = HashSet::new();
        for _ in 1..max_pages {
            if shelves.len() >= max_shelves {
                break;
            }
            let Some(token) = self.home_continuation_token(&page) else {
                break;
            };
            if !seen_tokens.insert(token.clone()) {
                break;
            }
            let Ok(next_page) = self.browse_continuation(&token, authenticated).await else {
                break;
            };
            let rem = max_shelves.saturating_sub(shelves.len());
            shelves.extend(self.parse_home_shelves(&next_page, rem, max_items_per_shelf));
            page = next_page;
        }
        shelves
    }

    async fn browse_with_params(
        &self,
        browse_id: &str,
        params: Option<&str>,
    ) -> Result<Value, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let mut body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        if let Some(p) = params.filter(|s| !s.is_empty()) {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("params".to_string(), json!(p));
            }
        }
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            true,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
    }

    pub async fn fetch_artist_page(
        &self,
        browse_id: &str,
        mut on_update: impl FnMut(YtArtistPageUpdate) + Send,
    ) -> Option<YtArtistPage> {
        let bid = browse_id.trim();
        if bid.is_empty() {
            return None;
        }
        let root = self.browse_with_params(bid, None).await.ok()?;
        let (mut page, continuations) = self.parse_artist_page(&root);
        drop(root);

        if continuations.is_empty() {
            return if page.name.is_empty() && page.songs.is_empty() && page.shelves.is_empty() {
                None
            } else {
                Some(page)
            };
        }

        on_update(YtArtistPageUpdate::Preview(page.clone()));
        let mut pending = stream::iter(continuations)
            .map(|continuation| self.expand_artist_shelf(continuation))
            .buffer_unordered(4);

        while let Some(update) = pending.next().await {
            match update {
                Some(ArtistExpansion::Songs(songs)) if songs.len() > page.songs.len() => {
                    page.songs = songs;
                    on_update(YtArtistPageUpdate::Songs(page.songs.clone()));
                }
                Some(ArtistExpansion::Shelf { index, entities })
                    if entities.len() > page.shelves[index].entities.len() =>
                {
                    page.shelves[index].entities = entities;
                    on_update(YtArtistPageUpdate::Shelf {
                        index,
                        shelf: page.shelves[index].clone(),
                    });
                }
                _ => {}
            }
        }

        if page.name.is_empty() && page.songs.is_empty() && page.shelves.is_empty() {
            None
        } else {
            Some(page)
        }
    }

    fn parse_artist_page(&self, root: &Value) -> (YtArtistPage, Vec<ArtistContinuation>) {
        let header = root.get("header").and_then(|header| {
            [
                "musicImmersiveHeaderRenderer",
                "musicVisualHeaderRenderer",
                "musicDetailHeaderRenderer",
                "musicResponsiveHeaderRenderer",
                "musicHeaderRenderer",
            ]
            .into_iter()
            .find_map(|key| header.get(key))
        });
        let text_of = |value: &Value| {
            value
                .get("runs")
                .and_then(runs_text)
                .or_else(|| {
                    value
                        .get("simpleText")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        let name = header
            .and_then(|header| header.get("title"))
            .and_then(text_of)
            .unwrap_or_default();
        let description = header
            .and_then(|header| header.get("description"))
            .and_then(text_of)
            .unwrap_or_default();
        let monthly_listeners = header
            .and_then(|header| {
                header
                    .get("monthlyListenerCount")
                    .and_then(text_of)
                    .or_else(|| header.get("subtitle").and_then(text_of))
                    .or_else(|| {
                        header
                            .get("subscriptionButton")
                            .and_then(|b| b.get("subscribeButtonRenderer"))
                            .and_then(|s| s.get("subscriberCountText"))
                            .and_then(text_of)
                    })
            })
            .unwrap_or_default();
        let banner_url = header
            .and_then(|header| header.get("thumbnail"))
            .and_then(original_thumbnail_url)
            .map(|url| {
                if url.starts_with("//") {
                    format!("https:{url}")
                } else {
                    url.to_owned()
                }
            })
            .unwrap_or_default();
        let subscribe = header
            .and_then(|header| header.get("subscriptionButton"))
            .and_then(|b| b.get("subscribeButtonRenderer"));
        let mut page = YtArtistPage {
            name,
            description,
            monthly_listeners,
            banner_url,
            channel_id: subscribe
                .and_then(|s| s.get("channelId"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            subscribed: subscribe
                .and_then(|s| s.get("subscribed"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ..Default::default()
        };
        let mut continuations = Vec::new();
        let mut section_lists = Vec::new();
        collect_objects(root, "sectionListRenderer", &mut section_lists);

        for list in section_lists {
            let Some(contents) = list.get("contents").and_then(Value::as_array) else {
                continue;
            };
            for section in contents.iter().filter_map(Value::as_object) {
                if let Some(song_shelf) =
                    section.get("musicShelfRenderer").filter(|v| v.is_object())
                {
                    if page.songs.is_empty() {
                        page.songs = self.parse_song_renderers(song_shelf);
                    }
                    let more = song_shelf
                        .get("title")
                        .and_then(first_browse_endpoint)
                        .or_else(|| {
                            song_shelf
                                .get("bottomEndpoint")
                                .and_then(first_browse_endpoint)
                        });
                    if let Some(request) =
                        more.and_then(|endpoint| ArtistContinuation::new(endpoint, None))
                    {
                        continuations.push(request);
                    }
                    continue;
                }

                let Some(shelf) = self.parse_home_section(section, 500) else {
                    continue;
                };
                if !shelf.is_renderable() {
                    continue;
                }
                if shelf.is_card_shelf() {
                    let more = section
                        .get("musicCarouselShelfRenderer")
                        .and_then(Value::as_object)
                        .and_then(more_endpoint_of_carousel);
                    if let Some(request) = more.and_then(|endpoint| {
                        ArtistContinuation::new(endpoint, Some(page.shelves.len()))
                    }) {
                        continuations.push(request);
                    }
                }
                page.shelves.push(shelf);
            }
        }
        (page, continuations)
    }

    async fn expand_artist_shelf(
        &self,
        continuation: ArtistContinuation,
    ) -> Option<ArtistExpansion> {
        let browse_id = &continuation.browse_id;
        let params = continuation.params.as_deref();
        let Some(index) = continuation.shelf_index else {
            return self
                .browse_songs(browse_id, params, Some(500))
                .await
                .ok()
                .map(ArtistExpansion::Songs);
        };
        let grid = self.browse_with_params(browse_id, params).await.ok()?;
        let mut cards = Vec::new();
        collect_objects(&grid, "musicTwoRowItemRenderer", &mut cards);
        let entities = cards
            .iter()
            .filter_map(|card| {
                let id = card
                    .get("navigationEndpoint")?
                    .get("browseEndpoint")?
                    .get("browseId")?
                    .as_str()?;
                if id.is_empty() || Self::is_liked_music_id(id) {
                    return None;
                }
                self.parse_two_row_entity(card, Self::kind_for_browse_id(id))
            })
            .collect();
        Some(ArtistExpansion::Shelf { index, entities })
    }

    pub fn kind_for_browse_id(browse_id: &str) -> YouTubeEntityKind {
        if browse_id.starts_with("UC") {
            return YouTubeEntityKind::Artist;
        }
        let bare = browse_id.strip_prefix("VL").unwrap_or(browse_id);
        if bare.starts_with("PL") {
            return YouTubeEntityKind::Playlist;
        }
        if bare.starts_with("RD") {
            return YouTubeEntityKind::Mix;
        }
        YouTubeEntityKind::Album
    }

    pub fn is_liked_music_id(id: &str) -> bool {
        id.strip_prefix("VL").unwrap_or(id) == "LM"
    }

    pub fn parse_home_shelves(
        &self,
        root: &Value,
        max_shelves: usize,
        max_items_per_shelf: usize,
    ) -> Vec<YtHomeShelf> {
        if max_shelves == 0 {
            return Vec::new();
        }
        let mut shelves = Vec::new();
        let mut section_lists = Vec::new();
        collect_objects(root, "sectionListRenderer", &mut section_lists);
        collect_objects(root, "sectionListContinuation", &mut section_lists);
        for list in section_lists {
            let Some(contents) = list.get("contents").and_then(Value::as_array) else {
                continue;
            };
            for section in contents {
                let Some(sec_obj) = section.as_object() else {
                    continue;
                };
                if let Some(shelf) = self.parse_home_section(sec_obj, max_items_per_shelf) {
                    if shelf.is_renderable() {
                        shelves.push(shelf);
                        if shelves.len() >= max_shelves {
                            return shelves;
                        }
                    }
                }
            }
        }
        shelves
    }

    fn parse_home_section(
        &self,
        section: &Map<String, Value>,
        max_items_per_shelf: usize,
    ) -> Option<YtHomeShelf> {
        let mut section = Value::Object(section.clone());
        drop_adult_uploads(&mut section);
        let section = section.as_object()?;
        if let Some(song_shelf) = section.get("musicShelfRenderer").filter(|v| v.is_object()) {
            let tracks: Vec<YouTubeMusicTrack> = self
                .parse_song_renderers(song_shelf)
                .into_iter()
                .take(max_items_per_shelf)
                .collect();
            if tracks.is_empty() {
                return None;
            }
            return Some(YtHomeShelf {
                title: home_shelf_title(song_shelf.get("title"))
                    .unwrap_or_else(|| "Songs".to_string()),
                tracks,
                ..Default::default()
            });
        }

        // Mood/genre category pages use gridRenderer (items + gridHeaderRenderer) for the same cards.
        if let Some(carousel) = section
            .get("musicCarouselShelfRenderer")
            .or_else(|| section.get("gridRenderer"))
            .and_then(Value::as_object)
        {
            let mut title: Option<String> = None;
            let mut subtitle = String::new();
            if let Some(header) = carousel.get("header").and_then(Value::as_object) {
                for key in [
                    "musicCarouselShelfBasicHeaderRenderer",
                    "musicDetailHeaderRenderer",
                    "gridHeaderRenderer",
                ] {
                    let Some(h) = header.get(key) else {
                        continue;
                    };
                    if title.is_none() {
                        title = home_shelf_title(h.get("title"));
                    }
                    if subtitle.is_empty() {
                        subtitle = home_shelf_title(h.get("straplineTextOne"))
                            .or_else(|| home_shelf_title(h.get("straplineTextTwo")))
                            .unwrap_or_default();
                    }
                }
            }

            let carousel_contents = carousel
                .get("contents")
                .or_else(|| carousel.get("items"))
                .unwrap_or(&Value::Null);
            let mut row_items = Vec::new();
            collect_objects(
                carousel_contents,
                "musicResponsiveListItemRenderer",
                &mut row_items,
            );
            if !row_items.is_empty() {
                let rows: Vec<YouTubeMusicTrack> = self
                    .parse_song_renderers(carousel_contents)
                    .into_iter()
                    .take(max_items_per_shelf)
                    .collect();
                if rows.is_empty() {
                    return None;
                }
                return Some(YtHomeShelf {
                    title: title.unwrap_or_default(),
                    subtitle,
                    tracks: rows,
                    ..Default::default()
                });
            }

            let mut entities = Vec::new();
            let mut track_cards = Vec::new();
            if let Some(contents) = carousel_contents.as_array() {
                for item in contents {
                    let Some(two_row) = item
                        .get("musicTwoRowItemRenderer")
                        .and_then(Value::as_object)
                    else {
                        continue;
                    };
                    let browse_id = two_row
                        .get("navigationEndpoint")
                        .and_then(|n| n.get("browseEndpoint"))
                        .and_then(|b| b.get("browseId"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !browse_id.is_empty() {
                        if let Some(entity) =
                            self.parse_two_row_entity(two_row, Self::kind_for_browse_id(browse_id))
                        {
                            if !Self::is_liked_music_id(&entity.browse_id)
                                && !Self::is_liked_music_id(&entity.playlist_id)
                            {
                                entities.push(entity);
                            }
                        }
                    } else {
                        let watch = two_row
                            .get("navigationEndpoint")
                            .and_then(|n| n.get("watchEndpoint"));
                        let watch_playlist_id = watch
                            .and_then(|w| w.get("playlistId"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let watch_video_id = watch
                            .and_then(|w| w.get("videoId"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if !watch_video_id.is_empty() || watch_playlist_id.is_empty() {
                            if let Some(song) = self.parse_two_row_song(two_row) {
                                track_cards.push(song);
                            }
                        } else if let Some(entity) = self.parse_two_row_entity(
                            two_row,
                            Self::kind_for_browse_id(watch_playlist_id),
                        ) {
                            if !Self::is_liked_music_id(&entity.browse_id)
                                && !Self::is_liked_music_id(&entity.playlist_id)
                            {
                                entities.push(entity);
                            }
                        }
                    }
                    if entities.len() + track_cards.len() >= max_items_per_shelf {
                        break;
                    }
                }
            }

            if entities.is_empty() && track_cards.is_empty() {
                return None;
            }
            return Some(YtHomeShelf {
                title: title.unwrap_or_default(),
                subtitle,
                entities,
                track_cards,
                ..Default::default()
            });
        }

        None
    }

    /// The mood chips YT Music shows above its home feed, with the exact browse endpoint each one opens.
    pub async fn fetch_mood_chips(&self) -> Result<Vec<YtMoodChip>, InnerTubeError> {
        let root = self.browse_with_params(HOME_BROWSE_ID, None).await?;
        Ok(parse_mood_chips(&root))
    }

    /// Shelves of any browse page (a mood chip's page, a category page) in the home-shelf shape.
    pub async fn browse_shelves(
        &self,
        browse_id: &str,
        params: Option<&str>,
        max_shelves: usize,
        max_items_per_shelf: usize,
    ) -> Result<Vec<YtHomeShelf>, InnerTubeError> {
        let root = self.browse_with_params(browse_id, params).await?;
        Ok(self.parse_home_shelves(&root, max_shelves, max_items_per_shelf))
    }

    fn home_continuation_token(&self, page: &Value) -> Option<String> {
        let mut lists = Vec::new();
        collect_objects(page, "sectionListRenderer", &mut lists);
        collect_objects(page, "sectionListContinuation", &mut lists);
        for list in lists {
            if let Some(conts) = list.get("continuations") {
                if let Some(tok) = find_string(conts, "continuation") {
                    if !tok.is_empty() {
                        return Some(tok);
                    }
                }
            }
        }
        None
    }

    pub async fn browse_songs(
        &self,
        browse_id: &str,
        params: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        if browse_id.trim().is_empty() {
            return Err(InnerTubeError::InvalidFormat(
                "Missing YouTube Music browse id".to_string(),
            ));
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let mut body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        if let Some(p) = params.filter(|s| !s.is_empty()) {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("params".to_string(), json!(p));
            }
        }
        let root = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await?;
        let (tracks, _) = self
            .collect_browse_song_pages(&root, limit, false)
            .await
            .unwrap_or_default();
        if tracks.is_empty() && browse_id == CHARTS_BROWSE_ID {
            return Ok(self.chart_playlist_tracks(&root, limit).await);
        }
        Ok(tracks)
    }

    async fn chart_playlist_tracks(
        &self,
        root: &Value,
        limit: Option<usize>,
    ) -> Vec<YouTubeMusicTrack> {
        let mut items = Vec::new();
        collect_objects(root, "musicTwoRowItemRenderer", &mut items);
        let mut ids = Vec::new();
        for item in items {
            if let Some(id) = item
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
            {
                if id.starts_with("VL") && !ids.iter().any(|x| x == id) {
                    ids.push(id.to_string());
                }
            }
        }
        for id in ids.into_iter().take(3) {
            if let Ok(tracks) = Box::pin(self.browse_songs(&id, None, limit)).await {
                if !tracks.is_empty() {
                    return tracks;
                }
            }
        }
        Vec::new()
    }

    pub async fn browse_album(
        &self,
        browse_id: &str,
        limit: Option<usize>,
    ) -> Option<YouTubeAlbumResult> {
        if browse_id.trim().is_empty() {
            return None;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        let root = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
            .ok()?;

        let header = self.playlist_header(&root);
        let title = self
            .extract_title_from_header(header.as_ref(), &root)
            .unwrap_or_default();
        let artist = album_header_artist(header.as_ref()).unwrap_or_default();
        let artwork = self
            .extract_artwork_from_header(header.as_ref(), &root)
            .unwrap_or_default();
        let mut year = String::new();
        if let Some(runs) = header
            .as_ref()
            .and_then(|h| h.get("subtitle"))
            .and_then(|s| s.get("runs"))
            .and_then(Value::as_array)
        {
            for run in runs {
                let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
                    year = text.to_string();
                    break;
                }
            }
        }

        let (raw_tracks, _) = self
            .collect_browse_song_pages(&root, limit, false)
            .await
            .unwrap_or_default();
        let tracks = raw_tracks
            .into_iter()
            .map(|t| YouTubeMusicTrack {
                video_id: t.video_id,
                title: t.title,
                artist: if t.artist.is_empty() || t.artist == "Unknown artist" {
                    if !artist.is_empty() {
                        artist.clone()
                    } else {
                        t.artist
                    }
                } else {
                    t.artist
                },
                album: if t.album.is_empty() {
                    title.clone()
                } else {
                    t.album
                },
                artwork_url: if !t.artwork_url.is_empty() {
                    t.artwork_url
                } else {
                    artwork.clone()
                },
                duration_seconds: t.duration_seconds,
                album_browse_id: t.album_browse_id,
                is_explicit: t.is_explicit,
                play_count: t.play_count,
            })
            .collect();

        Some(YouTubeAlbumResult {
            browse_id: browse_id.to_string(),
            title,
            artist,
            artwork_url: artwork,
            year,
            tracks,
        })
    }

    async fn collect_browse_song_pages(
        &self,
        root: &Value,
        limit: Option<usize>,
        authenticated: bool,
    ) -> Result<(Vec<YouTubeMusicTrack>, bool), InnerTubeError> {
        let mut shelves = Vec::new();
        collect_objects(root, "musicPlaylistShelfRenderer", &mut shelves);
        let has_playlist_shelf = !shelves.is_empty();
        if !has_playlist_shelf {
            collect_objects(root, "musicShelfRenderer", &mut shelves);
        }
        let mut primary: Option<&Map<String, Value>> = None;
        for shelf in &shelves {
            if let Some(heading) = shelf
                .get("title")
                .and_then(|t| t.get("runs"))
                .and_then(runs_text)
            {
                let low = heading.to_lowercase();
                if low == "songs" || low == "tracks" {
                    primary = Some(shelf);
                    break;
                }
            }
        }

        let mut known_ids: HashSet<String> = HashSet::new();
        let mut songs: Vec<YouTubeMusicTrack> = Vec::new();
        if let Some(p) = primary {
            for s in self.parse_song_renderers(&Value::Object(p.clone())) {
                if known_ids.insert(s.video_id.clone()) {
                    songs.push(s);
                }
            }
        } else if !shelves.is_empty() {
            let targets: &[Map<String, Value>] = if has_playlist_shelf {
                &shelves[..1]
            } else {
                &shelves
            };
            for shelf in targets {
                for s in self.parse_song_renderers(&Value::Object(shelf.clone())) {
                    if known_ids.insert(s.video_id.clone()) {
                        songs.push(s);
                    }
                }
            }
        } else {
            for s in self.parse_song_renderers(root) {
                if known_ids.insert(s.video_id.clone()) {
                    songs.push(s);
                }
            }
        }

        if shelves.is_empty() {
            let take = limit.unwrap_or(songs.len());
            songs.truncate(take);
            return Ok((songs, false));
        }

        let mut token = if let Some(p) = primary {
            self.playlist_track_continuation_token(&Value::Object(p.clone()))
        } else {
            shelves
                .iter()
                .rev()
                .find_map(|s| self.playlist_track_continuation_token(&Value::Object(s.clone())))
                .or_else(|| self.playlist_track_continuation_token(root))
        };
        let mut seen_tokens = HashSet::new();
        // Was capped at 8 pages, which cut Liked songs (limit = all) to about 900 tracks.
        let max_pages = limit.map(|l| (l / 20 + 1).min(MAX_CONTINUATION_PAGES)).unwrap_or(6);
        let mut page = 0;

        while let Some(tok) = token.take() {
            if tok.is_empty()
                || page >= max_pages
                || limit.is_some_and(|l| songs.len() >= l)
                || !seen_tokens.insert(tok.clone())
            {
                break;
            }
            let next_page = self.browse_continuation(&tok, authenticated).await?;
            if authenticated
                && Self::sign_in_observation(&next_page) == SignInObservation::SignedOut
            {
                return Err(InnerTubeError::SignedOut);
            }
            let containers = self.playlist_track_containers(&next_page);
            if containers.is_empty() {
                return Err(InnerTubeError::UnexpectedResponse);
            }
            for c in &containers {
                for s in self.parse_song_renderers(c) {
                    if known_ids.insert(s.video_id.clone()) {
                        songs.push(s);
                    }
                }
            }
            token = containers.iter().find_map(|c| {
                self.playlist_track_continuation_token(c)
                    .filter(|t| !t.is_empty())
            });
            page += 1;
        }

        let total = songs.len();
        let result: Vec<YouTubeMusicTrack> = match limit {
            Some(l) => songs.into_iter().take(l).collect(),
            None => songs,
        };
        let is_complete = token.is_none() && result.len() == total;
        Ok((result, is_complete))
    }

    pub async fn fetch_related_songs(
        &self,
        video_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicTrack>, InnerTubeError> {
        if video_id.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/next?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": video_id,
            "playlistId": format!("RDAMVM{video_id}"),
            "params": "wAEB",
            "isAudioOnly": true,
        });
        let mut root = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                Some(Duration::from_secs(8)),
                None,
            )
            .await?;
        drop_adult_uploads(&mut root);
        Ok(self
            .parse_song_renderers(&root)
            .into_iter()
            .filter(|t| t.video_id != video_id)
            .take(limit)
            .collect())
    }

    pub async fn fetch_song_details(&self, video_id: &str) -> Option<YouTubeMusicTrack> {
        if video_id.trim().is_empty() {
            return None;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/player?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": video_id,
        });
        if let Ok(root) = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
        {
            if let Some(details) = root.get("videoDetails").and_then(Value::as_object) {
                let mut title = val_str(details.get("title"));
                let mut artist = val_str(details.get("author"));
                let duration = details
                    .get("lengthSeconds")
                    .and_then(|v| {
                        v.as_str()
                            .and_then(|s| s.parse::<i64>().ok())
                            .or_else(|| v.as_i64())
                    })
                    .unwrap_or(0);
                let artwork = details
                    .get("thumbnail")
                    .and_then(|t| t.get("thumbnails"))
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.last())
                    .and_then(|item| item.get("url"))
                    .and_then(Value::as_str)
                    .map(str::to_string);

                if !title.is_empty() && !artist.is_empty() {
                    if let Some(stripped) = artist.strip_suffix(" - Topic") {
                        artist = stripped.trim().to_string();
                    }
                    if title.contains(" - ") {
                        let parts: Vec<&str> = title.split(" - ").collect();
                        let head = parts[0].trim();
                        if artist.is_empty()
                            || artist == "YouTube Music"
                            || artist.eq_ignore_ascii_case(head)
                        {
                            artist = head.to_string();
                            title = parts[1..].join(" - ").trim().to_string();
                        }
                    }
                    return Some(YouTubeMusicTrack {
                        video_id: video_id.to_string(),
                        title,
                        artist,
                        artwork_url: artwork.unwrap_or_else(|| {
                            format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
                        }),
                        duration_seconds: duration,
                        ..Default::default()
                    });
                }
            }
        }

        let oembed_url = format!(
            "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
        );
        let res = self
            .client
            .get(&oembed_url)
            .header(USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .send()
            .await
            .ok()?;
        let text = res.text().await.ok()?;
        let obj = serde_json::from_str::<Value>(&text).ok()?;
        let raw_title = val_str(obj.get("title"));
        let mut author = val_str(obj.get("author_name")).trim().to_string();
        if let Some(stripped) = author.strip_suffix(" - Topic") {
            author = stripped.trim().to_string();
        }
        let thumbnail = obj
            .get("thumbnail_url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"));

        let mut final_title = raw_title.clone();
        let mut final_artist = if author.is_empty() {
            "YouTube Music".to_string()
        } else {
            author
        };
        if raw_title.contains(" - ") {
            let parts: Vec<&str> = raw_title.split(" - ").collect();
            final_artist = parts[0].trim().to_string();
            final_title = parts[1..].join(" - ").trim().to_string();
        }
        if final_title.is_empty() {
            return None;
        }
        Some(YouTubeMusicTrack {
            video_id: video_id.to_string(),
            title: final_title,
            artist: final_artist,
            artwork_url: thumbnail,
            ..Default::default()
        })
    }

    // Playlists

    pub fn extract_playlist_id(input: &str) -> String {
        let clean = input.trim();
        if let Some((_, rest)) = clean.split_once("list=") {
            return rest
                .split('&')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .to_string();
        }
        if let Some((_, rest)) = clean.split_once("playlist/") {
            return rest
                .split('?')
                .next()
                .unwrap_or("")
                .split('/')
                .next()
                .unwrap_or("")
                .to_string();
        }
        clean.to_string()
    }

    fn playlist_browse_id(raw_id: &str) -> String {
        if raw_id.starts_with("VL")
            || raw_id.starts_with("FE")
            || raw_id.starts_with("MPRE")
            || raw_id.starts_with("UC")
        {
            raw_id.to_string()
        } else {
            format!("VL{raw_id}")
        }
    }

    pub async fn fetch_playlist(
        &self,
        playlist_id_or_url: &str,
        max_tracks: Option<usize>,
    ) -> Option<YouTubePlaylistResult> {
        let mix_id = Self::extract_playlist_id(playlist_id_or_url);
        let bare_mix = mix_id.strip_prefix("VL").unwrap_or(&mix_id);
        if bare_mix.starts_with("RD") {
            if let Some(quick) = self.fetch_playlist_via_next(&mix_id, max_tracks).await {
                return Some(quick);
            }
        }
        let via_browse = self
            .fetch_playlist_via_browse(playlist_id_or_url, max_tracks)
            .await;
        if let Some(ref res) = via_browse {
            if !res.tracks.is_empty() {
                return via_browse;
            }
        }
        let raw_id = Self::extract_playlist_id(playlist_id_or_url);
        if raw_id.is_empty() {
            return via_browse;
        }
        self.fetch_playlist_via_next(&raw_id, max_tracks)
            .await
            .or(via_browse)
    }

    async fn fetch_playlist_via_next(
        &self,
        raw_id: &str,
        max_tracks: Option<usize>,
    ) -> Option<YouTubePlaylistResult> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let id = raw_id.strip_prefix("VL").unwrap_or(raw_id);
        let url = format!("{MUSIC_API}/next?key={api_key}&prettyPrint=false");
        let auth_body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "playlistId": id,
            "isAudioOnly": true,
            "enablePersistentPlaylistPanel": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
        });
        let root = match self
            .post_json(
                &url,
                &auth_body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                self.connection().connected,
                None,
                None,
                None,
                2,
                Some(Duration::from_secs(12)),
                None,
            )
            .await
        {
            Ok(r) => r,
            Err(_) => {
                let anon_body = json!({
                    "context": self.web_context(&client_ver, visitor.as_deref()),
                    "playlistId": id,
                    "isAudioOnly": true,
                });
                self.post_json(
                    &url,
                    &anon_body,
                    "WEB_REMIX",
                    &client_ver,
                    WEB_USER_AGENT,
                    false,
                    None,
                    None,
                    None,
                    2,
                    Some(Duration::from_secs(12)),
                    None,
                )
                .await
                .ok()?
            }
        };

        let mut songs = self.parse_song_renderers(&root);
        if let Some(max_t) = max_tracks.filter(|&m| m >= 1) {
            songs.truncate(max_t);
        }
        if songs.is_empty() {
            return None;
        }
        let mut panels = Vec::new();
        collect_objects(&root, "playlistPanelRenderer", &mut panels);
        let title = panels
            .first()
            .and_then(|p| p.get("title"))
            .and_then(|t| t.get("runs").and_then(runs_text).or_else(|| runs_text(t)))
            .unwrap_or_default();
        let artwork_url = songs
            .first()
            .map(|s| s.artwork_url.clone())
            .unwrap_or_default();
        let track_count = songs.len();

        Some(YouTubePlaylistResult {
            id: raw_id.to_string(),
            title,
            author: "YouTube Music".to_string(),
            artwork_url,
            track_count,
            tracks: songs,
        })
    }

    async fn fetch_playlist_via_browse(
        &self,
        playlist_id_or_url: &str,
        max_tracks: Option<usize>,
    ) -> Option<YouTubePlaylistResult> {
        let raw_id = Self::extract_playlist_id(playlist_id_or_url);
        if raw_id.is_empty() {
            return None;
        }
        let browse_id = Self::playlist_browse_id(&raw_id);
        let (root, authenticated_as) = self.fetch_playlist_root(&browse_id).await?;
        let header = self.playlist_header(&root);
        let title = self
            .extract_title_from_header(header.as_ref(), &root)
            .unwrap_or_default();
        let author = header
            .as_ref()
            .and_then(|h| {
                first_run_text(h.get("subtitle"))
                    .or_else(|| first_run_text(h.get("straplineTextOne")))
                    .or_else(|| find_first_author(h))
            })
            .unwrap_or_default();
        let artwork_url = self
            .extract_artwork_from_header(header.as_ref(), &root)
            .unwrap_or_default();
        let track_limit = max_tracks.filter(|&m| m >= 1);
        let playlist_page = browse_id.starts_with("VL");

        let containers = if playlist_page {
            self.playlist_track_containers(&root)
        } else {
            vec![root.clone()]
        };
        if containers.is_empty() {
            return None;
        }

        let mut songs = Vec::new();
        let mut known_ids = HashSet::new();
        for c in &containers {
            for s in self.parse_song_renderers(c) {
                if known_ids.insert(s.video_id.clone()) {
                    songs.push(s);
                }
            }
        }

        let mut token = self.continuation_token(&containers, playlist_page);
        let mut seen_tokens = HashSet::new();
        let mut page = 0;

        while let Some(tok) = token.take() {
            if tok.is_empty()
                || page >= MAX_CONTINUATION_PAGES
                || track_limit.is_some_and(|l| songs.len() >= l)
            {
                token = Some(tok);
                break;
            }
            if !seen_tokens.insert(tok.clone()) {
                return None;
            }
            let next_page = self
                .browse_continuation(&tok, authenticated_as)
                .await
                .ok()?;
            let page_containers = if playlist_page {
                self.playlist_track_containers(&next_page)
            } else {
                vec![next_page]
            };
            if page_containers.is_empty() {
                return None;
            }
            for c in &page_containers {
                for s in self.parse_song_renderers(c) {
                    if known_ids.insert(s.video_id.clone()) {
                        songs.push(s);
                    }
                }
            }
            token = self.continuation_token(&page_containers, playlist_page);
            page += 1;
        }

        if token.as_deref().is_some_and(|t| !t.is_empty())
            && track_limit.is_none_or(|l| songs.len() < l)
        {
            return None;
        }

        let total = songs.len();
        let limited = match track_limit {
            Some(l) => songs.into_iter().take(l).collect(),
            None => songs,
        };

        Some(YouTubePlaylistResult {
            id: raw_id,
            title,
            author,
            artwork_url,
            track_count: total,
            tracks: limited,
        })
    }

    pub async fn fetch_playlist_artwork(&self, playlist_id_or_url: &str) -> Option<String> {
        let raw_id = Self::extract_playlist_id(playlist_id_or_url);
        if raw_id.is_empty() {
            return None;
        }
        let (root, _) = self
            .fetch_playlist_root(&Self::playlist_browse_id(&raw_id))
            .await?;
        let header = self.playlist_header(&root);
        self.extract_artwork_from_header(header.as_ref(), &root)
            .or_else(|| {
                self.parse_song_renderers(&root)
                    .into_iter()
                    .map(|s| s.artwork_url)
                    .find(|u| !u.is_empty())
            })
    }

    async fn fetch_playlist_root(&self, browse_id: &str) -> Option<(Value, bool)> {
        if self.connection().connected {
            if let Ok(r) = self.browse_root(browse_id, true).await {
                return Some((r, true));
            }
            if let Ok(r) = self.browse_root_youtube(browse_id, true).await {
                return Some((r, true));
            }
        }
        if let Ok(r) = self.browse_root(browse_id, false).await {
            return Some((r, false));
        }
        if let Ok(r) = self.browse_root_youtube(browse_id, false).await {
            return Some((r, false));
        }
        None
    }

    async fn browse_root(
        &self,
        browse_id: &str,
        authenticated: bool,
    ) -> Result<Value, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            authenticated,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
    }

    async fn browse_root_youtube(
        &self,
        browse_id: &str,
        authenticated: bool,
    ) -> Result<Value, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{YOUTUBE_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        let ref_url = format!("{YOUTUBE_ORIGIN}/");
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            authenticated,
            Some(YOUTUBE_ORIGIN),
            Some(&ref_url),
            None,
            2,
            None,
            None,
        )
        .await
    }

    async fn browse_continuation(
        &self,
        token: &str,
        authenticated: bool,
    ) -> Result<Value, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "continuation": token,
        });
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            authenticated,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
    }

    pub async fn browse_albums(
        &self,
        browse_id: &str,
        limit: usize,
    ) -> Result<Vec<YouTubeMusicEntity>, InnerTubeError> {
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        let root = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await?;

        let mut out = Vec::new();
        let mut queue = vec![&root];
        while let Some(current) = queue.pop() {
            match current {
                Value::Object(obj) => {
                    if let Some(two_row) = obj
                        .get("musicTwoRowItemRenderer")
                        .and_then(Value::as_object)
                    {
                        if let Some(entity) =
                            self.parse_two_row_entity(two_row, YouTubeEntityKind::Album)
                        {
                            out.push(entity);
                        }
                    } else {
                        for v in obj.values().take(300) {
                            queue.push(v);
                        }
                    }
                }
                Value::Array(arr) => {
                    for v in arr.iter().take(300) {
                        queue.push(v);
                    }
                }
                _ => {}
            }
            if out.len() >= limit {
                break;
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    // Lyrics & Transcripts

    pub async fn fetch_lyrics_tab_text(&self, video_id: &str) -> Option<String> {
        self.fetch_lyrics_tab_content(video_id)
            .await
            .and_then(|tab| tab.untimed_text)
    }

    pub async fn fetch_lyrics_tab_content(&self, video_id: &str) -> Option<YouTubeMusicTabLyrics> {
        let id = video_id.trim();
        if id.is_empty() {
            return None;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let next_url = format!("{MUSIC_API}/next?key={api_key}&prettyPrint=false");
        let next_body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": id,
            "isAudioOnly": true,
        });
        let next = self
            .post_json(
                &next_url,
                &next_body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
            .ok()?;

        let mut tabs = Vec::new();
        collect_objects(&next, "tabRenderer", &mut tabs);
        let lyrics_tab = tabs
            .iter()
            .find(|t| {
                let title = t
                    .get("title")
                    .and_then(|v| runs_text(v).or_else(|| v.as_str().map(str::to_string)))
                    .unwrap_or_default();
                title.to_lowercase().contains("lyrics")
            })
            .or_else(|| {
                tabs.get(1).filter(|t| {
                    let title = t
                        .get("title")
                        .and_then(|v| runs_text(v).or_else(|| v.as_str().map(str::to_string)))
                        .unwrap_or_default()
                        .to_lowercase();
                    !title.contains("related") && !title.contains("up next")
                })
            })?;

        let ep = lyrics_tab
            .get("endpoint")
            .and_then(|e| e.get("browseEndpoint"))
            .and_then(Value::as_object)?;
        let browse_id = val_str(ep.get("browseId"));
        if browse_id.is_empty() {
            return None;
        }
        let params = ep
            .get("params")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());

        // YouTube Music returns `timedLyricsData` only to mobile app clients, and
        // leaving `authenticated` false keeps account headers from breaking browse.
        if let Some(mobile) = PLAYER_CLIENTS
            .iter()
            .find(|client| client.kind == YtClientKind::AndroidMusic)
        {
            let mobile_url = format!(
                "{MUSIC_API}/browse?key={}&prettyPrint=false",
                mobile.api_key
            );
            let mut mobile_body = json!({
                "context": self.build_context(
                    mobile.name,
                    mobile.version,
                    visitor.as_deref(),
                    mobile.os_name,
                    mobile.os_version,
                    mobile.device_make,
                    mobile.device_model,
                    mobile.android_sdk_version,
                    None,
                ),
                "browseId": browse_id,
            });
            if let Some(p) = params {
                if let Some(obj) = mobile_body.as_object_mut() {
                    obj.insert("params".to_string(), json!(p));
                }
            }
            if let Ok(mobile_page) = self
                .post_json(
                    &mobile_url,
                    &mobile_body,
                    mobile.name,
                    mobile.version,
                    mobile.user_agent,
                    false,
                    Some(MUSIC_ORIGIN),
                    Some(&format!("{MUSIC_ORIGIN}/")),
                    visitor.as_deref(),
                    2,
                    None,
                    None,
                )
                .await
            {
                let timed = parse_timed_lyrics_payload(&mobile_page);
                if !timed.is_empty() {
                    let joined = timed
                        .iter()
                        .map(|entry| entry.line.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    return Some(YouTubeMusicTabLyrics {
                        timed_entries: timed,
                        untimed_text: Some(joined),
                    });
                }
                if let Some(plain) = parse_description_shelf_lyrics(&mobile_page) {
                    return Some(YouTubeMusicTabLyrics {
                        timed_entries: Vec::new(),
                        untimed_text: Some(plain),
                    });
                }
            }
        }

        let browse_url = format!("{MUSIC_API}/browse?key={api_key}&prettyPrint=false");
        let mut browse_body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "browseId": browse_id,
        });
        if let Some(p) = params {
            if let Some(obj) = browse_body.as_object_mut() {
                obj.insert("params".to_string(), json!(p));
            }
        }
        let page = self
            .post_json(
                &browse_url,
                &browse_body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
            .ok()?;

        parse_description_shelf_lyrics(&page).map(|plain| YouTubeMusicTabLyrics {
            timed_entries: Vec::new(),
            untimed_text: Some(plain),
        })
    }

    pub async fn fetch_transcript_cues(&self, video_id: &str) -> Option<Vec<TranscriptCue>> {
        let id = video_id.trim();
        if id.is_empty() {
            return None;
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let id_bytes = id.as_bytes();
        let mut param_bytes = Vec::with_capacity(2 + id_bytes.len());
        param_bytes.push(0x0A);
        param_bytes.push(id_bytes.len() as u8);
        param_bytes.extend_from_slice(id_bytes);
        let params = BASE64_STANDARD.encode(param_bytes);

        let url = format!("{MUSIC_API}/get_transcript?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "params": params,
        });
        let res = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
            .ok()?;

        let mut cues = Vec::new();
        collect_objects(&res, "transcriptCueRenderer", &mut cues);
        let mut lines = Vec::new();
        for cue in cues {
            let Some(start_offset) = cue.get("startOffsetMs").and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .or_else(|| v.as_i64())
            }) else {
                continue;
            };
            let cue_obj = cue.get("cue");
            let text = cue_obj
                .and_then(|c| {
                    c.get("runs")
                        .and_then(runs_text)
                        .or_else(|| runs_text(c))
                        .or_else(|| c.as_str().map(str::to_string))
                })
                .unwrap_or_default();
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            lines.push(TranscriptCue {
                time_ms: start_offset,
                text: trimmed.to_string(),
            });
        }
        if lines.is_empty() {
            None
        } else {
            Some(lines)
        }
    }

    // Podcasts

    async fn podcast_browse(&self, browse_id: &str) -> Result<Value, InnerTubeError> {
        if self.connection().connected {
            if let Ok(r) = self.browse_root(browse_id, true).await {
                return Ok(r);
            }
        }
        self.browse_root(browse_id, false).await
    }

    pub async fn fetch_podcast_home(&self) -> Result<Vec<PodcastShelf>, InnerTubeError> {
        let root = self.podcast_browse(PODCASTS_BROWSE_ID).await?;
        Ok(PodcastParser::parse_home(&root))
    }

    pub async fn fetch_podcast_show(
        &self,
        show_id: &str,
    ) -> Result<Option<PodcastShowPage>, InnerTubeError> {
        let clean = show_id.trim();
        if clean.is_empty() {
            return Ok(None);
        }
        let root = self.podcast_browse(clean).await?;
        Ok(Some(PodcastParser::parse_show(&root, clean, "")))
    }

    pub async fn fetch_podcast_show_continuation(
        &self,
        show_id: &str,
        continuation: &str,
        show_title: Option<&str>,
    ) -> Result<PodcastEpisodePage, InnerTubeError> {
        let cont = continuation.trim();
        if cont.is_empty() {
            return Ok(PodcastEpisodePage::default());
        }
        let root = if self.connection().connected {
            match self.browse_continuation(cont, true).await {
                Ok(r) => r,
                Err(_) => self.browse_continuation(cont, false).await?,
            }
        } else {
            self.browse_continuation(cont, false).await?
        };
        Ok(PodcastParser::parse_episode_continuation(
            &root,
            Some(show_id),
            show_title,
        ))
    }

    pub async fn search_podcast_episodes(&self, query: &str, limit: usize) -> Vec<PodcastEpisode> {
        let q = query.trim();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        self.ensure_config().await;
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/search?key={api_key}&prettyPrint=false");

        let run_search = |params: Option<String>| {
            let mut body = json!({
                "context": self.web_context(&client_ver, visitor.as_deref()),
                "query": q,
            });
            if let Some(p) = params.filter(|s| !s.is_empty()) {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("params".to_string(), json!(p));
                }
            }
            let u = url.clone();
            let cv = client_ver.clone();
            async move {
                self.post_json(
                    &u,
                    &body,
                    "WEB_REMIX",
                    &cv,
                    WEB_USER_AGENT,
                    false,
                    None,
                    None,
                    None,
                    2,
                    None,
                    None,
                )
                .await
            }
        };

        let cached_filter = self
            .podcast_episode_filter
            .read()
            .ok()
            .and_then(|g| g.clone());
        let filter =
            cached_filter.unwrap_or_else(|| PodcastParser::EPISODE_SEARCH_FILTER.to_string());

        let mut episodes = Vec::new();
        if let Ok(filtered) = run_search(Some(filter)).await {
            episodes = PodcastParser::parse_episode_search(&filtered, false);
        }

        if episodes.is_empty() {
            if let Ok(open) = run_search(None).await {
                if let Some(discovered) = PodcastParser::episode_search_params(&open) {
                    if !discovered.is_empty() {
                        if let Ok(retried) = run_search(Some(discovered.clone())).await {
                            let parsed = PodcastParser::parse_episode_search(&retried, false);
                            if !parsed.is_empty() {
                                if let Ok(mut g) = self.podcast_episode_filter.write() {
                                    *g = Some(discovered);
                                }
                                episodes = parsed;
                            }
                        }
                    }
                }
                if episodes.is_empty() {
                    episodes = PodcastParser::parse_episode_search(&open, true);
                }
            }
        }

        let mut seen = HashSet::new();
        episodes
            .into_iter()
            .filter(|ep| seen.insert(ep.video_id.clone()))
            .take(limit)
            .collect()
    }

    // Remote Playlist Mutations & Owned Playlist Fetch

    pub async fn create_remote_playlist(&self, title: &str) -> Option<String> {
        if !self.connection().connected {
            return None;
        }
        self.ensure_config().await;
        let clean = title.replace('<', "(").replace('>', ")").trim().to_string();
        let name: String = if clean.is_empty() {
            "LastWave Playlist".to_string()
        } else {
            clean.chars().take(150).collect()
        };
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/playlist/create?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "title": name,
            "privacyStatus": "PRIVATE",
        });
        let root = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
            .ok()?;
        let direct = val_str(root.get("playlistId"));
        if !direct.is_empty() {
            return Some(direct);
        }
        find_string(&root, "playlistId")
    }

    pub async fn rename_remote_playlist(&self, playlist_id: &str, title: &str) -> bool {
        let name: String = title.trim().chars().take(150).collect();
        self.edit_remote_playlist(
            playlist_id,
            vec![json!({
                "action": "ACTION_SET_PLAYLIST_NAME",
                "playlistName": name,
            })],
        )
        .await
    }

    pub async fn delete_remote_playlist(&self, playlist_id: &str) -> bool {
        if !self.connection().connected || playlist_id.trim().is_empty() {
            return false;
        }
        self.ensure_config().await;
        let clean = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/playlist/delete?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "playlistId": clean,
        });
        self.post_json(
            &url,
            &body,
            "WEB_REMIX",
            &client_ver,
            WEB_USER_AGENT,
            true,
            None,
            None,
            None,
            2,
            None,
            None,
        )
        .await
        .is_ok()
    }

    pub async fn add_videos_to_remote_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
    ) -> bool {
        if video_ids.is_empty() {
            return true;
        }
        for chunk in video_ids.chunks(50) {
            let actions: Vec<Value> = chunk
                .iter()
                .map(|id| {
                    json!({
                        "action": "ACTION_ADD_VIDEO",
                        "addedVideoId": id,
                        "dedupeOption": "DEDUPE_OPTION_SKIP",
                    })
                })
                .collect();
            if !self.edit_remote_playlist(playlist_id, actions).await {
                return false;
            }
        }
        true
    }

    pub async fn remove_videos_from_remote_playlist(
        &self,
        playlist_id: &str,
        removals: &[(String, String)],
    ) -> bool {
        if removals.is_empty() {
            return true;
        }
        for chunk in removals.chunks(50) {
            let actions: Vec<Value> = chunk
                .iter()
                .map(|(set_video_id, video_id)| {
                    json!({
                        "action": "ACTION_REMOVE_VIDEO",
                        "setVideoId": set_video_id,
                        "removedVideoId": video_id,
                    })
                })
                .collect();
            if !self.edit_remote_playlist(playlist_id, actions).await {
                return false;
            }
        }
        true
    }

    async fn edit_remote_playlist(&self, playlist_id: &str, actions: Vec<Value>) -> bool {
        if !self.connection().connected || playlist_id.trim().is_empty() || actions.is_empty() {
            return false;
        }
        self.ensure_config().await;
        let clean = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/browse/edit_playlist?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "playlistId": clean,
            "actions": actions,
        });
        let Ok(root) = self
            .post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                true,
                None,
                None,
                None,
                2,
                None,
                None,
            )
            .await
        else {
            return false;
        };
        let status = val_str(root.get("status"));
        status.is_empty()
            || status.to_uppercase().contains("SUCCEEDED")
            || root.get("actions").is_some()
    }

    pub async fn fetch_owned_playlist_items(
        &self,
        playlist_id: &str,
        first_page_only: bool,
    ) -> YtOwnedPlaylist {
        if !self.connection().connected {
            return YtOwnedPlaylist {
                items: Vec::new(),
                complete: false,
                editable: false,
            };
        }
        let raw_id = Self::extract_playlist_id(playlist_id);
        if raw_id.is_empty() {
            return YtOwnedPlaylist {
                items: Vec::new(),
                complete: false,
                editable: false,
            };
        }
        let browse_id = Self::playlist_browse_id(&raw_id);
        let Some((root, root_auth)) = self.fetch_playlist_root(&browse_id).await else {
            return YtOwnedPlaylist {
                items: Vec::new(),
                complete: false,
                editable: false,
            };
        };

        let mut editable_headers = Vec::new();
        collect_objects(
            &root,
            "musicEditablePlaylistDetailHeaderRenderer",
            &mut editable_headers,
        );
        let editable = root_auth && !editable_headers.is_empty();

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let absorb = |el: &Value,
                      items: &mut Vec<YtOwnedPlaylistItem>,
                      seen: &mut HashSet<String>| {
            let parsed: HashMap<String, YouTubeMusicTrack> = self
                .parse_song_renderers(el)
                .into_iter()
                .map(|s| (s.video_id.clone(), s))
                .collect();
            let mut renderers = Vec::new();
            collect_objects(el, "musicResponsiveListItemRenderer", &mut renderers);
            collect_objects(el, "playlistVideoRenderer", &mut renderers);
            for r in renderers {
                let video_id = r
                    .get("playlistItemData")
                    .and_then(|d| d.get("videoId"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| r.get("videoId").and_then(Value::as_str).map(str::to_string))
                    .or_else(|| find_string(&Value::Object(r.clone()), "videoId"))
                    .unwrap_or_default();
                if video_id.len() != 11 {
                    continue;
                }
                let set_video_id = find_string(&Value::Object(r), "setVideoId").unwrap_or_default();
                let key = if !set_video_id.is_empty() {
                    set_video_id.clone()
                } else {
                    video_id.clone()
                };
                if !seen.insert(key) {
                    continue;
                }
                items.push(YtOwnedPlaylistItem {
                    track: parsed.get(&video_id).cloned(),
                    video_id,
                    set_video_id,
                });
            }
        };

        let playlist_page = browse_id.starts_with("VL");
        let containers = if playlist_page {
            self.playlist_track_containers(&root)
        } else {
            vec![root.clone()]
        };
        for c in &containers {
            absorb(c, &mut items, &mut seen);
        }

        let mut token = self.continuation_token(&containers, playlist_page);
        let mut seen_tokens = HashSet::new();
        let mut page = 0;
        let mut complete = true;
        if first_page_only && token.as_deref().is_some_and(|t| !t.is_empty()) {
            complete = false;
            token = None;
        }

        while let Some(tok) = token.take() {
            if tok.is_empty() || page >= MAX_CONTINUATION_PAGES {
                token = Some(tok);
                break;
            }
            if !seen_tokens.insert(tok.clone()) {
                break;
            }
            let Ok(next) = self.browse_continuation(&tok, true).await else {
                complete = false;
                break;
            };
            let page_containers = if playlist_page {
                self.playlist_track_containers(&next)
            } else {
                vec![next.clone()]
            };
            let effective = if page_containers.is_empty() {
                vec![next]
            } else {
                page_containers
            };
            for c in &effective {
                absorb(c, &mut items, &mut seen);
            }
            token = self.continuation_token(&effective, playlist_page);
            page += 1;
        }

        if token.as_deref().is_some_and(|t| !t.is_empty()) && page >= MAX_CONTINUATION_PAGES {
            complete = false;
        }
        let trustworthy = root_auth
            && if Self::is_liked_music_id(&raw_id) {
                !items.is_empty()
            } else {
                editable
            };

        YtOwnedPlaylist {
            items,
            complete: complete && trustworthy,
            editable,
        }
    }

    // Matching & Scoring

    pub fn normalize(s: &str) -> String {
        static RE_SINGLE_Q: OnceLock<Regex> = OnceLock::new();
        static RE_DOUBLE_Q: OnceLock<Regex> = OnceLock::new();
        static RE_DASHES: OnceLock<Regex> = OnceLock::new();
        static RE_DOLLAR_DIGIT: OnceLock<Regex> = OnceLock::new();
        static RE_NON_WORD: OnceLock<Regex> = OnceLock::new();
        static RE_MULTI_SPACE: OnceLock<Regex> = OnceLock::new();

        let mut v = RE_SINGLE_Q
            .get_or_init(|| Regex::new(r"[\u2018\u2019\u201A\u201B`]").unwrap())
            .replace_all(s, "'")
            .into_owned();
        v = RE_DOUBLE_Q
            .get_or_init(|| Regex::new(r"[\u201C\u201D\u201E\u201F]").unwrap())
            .replace_all(&v, "\"")
            .into_owned();
        v = RE_DASHES
            .get_or_init(|| Regex::new(r"[\u2013\u2014\u2212]").unwrap())
            .replace_all(&v, "-")
            .into_owned();

        // Fold Latin accents only; keep Indic matras, Arabic marks, Japanese dakuten, and Hangul intact.
        v = MatchVocab::fold_latin_diacritics(&v);
        v = RE_DOLLAR_DIGIT
            .get_or_init(|| Regex::new(r"\$\d").unwrap())
            .replace_all(&v, |caps: &regex::Captures<'_>| caps[0][1..].to_string())
            .into_owned();
        v = v.replace('$', "s");
        v = RE_NON_WORD
            .get_or_init(|| Regex::new(r"[^\p{L}\p{N}\p{M}]+").unwrap())
            .replace_all(&v, " ")
            .into_owned();
        RE_MULTI_SPACE
            .get_or_init(|| Regex::new(r"\s+").unwrap())
            .replace_all(v.trim(), " ")
            .trim()
            .to_string()
    }

    fn tokens(value: &str) -> HashSet<String> {
        let noise: HashSet<&str> = MATCH_NOISE_WORDS.iter().copied().collect();
        Self::normalize(value)
            .split(' ')
            .filter(|t| !t.is_empty() && !noise.contains(*t))
            .map(str::to_string)
            .collect()
    }

    pub fn base_title(value: &str) -> String {
        static RE_FEAT: OnceLock<Regex> = OnceLock::new();
        static RE_VER: OnceLock<Regex> = OnceLock::new();
        let s1 = RE_FEAT
            .get_or_init(|| Regex::new(r"(?i)[(\[]\s*(feat(?:uring)?|ft)\.?\s+.*?[)\]]").unwrap())
            .replace_all(value, " ");
        RE_VER
            .get_or_init(|| {
                Regex::new(r"(?i)[(\[][^)\]]*(official|music\s*video|audio|video|visualizer|lyrics?|hd|hq|4k|live|remix|acoustic|demo|edit|remaster(?:ed)?|mono|stereo|deluxe|bonus|version|mix|extended|radio|explicit|clean|slowed|sped up|nightcore)[^)\]]*[)\]]").unwrap()
            })
            .replace_all(&s1, " ")
            .into_owned()
    }

    pub fn similarity(a: &str, b: &str) -> i32 {
        let norm_a = Self::normalize(a);
        let norm_b = Self::normalize(b);
        if norm_a == norm_b {
            return 100;
        }
        if norm_a.is_empty() || norm_b.is_empty() {
            return 0;
        }
        if norm_a.contains(&norm_b) || norm_b.contains(&norm_a) {
            let len_a = norm_a.chars().count();
            let len_b = norm_b.chars().count();
            let shorter = len_a.min(len_b);
            let longer = len_a.max(len_b);
            let ratio = ((shorter * 100) / longer) as i32;
            if shorter >= 8 && ratio >= 70 {
                return ratio.max(85);
            }
        }
        let left = Self::tokens(a);
        let right = Self::tokens(b);
        if left.is_empty() || right.is_empty() {
            return 0;
        }
        let common = left.intersection(&right).count();
        let dice = ((200 * common) / (left.len() + right.len())) as i32;

        let mut subset = 0;
        let shorter_count = left.len().min(right.len());
        if common == shorter_count && common > 0 {
            let variant = MatchVocab::version_words();
            let noise: HashSet<&str> = MATCH_NOISE_WORDS.iter().copied().collect();
            let all_allowed = left
                .union(&right)
                .filter(|w| !left.contains(*w) || !right.contains(*w))
                .all(|w| {
                    variant.contains(w.as_str()) || noise.contains(w.as_str()) || is_digits(w)
                });
            if all_allowed {
                subset = 80;
            }
        }
        dice.max(subset)
    }

    pub fn is_safe_title_match(candidate_title: &str, wanted_title: &str, artist: &str) -> bool {
        let norm_wanted = Self::normalize(wanted_title);
        let norm_candidate = Self::normalize(candidate_title);
        if norm_wanted == norm_candidate {
            return true;
        }
        if norm_wanted.is_empty() || norm_candidate.is_empty() {
            return false;
        }

        let mut clean_candidate = norm_candidate;
        if !artist.trim().is_empty() {
            let norm_artist = Self::normalize(artist);
            if !norm_artist.is_empty() && clean_candidate.starts_with(&norm_artist) {
                clean_candidate = clean_candidate[norm_artist.len()..]
                    .trim()
                    .replace('-', "")
                    .trim()
                    .to_string();
            }
        }
        if clean_candidate == norm_wanted {
            return true;
        }

        let base_wanted = Self::normalize(&Self::base_title(wanted_title));
        let base_candidate = Self::normalize(&Self::base_title(&clean_candidate));
        if !base_wanted.is_empty() && base_wanted == base_candidate {
            return true;
        }

        let wanted_tokens = Self::tokens(wanted_title);
        let candidate_tokens = Self::tokens(&clean_candidate);
        if wanted_tokens.is_empty() || candidate_tokens.is_empty() {
            return false;
        }

        let common_count = wanted_tokens.intersection(&candidate_tokens).count();
        if common_count == wanted_tokens.len() || common_count == candidate_tokens.len() {
            let variant = MatchVocab::version_words();
            let noise: HashSet<&str> = MATCH_NOISE_WORDS.iter().copied().collect();
            let artist_tokens = if artist.trim().is_empty() {
                HashSet::new()
            } else {
                Self::tokens(artist)
            };
            let ok = wanted_tokens
                .union(&candidate_tokens)
                .filter(|w| !wanted_tokens.contains(*w) || !candidate_tokens.contains(*w))
                .all(|w| {
                    variant.contains(w.as_str())
                        || noise.contains(w.as_str())
                        || artist_tokens.contains(w.as_str())
                        || is_digits(w)
                });
            if ok {
                return true;
            }
        }

        let sim = Self::similarity(&clean_candidate, wanted_title)
            .max(Self::similarity(&base_candidate, &base_wanted));
        sim >= 65
    }

    fn feat_part(title: &str) -> String {
        static RE_FEAT_CLAUSE: OnceLock<Regex> = OnceLock::new();
        static RE_TRAILING_FEAT: OnceLock<Regex> = OnceLock::new();
        static RE_LEAD_OPEN: OnceLock<Regex> = OnceLock::new();
        static RE_TRAIL_CLOSE: OnceLock<Regex> = OnceLock::new();
        static RE_FEAT_KW: OnceLock<Regex> = OnceLock::new();
        static RE_TRAIL_KW: OnceLock<Regex> = OnceLock::new();

        let re1 = RE_FEAT_CLAUSE.get_or_init(|| {
            Regex::new(r"(?i)[\(\[]\s*(feat(?:uring)?|ft|with)\.?\s+[^\)\]]*[\)\]]").unwrap()
        });
        if let Some(m) = re1.find(title) {
            let inner = RE_LEAD_OPEN
                .get_or_init(|| Regex::new(r"^[\(\[]\s*").unwrap())
                .replace(m.as_str(), "");
            let inner = RE_TRAIL_CLOSE
                .get_or_init(|| Regex::new(r"[\)\]]\s*$").unwrap())
                .replace(&inner, "");
            let inner = RE_FEAT_KW
                .get_or_init(|| Regex::new(r"(?i)^(?:feat(?:uring)?|ft|with)\.?\s+").unwrap())
                .replace(&inner, "");
            return Self::normalize(&inner);
        }

        let re2 = RE_TRAILING_FEAT
            .get_or_init(|| Regex::new(r"(?i)\s+(?:feat(?:uring)?|ft)\.?\s+.+$").unwrap());
        if let Some(m) = re2.find(title) {
            let tail = RE_TRAIL_KW
                .get_or_init(|| Regex::new(r"(?i)^\s+(?:feat(?:uring)?|ft)\.?\s+").unwrap())
                .replace(m.as_str(), "");
            return Self::normalize(&tail);
        }
        String::new()
    }

    fn feat_bonus(candidate_title: &str, wanted_title: &str) -> i32 {
        let c = Self::feat_part(candidate_title);
        let w = Self::feat_part(wanted_title);
        if w.is_empty() && c.is_empty() {
            return 0;
        }
        if !w.is_empty() && !c.is_empty() {
            if c == w {
                return 300;
            }
            let ct: HashSet<&str> = c.split(' ').collect();
            let wt: HashSet<&str> = w.split(' ').collect();
            if ct.intersection(&wt).next().is_some() {
                return -100;
            }
            return -600;
        }
        if !w.is_empty() {
            -350
        } else {
            -250
        }
    }

    fn has_unrequested_hard_variant(candidate_title: &str, wanted_title: &str) -> bool {
        const HARD_VARIANT_TOKENS: &[&str] = &[
            "remix",
            "remixes",
            "remixed",
            "rmx",
            "rework",
            "refix",
            "bootleg",
            "flip",
            "mashup",
            "medley",
            "megamix",
            "instrumental",
            "instrumentals",
            "karaoke",
            "cover",
            "tribute",
            "parody",
            "acapella",
            "slowed",
            "reverb",
            "nightcore",
            "8d",
            "lofi",
            "ringtone",
            "soundalike",
            "chopped",
            "screwed",
            "pitched",
            "live",
            "acoustic",
            "unplugged",
        ];
        const HARD_VARIANT_PHRASES: &[&str] = &[
            "lo fi",
            "sped up",
            "speed up",
            "a cappella",
            "backing track",
            "dub mix",
            "club mix",
            "extended mix",
            "vip mix",
            "radio edit",
            "piano version",
            "guitar version",
            "violin version",
            "type beat",
            "off vocal",
            "off vocals",
            "minus one",
        ];
        let cand_norm = Self::normalize(candidate_title);
        let want_norm = Self::normalize(wanted_title);
        if cand_norm.is_empty() {
            return false;
        }
        let cand_toks: HashSet<&str> = cand_norm.split(' ').filter(|t| !t.is_empty()).collect();
        let want_toks: HashSet<&str> = want_norm.split(' ').filter(|t| !t.is_empty()).collect();
        for tok in HARD_VARIANT_TOKENS {
            if cand_toks.contains(tok) && !want_toks.contains(tok) {
                return true;
            }
        }
        let cand_pad = format!(" {cand_norm} ");
        let want_pad = format!(" {want_norm} ");
        for phrase in HARD_VARIANT_PHRASES {
            let needle = format!(" {phrase} ");
            if cand_pad.contains(&needle) && !want_pad.contains(&needle) {
                return true;
            }
        }
        false
    }

    fn language_gate_ok(
        candidate_title: &str,
        candidate_album: &str,
        wanted_title: &str,
        wanted_artist: &str,
        wanted_album: &str,
    ) -> bool {
        let wanted_langs = MatchVocab::languages_of(&format!("{wanted_title} {wanted_album}"));
        let mut wanted_all = wanted_langs.clone();
        wanted_all.extend(MatchVocab::explicit_languages_of(wanted_artist));
        let cand_langs = MatchVocab::languages_of(&format!("{candidate_title} {candidate_album}"));
        if !wanted_langs.is_empty()
            && !cand_langs.is_empty()
            && wanted_langs.is_disjoint(&cand_langs)
        {
            return false;
        }
        let cand_explicit_title = MatchVocab::explicit_languages_of(candidate_title);
        if !cand_explicit_title.is_empty() && cand_explicit_title.is_disjoint(&wanted_all) {
            return false;
        }
        true
    }

    pub fn match_score(candidate: &YouTubeMusicTrack, title: &str, artist: &str) -> i32 {
        Self::match_score_with_album(candidate, title, artist, "")
    }

    pub fn match_score_with_album(
        candidate: &YouTubeMusicTrack,
        title: &str,
        artist: &str,
        album: &str,
    ) -> i32 {
        let wanted_title = Self::normalize(title);
        let wanted_artist = Self::normalize(artist);
        let candidate_title = Self::normalize(&candidate.title);
        let candidate_artist = Self::normalize(&candidate.artist);
        let title_sim = Self::similarity(&candidate.title, title).max(Self::similarity(
            &Self::base_title(&candidate.title),
            &Self::base_title(title),
        ));
        let artist_sim = Self::similarity(&candidate.artist, artist);
        let mut score = title_sim * 5 + artist_sim * 3;
        if candidate_title == wanted_title {
            score += 600;
        }
        if !wanted_artist.is_empty() && candidate_artist == wanted_artist {
            score += 350;
        }
        if !album.trim().is_empty() && !candidate.album.trim().is_empty() {
            let wanted_album = Self::normalize(album);
            let cand_album = Self::normalize(&candidate.album);
            let album_sim = Self::similarity(&candidate.album, album);
            if (!wanted_album.is_empty() && cand_album == wanted_album) || album_sim >= 80 {
                score += 350;
            } else if album_sim >= 55 {
                score += 150;
            } else if album_sim < 25 {
                score -= 100;
            }
        }
        let wanted_langs = MatchVocab::languages_of(&format!("{title} {album}"));
        if !wanted_langs.is_empty() {
            let cand_langs =
                MatchVocab::languages_of(&format!("{} {}", candidate.title, candidate.album));
            if !cand_langs.is_empty() && !wanted_langs.is_disjoint(&cand_langs) {
                score += 500;
            } else if cand_langs.is_empty() {
                score -= 250;
            }
        }
        let variant = MatchVocab::version_words();
        let wanted_variants: HashSet<String> = Self::tokens(title)
            .into_iter()
            .filter(|w| variant.contains(w.as_str()))
            .collect();
        let unexpected_count = Self::tokens(&candidate.title)
            .into_iter()
            .filter(|w| variant.contains(w.as_str()) && !wanted_variants.contains(w))
            .count() as i32;
        score -= unexpected_count * 250;
        score += Self::feat_bonus(&candidate.title, title);
        if !wanted_artist.is_empty() {
            let artist_contains = candidate_artist.contains(&wanted_artist)
                || wanted_artist.contains(&candidate_artist);
            let title_contains_artist = candidate_title.contains(&wanted_artist);
            if artist_sim < 35 && !artist_contains && !title_contains_artist {
                score -= 1000;
            }
        }
        if title_sim < 50 {
            score -= 1500;
        }
        score
    }

    fn passes_gates_with_album(
        c: &YouTubeMusicTrack,
        title: &str,
        clean_artist: &str,
        clean_album: &str,
    ) -> bool {
        if !Self::is_safe_title_match(&c.title, title, clean_artist) {
            return false;
        }
        if Self::has_unrequested_hard_variant(&c.title, title) {
            return false;
        }
        if !Self::language_gate_ok(&c.title, &c.album, title, clean_artist, clean_album) {
            return false;
        }
        if clean_artist.trim().is_empty() {
            return true;
        }
        let norm_c = Self::normalize(&c.artist);
        let norm_w = Self::normalize(clean_artist);
        Self::similarity(&c.artist, clean_artist) >= 30
            || (!norm_w.is_empty() && (norm_c.contains(&norm_w) || norm_w.contains(&norm_c)))
            || Self::normalize(&c.title).contains(&norm_w)
    }

    fn cached_row_still_faithful(
        cached: &YouTubeMusicTrack,
        title: &str,
        clean_artist: &str,
        clean_album: &str,
    ) -> bool {
        if !Self::passes_gates_with_album(cached, title, clean_artist, clean_album) {
            return false;
        }
        let variant = MatchVocab::version_words();
        let wanted_has_variant = Self::tokens(title)
            .iter()
            .any(|w| variant.contains(w.as_str()));
        let cached_has_variant = Self::tokens(&cached.title)
            .iter()
            .any(|w| variant.contains(w.as_str()));
        if !wanted_has_variant && cached_has_variant {
            return false;
        }
        if Self::feat_bonus(&cached.title, title) <= -600 {
            return false;
        }
        true
    }

    pub async fn find_best_match(
        &self,
        title: &str,
        artist: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Result<YouTubeMusicTrack, InnerTubeError> {
        self.find_best_match_with_album(title, artist, "", excluded_video_ids)
            .await
    }

    pub async fn find_best_match_with_album(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Result<YouTubeMusicTrack, InnerTubeError> {
        let trimmed_a = artist.trim();
        let clean_artist =
            if trimmed_a.is_empty() || trimmed_a.eq_ignore_ascii_case("unknown artist") {
                ""
            } else {
                artist
            };
        let clean_album = album.trim();
        let cache_key = format!(
            "v3|{}|{}|{}",
            Self::normalize(clean_artist),
            Self::normalize(title),
            Self::normalize(clean_album)
        );

        let mem_hit = self
            .match_cache
            .read()
            .ok()
            .and_then(|g| g.get(&cache_key).cloned());
        if let Some(cached) = mem_hit {
            if !excluded_video_ids.contains(&cached.video_id) && cached.duration_seconds > 0 {
                if Self::cached_row_still_faithful(&cached, title, clean_artist, clean_album) {
                    if let Ok(mut g) = self.match_cache.write() {
                        g.insert_lru(cache_key, cached.clone(), MAX_MATCH_CACHE_ENTRIES);
                    }
                    return Ok(cached);
                }
                if let Ok(mut g) = self.match_cache.write() {
                    g.remove(&cache_key);
                }
                if let Some(disk) = self.current_disk() {
                    disk.delete_matches_for_video(&cached.video_id);
                }
            }
        }

        if excluded_video_ids.is_empty() {
            if let Some(disk) = self.current_disk() {
                if let Some(row) = disk.load_match_entry(&cache_key) {
                    if !row.video_id.is_empty() {
                        let track = YouTubeMusicTrack {
                            video_id: row.video_id.clone(),
                            title: if row.title.is_empty() {
                                title.to_string()
                            } else {
                                row.title
                            },
                            artist: if row.artist.is_empty() {
                                artist.to_string()
                            } else {
                                row.artist
                            },
                            album: row.album,
                            artwork_url: row.artwork_url,
                            duration_seconds: row.duration_seconds,
                            ..Default::default()
                        };
                        if row.duration_seconds > 0
                            && Self::cached_row_still_faithful(
                                &track,
                                title,
                                clean_artist,
                                clean_album,
                            )
                        {
                            if let Ok(mut g) = self.match_cache.write() {
                                g.insert_lru(cache_key, track.clone(), MAX_MATCH_CACHE_ENTRIES);
                            }
                            return Ok(track);
                        } else if row.duration_seconds > 0 {
                            disk.delete_matches_for_video(&row.video_id);
                        }
                    }
                }
            }
        }

        // Append explicit language hint from album if not already in title so YT surfaces the right dub/original.
        let mut query = format!("{title} {artist}");
        if !clean_album.is_empty() {
            let title_langs = MatchVocab::explicit_languages_of(title);
            let album_langs = MatchVocab::explicit_languages_of(clean_album);
            let extra_langs: Vec<String> = album_langs
                .into_iter()
                .filter(|l| !title_langs.contains(l))
                .collect();
            if !extra_langs.is_empty() {
                query = format!("{query} {}", extra_langs.join(" "));
            }
        }
        let results = self.search_songs(&query, 30).await?;
        let pool: Vec<YouTubeMusicTrack> = results
            .into_iter()
            .filter(|c| !c.video_id.is_empty() && !excluded_video_ids.contains(&c.video_id))
            .collect();

        let variant = MatchVocab::version_words();
        let wanted_has_variant = Self::tokens(title)
            .iter()
            .any(|w| variant.contains(w.as_str()));
        let preferred: Vec<&YouTubeMusicTrack> = if !wanted_has_variant {
            let faithful: Vec<&YouTubeMusicTrack> = pool
                .iter()
                .filter(|c| {
                    !Self::tokens(&c.title)
                        .iter()
                        .any(|w| variant.contains(w.as_str()))
                })
                .collect();
            if faithful
                .iter()
                .any(|c| Self::passes_gates_with_album(c, title, clean_artist, clean_album))
            {
                faithful
            } else {
                pool.iter().collect()
            }
        } else {
            pool.iter().collect()
        };

        let mut best: Option<&YouTubeMusicTrack> = None;
        let mut best_score = i32::MIN;
        for c in preferred {
            if !Self::passes_gates_with_album(c, title, clean_artist, clean_album) {
                continue;
            }
            let score = Self::match_score_with_album(c, title, clean_artist, clean_album);
            if score > best_score {
                best_score = score;
                best = Some(c);
            }
        }

        let Some(best_track) = best.cloned() else {
            return Err(InnerTubeError::NoReliableMatch(format!(
                "No reliable YouTube Music match found for {title} by {artist}"
            )));
        };

        if let Ok(mut g) = self.match_cache.write() {
            g.insert_lru(
                cache_key.clone(),
                best_track.clone(),
                MAX_MATCH_CACHE_ENTRIES,
            );
        }
        if let Some(disk) = self.current_disk() {
            disk.save_match_entry(
                &cache_key,
                &best_track.video_id,
                &best_track.title,
                &best_track.artist,
                &best_track.album,
                &best_track.artwork_url,
                best_track.duration_seconds,
            );
        }
        Ok(best_track)
    }

    pub async fn find_best_match_or_null(
        &self,
        title: &str,
        artist: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Option<YouTubeMusicTrack> {
        self.find_best_match(title, artist, excluded_video_ids)
            .await
            .ok()
    }

    pub async fn find_best_match_with_album_or_null(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Option<YouTubeMusicTrack> {
        self.find_best_match_with_album(title, artist, album, excluded_video_ids)
            .await
            .ok()
    }

    pub fn primary_artist_for_match(artist: &str) -> String {
        static RE_FEAT_SPLIT: OnceLock<Regex> = OnceLock::new();
        static RE_COMMA_THE_AND: OnceLock<Regex> = OnceLock::new();
        static RE_COMMA_AMP: OnceLock<Regex> = OnceLock::new();

        let head = artist.split(';').next().unwrap_or("").trim();
        if head.is_empty() {
            return String::new();
        }
        let s = RE_FEAT_SPLIT
            .get_or_init(|| Regex::new(r"(?i)\s+[(\[]?(?:feat\.?|ft\.?|featuring)\b").unwrap())
            .split(head)
            .next()
            .unwrap_or("")
            .trim();
        if s.is_empty() {
            return String::new();
        }
        if RE_COMMA_THE_AND
            .get_or_init(|| Regex::new(r"(?i),\s*(the|and)\b").unwrap())
            .is_match(s)
            && !s.contains(" & ")
        {
            return s.to_string();
        }
        let lower = s.to_lowercase();
        if lower == "unknown artist" || lower == "various artists" || lower == "unknown" {
            return String::new();
        }
        RE_COMMA_AMP
            .get_or_init(|| Regex::new(r"\s*[,&]\s*").unwrap())
            .split(s)
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    }

    fn has_known_artist(artist: &str) -> bool {
        let norm = Self::normalize(artist);
        !norm.is_empty()
            && norm != "unknown artist"
            && norm != "various artists"
            && norm != "unknown"
    }

    fn candidate_shares_artist(c: &YouTubeMusicTrack, artist: &str) -> bool {
        if !Self::has_known_artist(artist) {
            return true;
        }
        let primary = Self::primary_artist_for_match(artist);
        let check_artist = if primary.is_empty() { artist } else { &primary };
        let norm_c_artist = Self::normalize(&c.artist);
        let norm_c_title = Self::normalize(&c.title);
        for candidate_a in [artist, check_artist] {
            let norm_w = Self::normalize(candidate_a);
            if norm_w.is_empty() {
                continue;
            }
            if Self::similarity(&c.artist, candidate_a) >= 30
                || norm_c_artist.contains(&norm_w)
                || (!norm_c_artist.is_empty() && norm_w.contains(&norm_c_artist))
                || norm_c_title.contains(&norm_w)
            {
                return true;
            }
        }
        let stop = ["the", "and", "feat", "ft", "featuring", "with"];
        let artist_tokens: HashSet<String> = Self::tokens(artist)
            .into_iter()
            .filter(|t| t.chars().count() >= 2 && !stop.contains(&t.as_str()))
            .collect();
        if artist_tokens.is_empty() {
            return false;
        }
        let hay = Self::tokens(&format!("{} {}", c.artist, c.title));
        artist_tokens.intersection(&hay).next().is_some()
    }

    pub async fn find_best_effort_match_or_null(
        &self,
        title: &str,
        artist: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Option<YouTubeMusicTrack> {
        self.find_best_effort_match_with_album_or_null(title, artist, "", excluded_video_ids)
            .await
    }

    pub async fn find_best_effort_match_with_album_or_null(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        excluded_video_ids: &HashSet<String>,
    ) -> Option<YouTubeMusicTrack> {
        if title.trim().is_empty() {
            PlayDiag::log(&format!(
                "match MISS all-tiers (empty title) artist=\"{artist}\""
            ));
            return None;
        }
        if let Ok(Ok(strict)) = tokio::time::timeout(
            Duration::from_secs(5),
            self.find_best_match_with_album(title, artist, album, excluded_video_ids),
        )
        .await
        {
            PlayDiag::log(&format!(
                "match HIT strict \"{title}\" — \"{}\" [{}] by \"{}\"",
                strict.title, strict.video_id, strict.artist
            ));
            return Some(strict);
        }

        let primary = Self::primary_artist_for_match(artist);
        if !primary.is_empty() && Self::normalize(&primary) != Self::normalize(artist) {
            if let Ok(Ok(m)) = tokio::time::timeout(
                Duration::from_secs(5),
                self.find_best_match_with_album(title, &primary, album, excluded_video_ids),
            )
            .await
            {
                PlayDiag::log(&format!(
                    "match HIT primary \"{title}\" — \"{}\" [{}] (as \"{primary}\")",
                    m.title, m.video_id
                ));
                return Some(m);
            }
        }

        let known_artist = Self::has_known_artist(artist);
        // Never fall back to blank-artist matching during retry after playback
        // failure when the track has a known artist, and always reject covers
        // from unrelated artists.
        if !known_artist || excluded_video_ids.is_empty() {
            if let Ok(Ok(m)) = tokio::time::timeout(
                Duration::from_secs(5),
                self.find_best_match_with_album(title, "", album, excluded_video_ids),
            )
            .await
            {
                if Self::candidate_shares_artist(&m, artist) {
                    PlayDiag::log(&format!(
                        "match HIT title-only \"{title}\" — \"{}\" [{}] by \"{}\"",
                        m.title, m.video_id, m.artist
                    ));
                    return Some(m);
                }
                PlayDiag::log(&format!(
                    "match REJECT title-only \"{title}\" — \"{}\" [{}] by \"{}\" (wanted \"{artist}\")",
                    m.title, m.video_id, m.artist
                ));
            }
        }

        let core = Self::core_song_title(title, artist);
        if !core.is_empty() && Self::normalize(&core) != Self::normalize(title) {
            let candidates: Vec<&str> = if !known_artist || excluded_video_ids.is_empty() {
                vec![
                    if !primary.is_empty() {
                        &primary
                    } else {
                        artist
                    },
                    "",
                ]
            } else {
                vec![if !primary.is_empty() {
                    &primary
                } else {
                    artist
                }]
            };
            for a in candidates {
                if let Ok(Ok(m)) = tokio::time::timeout(
                    Duration::from_secs(5),
                    self.find_best_match_with_album(&core, a, album, excluded_video_ids),
                )
                .await
                {
                    if !a.is_empty() || Self::candidate_shares_artist(&m, artist) {
                        PlayDiag::log(&format!(
                            "match HIT core \"{core}\" — \"{}\" [{}]",
                            m.title, m.video_id
                        ));
                        return Some(m);
                    }
                }
            }

            let q = format!("{core} {primary}");
            if let Ok(Ok(pool)) =
                tokio::time::timeout(Duration::from_secs(6), self.search_mixed(&q, 20)).await
            {
                let core_tokens = Self::tokens(&core);
                let artist_tokens = Self::tokens(if !primary.is_empty() {
                    &primary
                } else {
                    artist
                });
                let mut best_mixed: Option<(i32, YouTubeMusicTrack)> = None;
                for c in pool {
                    if c.video_id.is_empty() || excluded_video_ids.contains(&c.video_id) {
                        continue;
                    }
                    if Self::has_unrequested_hard_variant(&c.title, title)
                        || !Self::language_gate_ok(&c.title, &c.album, title, artist, album)
                        || !Self::candidate_shares_artist(&c, artist)
                    {
                        continue;
                    }
                    let hay = Self::tokens(&format!("{} {}", c.title, c.artist));
                    if !core_tokens.is_empty()
                        && core_tokens.is_subset(&hay)
                        && (artist_tokens.is_empty()
                            || artist_tokens.intersection(&hay).next().is_some())
                    {
                        let s = Self::match_score_with_album(&c, title, artist, album);
                        if best_mixed.as_ref().map_or(true, |(bs, _)| s > *bs) {
                            best_mixed = Some((s, c));
                        }
                    }
                }
                if let Some((_, c)) = best_mixed {
                    PlayDiag::log(&format!(
                        "match HIT mixed \"{core}\" — \"{}\" [{}]",
                        c.title, c.video_id
                    ));
                    return Some(c);
                }
            }
        }
        None
    }

    pub fn core_song_title(title: &str, artist: &str) -> String {
        static RE_HANDLE: OnceLock<Regex> = OnceLock::new();
        static RE_NOISE: OnceLock<Regex> = OnceLock::new();
        static RE_FEAT: OnceLock<Regex> = OnceLock::new();
        static RE_DASH: OnceLock<Regex> = OnceLock::new();
        static RE_SPACES: OnceLock<Regex> = OnceLock::new();

        let s1 = RE_HANDLE
            .get_or_init(|| Regex::new(r"@\w+").unwrap())
            .replace_all(title, " ");
        let s2 = RE_NOISE
            .get_or_init(|| {
                Regex::new(r"(?i)[\(\[][^\)\]]*(?:video|official|lyric|audio|visuali[sz]er|amv|\bmv\b|remaster|hd|4k)[^\)\]]*[\)\]]").unwrap()
            })
            .replace_all(&s1, " ");
        let mut s = RE_FEAT
            .get_or_init(|| Regex::new(r"(?i)\s+[(\[]?(?:feat\.?|ft\.?|featuring)\b").unwrap())
            .split(&s2)
            .next()
            .unwrap_or("")
            .to_string();

        if let Some(m) = RE_DASH
            .get_or_init(|| Regex::new(r"\s[-–—]\s").unwrap())
            .find(&s)
        {
            let head = &s[..m.start()];
            let a = Self::normalize(artist);
            let h = Self::normalize(head);
            if !h.is_empty() && !a.is_empty() && (a.contains(&h) || h.contains(&a)) {
                s = s[m.end()..].to_string();
            }
        }
        RE_SPACES
            .get_or_init(|| Regex::new(r"\s+").unwrap())
            .replace_all(&s, " ")
            .trim()
            .to_string()
    }

    pub fn remember_match(
        &self,
        track: &YouTubeMusicTrack,
        title: Option<&str>,
        artist: Option<&str>,
    ) {
        if track.video_id.is_empty() {
            return;
        }
        let cache_key = format!(
            "v2|{}|{}",
            Self::normalize(artist.unwrap_or(&track.artist)),
            Self::normalize(title.unwrap_or(&track.title))
        );
        if let Ok(mut g) = self.match_cache.write() {
            g.insert_lru(cache_key.clone(), track.clone(), MAX_MATCH_CACHE_ENTRIES);
        }
        if let Some(disk) = self.current_disk() {
            disk.save_match_entry(
                &cache_key,
                &track.video_id,
                &track.title,
                &track.artist,
                &track.album,
                &track.artwork_url,
                track.duration_seconds,
            );
        }
    }

    pub async fn is_playable(&self, title: &str, artist: &str) -> bool {
        let empty = HashSet::new();
        self.find_best_effort_match_or_null(title, artist, &empty)
            .await
            .is_some()
    }

    pub fn invalidate_cache(&self, video_id: &str) {
        let prefix = format!("{video_id}|");
        if let Ok(mut g) = self.stream_cache.write() {
            g.retain(|k, _| !k.starts_with(&prefix));
        }
        if let Ok(mut g) = self.match_cache.write() {
            g.retain(|_, v| v.video_id != video_id);
        }
        if let Some(disk) = self.current_disk() {
            disk.delete_stream_entries(video_id);
            disk.delete_matches_for_video(video_id);
        }
    }

    // Stream Resolution & Caching

    pub fn prefetch_stream(self: &Arc<Self>, video_id: &str) {
        self.prefetch_next_track(video_id);
    }

    /// Background pre-resolve for the next queue track, bounded by a 120s
    /// deadline and deduplicated by single-flight inflight map.
    pub fn prefetch_next_track(self: &Arc<Self>, video_id: &str) {
        if video_id.is_empty() {
            return;
        }
        if self.peek_cached_stream(video_id, false).is_some() {
            return;
        }
        let me = Arc::clone(self);
        let vid = video_id.to_string();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(
                Duration::from_secs(PREFETCH_DEADLINE_SECS),
                me.resolve_audio_stream(&vid, false, false),
            )
            .await;
        });
    }

    pub fn peek_cached_stream(
        &self,
        video_id: &str,
        prefer_smallest: bool,
    ) -> Option<ResolvedStream> {
        if video_id.is_empty() {
            return None;
        }
        let auth_scope = self.playback_auth_scope();
        let now_ms = now_unix_ms();
        let guard = self.stream_cache.read().ok()?;
        let mut freshest: Option<&CachedStream> = None;
        for e in guard.values() {
            if e.stream.url.is_empty() || !e.stream.cache_key.contains(video_id) {
                continue;
            }
            let is_min = e.stream.cache_key.starts_with("youtube-min:");
            if is_min != prefer_smallest {
                continue;
            }
            if e.auth_scope != auth_scope {
                continue;
            }
            if !Self::is_fresh(e, now_ms) {
                continue;
            }
            if freshest.is_none_or(|prev| e.cached_at_ms > prev.cached_at_ms) {
                freshest = Some(e);
            }
        }
        freshest.map(|e| e.stream.clone())
    }

    pub async fn resolve_audio_stream(
        &self,
        video_id: &str,
        force_refresh: bool,
        prefer_smallest: bool,
    ) -> Option<ResolvedStream> {
        if video_id.is_empty() {
            return None;
        }
        let auth_scope = self.playback_auth_scope();
        let now_ms = now_unix_ms();

        if !force_refresh {
            if let Some(peek) = self.peek_cached_stream(video_id, prefer_smallest) {
                let mut hit_client = String::new();
                let mut hit_itag: i64 = -1;
                let parts: Vec<&str> = peek.cache_key.split(':').collect();
                if parts.len() >= 5 && (parts[0] == "youtube" || parts[0] == "youtube-min") {
                    hit_client = parts[2].to_string();
                    hit_itag = parts[3].parse::<i64>().unwrap_or(-1);
                }
                log_stream(
                    "cache-hit",
                    video_id,
                    &hit_client,
                    hit_itag,
                    &peek.mime_type,
                    Self::expiry_state(peek.expires_at),
                    0,
                    0,
                    "",
                );
                return Some(peek);
            }
            if let Ok(mut g) = self.stream_cache.write() {
                g.retain(|_, c| {
                    !(c.stream.cache_key.contains(video_id) && !Self::is_fresh(c, now_ms))
                });
            }
        } else if let Ok(mut g) = self.stream_cache.write() {
            let prefix = format!("{video_id}|");
            g.retain(|k, _| !k.starts_with(&prefix));
        }

        let tier = if prefer_smallest { "min" } else { "max" };
        let request_key = format!("{video_id}|{auth_scope}|{tier}");

        let existing_rx = {
            let inflight = self.inflight.lock().await;
            inflight.get(&request_key).cloned()
        };
        if let Some(mut rx) = existing_rx {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
            return rx.borrow().as_ref().and_then(|res| res.clone());
        }

        let (tx, rx) = watch::channel(None);
        {
            let mut inflight = self.inflight.lock().await;
            inflight.insert(request_key.clone(), rx);
        }

        let mut resolved = self
            .resolve_audio_stream_internal(video_id, &auth_scope, prefer_smallest)
            .await;
        if resolved.is_none() {
            if let Some(replacement) = self.resolve_replacement_video_id(video_id).await {
                DiagnosticsLog::info(&format!(
                    "stream_resolve replacement video_id={video_id} -> {replacement}"
                ));
                resolved = self
                    .resolve_audio_stream_internal(&replacement, &auth_scope, prefer_smallest)
                    .await;
            }
        }

        let _ = tx.send(Some(resolved.clone()));
        {
            let mut inflight = self.inflight.lock().await;
            inflight.remove(&request_key);
        }
        resolved
    }

    async fn resolve_audio_stream_internal(
        &self,
        video_id: &str,
        auth_scope: &str,
        prefer_smallest: bool,
    ) -> Option<ResolvedStream> {
        let _ = tokio::time::timeout(Duration::from_secs(4), self.ensure_config()).await;
        let visitor_data = self.current_web_config().2;

        let mut script: Option<PlayerScript> = None;
        let mut sts: Option<i64> = None;
        let mut player_po_token: Option<String> = None;
        let mut gvs_po_token: Option<String> = None;
        let mut aux_ready = false;

        let available = self.ordered_fast_clients(video_id);
        if available.is_empty() {
            log_stream(
                "resolve-failed",
                video_id,
                "",
                -1,
                "",
                "unknown",
                0,
                0,
                "all clients cooling down",
            );
            return None;
        }

        // A client that only offers a muxed video file (itag 18, ~96 kbps AAC) is kept as a
        // last resort; the next clients usually have audio-only Opus/AAC.
        let mut muxed: Option<(&'static PlayerClient, StreamCandidate)> = None;
        let mut chosen: Option<(&'static PlayerClient, StreamCandidate)> = None;
        for client in available {
            if client.requires_cipher() && !aux_ready {
                aux_ready = true;
                let (scr_res, po_res) = tokio::join!(
                    tokio::time::timeout(
                        Duration::from_secs(8),
                        self.decipher.script_for(video_id)
                    ),
                    tokio::time::timeout(
                        Duration::from_secs(9),
                        self.mint_po_token(video_id, false)
                    )
                );
                script = scr_res.ok().flatten();
                sts = script.as_ref().and_then(|s| s.sts);
                if let Ok(Some(po)) = po_res {
                    if !po.player_token.is_empty() {
                        player_po_token = Some(po.player_token);
                    }
                    if !po.session_token.is_empty() {
                        gvs_po_token = Some(po.session_token);
                    }
                }
            }

            let gvs_arg = if visitor_data.is_some() {
                gvs_po_token.as_deref()
            } else {
                None
            };
            let res = tokio::time::timeout(
                FAST_CLIENT_TIMEOUT,
                self.resolve_direct_client_stream(
                    video_id,
                    client,
                    visitor_data.as_deref(),
                    sts,
                    script.as_ref(),
                    player_po_token.as_deref(),
                    gvs_arg,
                    auth_scope,
                    prefer_smallest,
                ),
            )
            .await;

            // VISIONOS serves full-file ranges (Native skips its probe too); everyone else must
            // prove the URL plays past the 1 MiB cut-off, or mpv stalls on it ("pauses").
            let res = match res {
                Ok(Ok(candidate)) if client.name != FAST_PREFERRED_CLIENT => {
                    if self.probe_playback_url(&candidate.stream).await {
                        Ok(Ok(candidate))
                    } else {
                        Ok(Err(InnerTubeError::InvalidState(format!(
                            "{} url failed playback probe",
                            client.key()
                        ))))
                    }
                }
                other => other,
            };
            match res {
                Ok(Ok(candidate)) if candidate.is_audio_only => {
                    chosen = Some((client, candidate));
                    break;
                }
                Ok(Ok(candidate)) => {
                    if muxed.is_none() {
                        muxed = Some((client, candidate));
                    }
                }
                Ok(Err(InnerTubeError::ConfirmedUnplayable(msg))) => {
                    let ckey = client.key();
                    self.cool_client(video_id, &ckey, Some(auth_scope));
                    DiagnosticsLog::info(&format!(
                        "stream_resolve_fail video_id={video_id} client={ckey} confirmed_unplayable={}",
                        safe_error_detail(&msg)
                    ));
                    log_stream(
                        "client-resolve-failed",
                        video_id,
                        &ckey,
                        -1,
                        "",
                        "unknown",
                        0,
                        0,
                        &safe_error_detail(&msg),
                    );
                    return None;
                }
                Ok(Err(err)) => {
                    let ckey = client.key();
                    self.cool_client(video_id, &ckey, Some(auth_scope));
                    DiagnosticsLog::info(&format!(
                        "stream_resolve_fail video_id={video_id} client={ckey} err={}",
                        safe_error_detail(&err.to_string())
                    ));
                    log_stream(
                        "client-resolve-failed",
                        video_id,
                        &ckey,
                        -1,
                        "",
                        "unknown",
                        0,
                        0,
                        &safe_error_detail(&err.to_string()),
                    );
                }
                Err(_) => {
                    let ckey = client.key();
                    self.cool_client(video_id, &ckey, Some(auth_scope));
                    log_stream(
                        "client-resolve-failed",
                        video_id,
                        &ckey,
                        -1,
                        "",
                        "unknown",
                        0,
                        0,
                        "client timeout",
                    );
                }
            }
        }

        let (client, candidate) = chosen.or(muxed)?;
        if let Ok(mut g) = self.last_successful_client_name.write() {
            *g = Some(client.name.to_string());
        }
        let ckey = client.key();
        self.cache_resolved_stream(
            video_id,
            &candidate,
            &ckey,
            auth_scope,
            now_unix_ms(),
            prefer_smallest,
        );
        if let Ok(mut g) = self.last_resolved.write() {
            g.insert_lru(
                video_id.to_string(),
                ResolvedRef {
                    client_profile: ckey.clone(),
                    auth_scope: auth_scope.to_string(),
                },
                MAX_LAST_RESOLVED_ENTRIES,
            );
        }
        log_stream(
            "resolved",
            video_id,
            &ckey,
            candidate.itag,
            &candidate.stream.mime_type,
            Self::expiry_state(candidate.stream.expires_at),
            0,
            0,
            "",
        );
        Some(candidate.stream)
    }

    pub async fn resolve_music_video(&self, video_id: &str) -> Vec<MusicVideoStream> {
        self.resolve_music_video_for_track(video_id, None, None, None)
            .await
    }

    pub async fn resolve_music_video_for_track(
        &self,
        video_id: &str,
        title: Option<&str>,
        artist: Option<&str>,
        duration_sec: Option<i64>,
    ) -> Vec<MusicVideoStream> {
        let _ = tokio::time::timeout(Duration::from_secs(4), self.ensure_config()).await;
        let clean_title = title.map(str::trim).filter(|t| !t.is_empty());
        let mut was_atv = false;
        let mut direct_attempted = false;
        if !video_id.is_empty() {
            let mvt = if clean_title.is_some() {
                self.fetch_music_video_type(video_id).await
            } else {
                None
            };
            match mvt.as_deref() {
                Some("MUSIC_VIDEO_TYPE_ATV") => {
                    was_atv = true;
                }
                Some("MUSIC_VIDEO_TYPE_OMV") => {
                    direct_attempted = true;
                    let (streams, is_atv) = self.resolve_video_id_streams(video_id).await;
                    if !streams.is_empty() {
                        DiagnosticsLog::info(&format!(
                            "music-video resolved direct video_id={video_id} streams={}",
                            streams.len()
                        ));
                        return streams;
                    }
                    was_atv = is_atv;
                }
                _ if clean_title.is_none() => {
                    let (streams, _is_atv) = self.resolve_video_id_streams(video_id).await;
                    if !streams.is_empty() {
                        DiagnosticsLog::info(&format!(
                            "music-video resolved direct video_id={video_id} streams={}",
                            streams.len()
                        ));
                        return streams;
                    }
                    return Vec::new();
                }
                _ => {}
            }
        }
        if let Some(title) = clean_title {
            let exclude = if was_atv || direct_attempted {
                video_id
            } else {
                ""
            };
            let candidates = self
                .find_music_video_candidates(
                    title,
                    artist.unwrap_or(""),
                    duration_sec.unwrap_or(0),
                    exclude,
                )
                .await;
            if candidates.is_empty() {
                DiagnosticsLog::info(&format!(
                    "music-video none found src_id={video_id} was_atv={was_atv} title=\"{title}\""
                ));
            } else {
                for (mv_id, meta_checked) in candidates.into_iter().take(3) {
                    if !meta_checked
                        && self.fetch_music_video_type(&mv_id).await.as_deref()
                            == Some("MUSIC_VIDEO_TYPE_ATV")
                    {
                        DiagnosticsLog::info(&format!(
                            "music-video skip atv src_id={video_id} mv_id={mv_id}"
                        ));
                        continue;
                    }
                    let (streams, is_atv) = self.resolve_video_id_streams(&mv_id).await;
                    DiagnosticsLog::info(&format!(
                        "music-video search src_id={video_id} was_atv={was_atv} mv_id={mv_id} is_atv={is_atv} streams={}",
                        streams.len()
                    ));
                    if !is_atv && !streams.is_empty() {
                        return streams;
                    }
                }
            }
        }
        Vec::new()
    }

    /// Native's `resolveCanonicalCatalogVideoId`: when a catalogue video ID is dead on every
    /// client ("This video is not available"), YouTube Music's resolve_url often returns the
    /// re-released replacement ID.
    async fn resolve_replacement_video_id(&self, video_id: &str) -> Option<String> {
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/navigation/resolve_url?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "url": format!("{MUSIC_ORIGIN}/watch?v={video_id}"),
        });
        let root = tokio::time::timeout(
            Duration::from_secs(6),
            self.post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                Some(MUSIC_ORIGIN),
                Some(&format!("{MUSIC_ORIGIN}/")),
                visitor.as_deref(),
                1,
                None,
                None,
            ),
        )
        .await
        .ok()?
        .ok()?;
        root.pointer("/endpoint/watchEndpoint/videoId")
            .and_then(Value::as_str)
            .filter(|id| {
                *id != video_id
                    && id.len() == 11
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .map(str::to_string)
    }

    async fn fetch_music_video_type(&self, video_id: &str) -> Option<String> {
        let (api_key, client_ver, visitor) = self.current_web_config();
        let url = format!("{MUSIC_API}/player?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": video_id,
        });
        let root = tokio::time::timeout(
            Duration::from_secs(3),
            self.post_json(
                &url,
                &body,
                "WEB_REMIX",
                &client_ver,
                WEB_USER_AGENT,
                false,
                Some(MUSIC_ORIGIN),
                Some(&format!("{MUSIC_ORIGIN}/")),
                visitor.as_deref(),
                1,
                None,
                None,
            ),
        )
        .await
        .ok()?
        .ok()?;
        root.pointer("/videoDetails/musicVideoType")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    async fn resolve_video_id_streams(&self, video_id: &str) -> (Vec<MusicVideoStream>, bool) {
        if video_id.is_empty() {
            return (Vec::new(), false);
        }
        let mut pot: Option<String> = None;
        let mut pot_checked = false;
        let mut script: Option<PlayerScript> = None;
        let clients = self.ordered_fast_clients(video_id);
        for client in clients.into_iter().take(3) {
            // VISIONOS / IOS / ANDROID_VR video URLs don't require a PO token or JS cipher;
            // only mint a PO token lazily if we fall back past them.
            if !matches!(client.name, "VISIONOS" | "IOS" | "ANDROID_VR") && !pot_checked {
                pot_checked = true;
                pot = tokio::time::timeout(
                    Duration::from_secs(5),
                    self.mint_po_token(video_id, false),
                )
                .await
                .ok()
                .flatten()
                .map(|p| p.session_token)
                .filter(|s| !s.is_empty());
            }
            if client.requires_cipher() && script.is_none() {
                script = tokio::time::timeout(
                    Duration::from_secs(8),
                    self.decipher.script_for(video_id),
                )
                .await
                .ok()
                .flatten();
            }
            if let Ok(Ok((options, is_atv))) = tokio::time::timeout(
                FAST_CLIENT_TIMEOUT,
                self.music_video_options(video_id, client, script.as_ref(), pot.as_deref()),
            )
            .await
            {
                if is_atv {
                    return (Vec::new(), true);
                }
                if !options.is_empty() {
                    return (options, false);
                }
            }
        }
        (Vec::new(), false)
    }

    async fn search_youtube_videos(&self, query: &str, limit: usize) -> Vec<MusicVideoCandidate> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let (api_key, _client_ver, visitor) = self.current_web_config();
        let url = format!("{YOUTUBE_API}/search?key={api_key}&prettyPrint=false");
        let body = json!({
            "context": self.build_context(
                "WEB",
                "2.20250101.00.00",
                visitor.as_deref(),
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "query": q,
        });
        let ref_url = format!("{YOUTUBE_ORIGIN}/");
        let Ok(root) = self
            .post_json(
                &url,
                &body,
                "WEB",
                "2.20250101.00.00",
                WEB_USER_AGENT,
                false,
                Some(YOUTUBE_ORIGIN),
                Some(&ref_url),
                visitor.as_deref(),
                1,
                Some(Duration::from_secs(6)),
                None,
            )
            .await
        else {
            return Vec::new();
        };
        Self::parse_youtube_search_videos(&root, limit)
    }

    fn parse_view_count(text: &str) -> u64 {
        let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
        digits.parse::<u64>().unwrap_or(0)
    }

    fn parse_youtube_search_videos(root: &Value, limit: usize) -> Vec<MusicVideoCandidate> {
        let mut renderers = Vec::new();
        collect_objects(root, "videoRenderer", &mut renderers);
        let mut out = Vec::new();
        for (idx, r) in renderers.into_iter().enumerate() {
            let video_id = r
                .get("videoId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if video_id.is_empty() {
                continue;
            }
            let title = r
                .get("title")
                .and_then(|t| {
                    t.get("runs").and_then(runs_text).or_else(|| {
                        t.get("simpleText")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                })
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let channel = r
                .get("ownerText")
                .or_else(|| r.get("shortBylineText"))
                .and_then(|o| o.get("runs"))
                .and_then(runs_text)
                .unwrap_or_default();
            let duration_seconds = r
                .get("lengthText")
                .and_then(|l| l.get("simpleText"))
                .and_then(Value::as_str)
                .and_then(Self::parse_duration)
                .unwrap_or(0);
            let view_count = r
                .get("viewCountText")
                .and_then(|v| {
                    v.get("simpleText")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| v.get("runs").and_then(runs_text))
                })
                .map(|s| Self::parse_view_count(&s))
                .unwrap_or(0);
            let verified = r
                .get("ownerBadges")
                .and_then(Value::as_array)
                .is_some_and(|arr| {
                    arr.iter().any(|b| {
                        b.pointer("/metadataBadgeRenderer/style")
                            .and_then(Value::as_str)
                            .is_some_and(|s| s.contains("VERIFIED"))
                    })
                });
            out.push(MusicVideoCandidate {
                track: YouTubeMusicTrack {
                    video_id: video_id.to_string(),
                    title,
                    artist: channel,
                    duration_seconds,
                    ..Default::default()
                },
                view_count,
                verified,
                from_ytm: false,
                rank: idx,
                is_omv: false,
                meta_hint: String::new(),
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    /// The part of a song people replay most and its view count, from the YouTube page of the
    /// same upload. Sent signed out, so it adds nothing to the listener's history.
    pub async fn song_moments(&self, video_id: &str) -> Result<SongMoments, InnerTubeError> {
        const VERSION: &str = "2.20261210.01.00";
        let body = json!({
            "context": {"client": {
                "clientName": "WEB", "clientVersion": VERSION, "hl": "en", "gl": "US",
            }},
            "videoId": video_id,
        });
        let root = self
            .post_json(
                &format!("{YOUTUBE_API}/next?prettyPrint=false"),
                &body,
                "WEB",
                VERSION,
                WEB_USER_AGENT,
                false,
                Some(YOUTUBE_ORIGIN),
                Some(&format!("{YOUTUBE_ORIGIN}/")),
                None,
                1,
                Some(Duration::from_secs(8)),
                None,
            )
            .await?;
        Ok(parse_song_moments(&root))
    }

    async fn fetch_video_player_meta(
        &self,
        video_id: &str,
    ) -> Option<(String, String, bool, bool, u64, String)> {
        let (api_key, client_ver, visitor) = self.current_web_config();
        let yt_url = format!("{YOUTUBE_API}/player?key={api_key}&prettyPrint=false");
        let mut yt_client = json!({
            "clientName": "WEB",
            "clientVersion": "2.20250101.00.00",
            "hl": "en",
            "gl": "US",
        });
        if let Some(v) = visitor.as_deref().filter(|s| !s.is_empty()) {
            yt_client["visitorData"] = json!(v);
        }
        let yt_body = json!({
            "context": { "client": yt_client },
            "videoId": video_id,
        });
        let ytm_url = format!("{MUSIC_API}/player?key={api_key}&prettyPrint=false");
        let ytm_body = json!({
            "context": self.web_context(&client_ver, visitor.as_deref()),
            "videoId": video_id,
        });
        let yt_ref = format!("{YOUTUBE_ORIGIN}/");
        let ytm_ref = format!("{MUSIC_ORIGIN}/");

        let (yt_res, ytm_res) = tokio::join!(
            tokio::time::timeout(
                Duration::from_secs(3),
                self.post_json(
                    &yt_url,
                    &yt_body,
                    "WEB",
                    "2.20250101.00.00",
                    WEB_USER_AGENT,
                    false,
                    Some(YOUTUBE_ORIGIN),
                    Some(&yt_ref),
                    visitor.as_deref(),
                    1,
                    None,
                    None,
                ),
            ),
            tokio::time::timeout(
                Duration::from_secs(3),
                self.post_json(
                    &ytm_url,
                    &ytm_body,
                    "WEB_REMIX",
                    &client_ver,
                    WEB_USER_AGENT,
                    false,
                    Some(MUSIC_ORIGIN),
                    Some(&ytm_ref),
                    visitor.as_deref(),
                    1,
                    None,
                    None,
                ),
            ),
        );

        let yt_root = yt_res.ok().and_then(Result::ok);
        let ytm_root = ytm_res.ok().and_then(Result::ok);
        if yt_root.is_none() && ytm_root.is_none() {
            return None;
        }
        let yt_details = yt_root.as_ref().and_then(|r| r.get("videoDetails"));
        let ytm_details = ytm_root.as_ref().and_then(|r| r.get("videoDetails"));

        // Prefer YouTube WEB player metadata: WEB_REMIX strips uploader/artist & "Full Video Song"
        // qualifiers from many label MVs (e.g. T-Series uploads) and replaces author with playlist names.
        let yt_title = yt_details
            .map(|d| val_str(d.get("title")))
            .unwrap_or_default();
        let ytm_title = ytm_details
            .map(|d| val_str(d.get("title")))
            .unwrap_or_default();
        let title = if !yt_title.is_empty() {
            yt_title
        } else {
            ytm_title
        };

        let yt_author = yt_details
            .map(|d| val_str(d.get("author")))
            .unwrap_or_default();
        let ytm_author = ytm_details
            .map(|d| val_str(d.get("author")))
            .unwrap_or_default();
        let author = if !yt_author.is_empty() {
            yt_author
        } else {
            ytm_author
        };

        let mvt = ytm_details
            .and_then(|d| d.get("musicVideoType"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let parse_vc = |d: &Value| -> Option<u64> {
            let v = d.get("viewCount")?;
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        };
        let view_count = yt_details
            .and_then(parse_vc)
            .or_else(|| ytm_details.and_then(parse_vc))
            .unwrap_or(0);
        let mut meta_parts: Vec<String> = Vec::new();
        if let Some(d) = yt_details {
            if let Some(kw) = d.get("keywords").and_then(Value::as_array) {
                for item in kw.iter().take(20) {
                    if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        meta_parts.push(s.to_string());
                    }
                }
            }
            if let Some(desc) = d.get("shortDescription").and_then(Value::as_str) {
                let snippet: String = desc.chars().take(800).collect();
                if !snippet.trim().is_empty() {
                    meta_parts.push(snippet);
                }
            }
        }
        Some((
            title,
            author,
            mvt == "MUSIC_VIDEO_TYPE_ATV",
            mvt == "MUSIC_VIDEO_TYPE_OMV",
            view_count,
            meta_parts.join(" "),
        ))
    }

    fn contains_non_latin_alpha(s: &str) -> bool {
        s.chars()
            .any(|c| c.is_alphabetic() && !c.is_ascii_alphabetic())
    }

    fn raw_word_tokens(value: &str) -> HashSet<String> {
        Self::normalize(value)
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn mv_query_title(title: &str, artist: &str) -> String {
        static RE_MV_PARENS: OnceLock<Regex> = OnceLock::new();
        static RE_MV_TAIL: OnceLock<Regex> = OnceLock::new();

        let base = Self::core_song_title(title, artist);
        let src = if base.is_empty() {
            title
        } else {
            base.as_str()
        };
        let s1 = RE_MV_PARENS
            .get_or_init(|| {
                Regex::new(r"(?i)[\(\[]\s*(?:from\s+[^\)\]]+|with\s+[^\)\]]+|(?:multilingual|film|movie|soundtrack|album|single|radio|original|extended|deluxe|bonus|clean|explicit)(?:\s+(?:version|edit|edition|mix|track))?)\s*[\)\]]").unwrap()
            })
            .replace_all(src, " ");
        let s2 = RE_MV_TAIL
            .get_or_init(|| {
                Regex::new(r#"(?i)\s+[-–—]\s+(?:from\s+["'].*|multilingual\s+version|film\s+version|soundtrack\s+version|radio\s+edit|remix)\s*$"#).unwrap()
            })
            .replace_all(&s1, " ");
        let cleaned = s2.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            src.to_string()
        } else {
            cleaned
        }
    }

    fn short_title_diluted(
        cand_title: &str,
        norm_title: &str,
        title_tokens: &HashSet<String>,
        artist_tokens: &HashSet<String>,
    ) -> bool {
        if title_tokens.len() > 2 || norm_title.is_empty() {
            return false;
        }
        static RE_SEGS: OnceLock<Regex> = OnceLock::new();
        static RE_BRACKETS: OnceLock<Regex> = OnceLock::new();
        const FRAMING: &[&str] = &[
            "full", "song", "new", "latest", "original", "mv", "remix", "version", "ft", "feat",
            "with",
        ];

        let re_segs = RE_SEGS.get_or_init(|| Regex::new(r"\||//|:|\s[-–—]\s").unwrap());
        let re_brackets = RE_BRACKETS.get_or_init(|| Regex::new(r"[\(\[][^\)\]]*[\)\]]").unwrap());

        let mut best_extra: Option<usize> = None;
        for raw_seg in re_segs.split(cand_title) {
            let seg_clean = re_brackets.replace_all(raw_seg, " ");
            let seg_norm = Self::normalize(&seg_clean);
            if seg_norm.is_empty() {
                continue;
            }
            let seg_toks = Self::tokens(&seg_clean);
            let seg_matches = seg_norm.contains(norm_title)
                || (!title_tokens.is_empty() && title_tokens.is_subset(&seg_toks));
            if !seg_matches {
                continue;
            }
            if seg_norm.starts_with(norm_title) {
                return false;
            }
            let extra = seg_toks
                .iter()
                .filter(|t| {
                    !title_tokens.contains(*t)
                        && !artist_tokens.contains(*t)
                        && !FRAMING.contains(&t.as_str())
                })
                .count();
            best_extra = Some(best_extra.map_or(extra, |prev| prev.min(extra)));
        }
        best_extra.is_some_and(|extra| extra > 3)
    }

    #[allow(clippy::too_many_arguments)]
    fn score_music_video_candidate(
        c: &MusicVideoCandidate,
        raw_track_title: &str,
        q_title: &str,
        artist: &str,
        title_tokens: &HashSet<String>,
        artist_tokens: &HashSet<String>,
        norm_title: &str,
        known_artist: bool,
        duration_sec: i64,
    ) -> Option<i32> {
        let cand_title_tokens = Self::tokens(&c.track.title);
        let cand_artist_tokens = Self::tokens(&c.track.artist);
        let cand_norm = Self::normalize(&c.track.title);
        let title_overlap = title_tokens.intersection(&cand_title_tokens).count();
        let title_ok = (!norm_title.is_empty() && cand_norm.contains(norm_title))
            || (!title_tokens.is_empty() && title_overlap * 2 >= title_tokens.len());
        if !title_ok {
            return None;
        }
        let mut cand_all_tokens = cand_title_tokens.clone();
        cand_all_tokens.extend(cand_artist_tokens.iter().cloned());
        let meta_tokens = if c.meta_hint.is_empty() {
            HashSet::new()
        } else {
            Self::tokens(&c.meta_hint)
        };
        let meta_shares_artist = known_artist
            && !artist_tokens.is_empty()
            && artist_tokens.intersection(&meta_tokens).next().is_some();
        let artist_matched = !known_artist
            || Self::candidate_shares_artist(&c.track, artist)
            || (!artist_tokens.is_empty()
                && artist_tokens
                    .intersection(&cand_all_tokens)
                    .next()
                    .is_some())
            || meta_shares_artist;
        let duration_close = duration_sec <= 0
            || c.track.duration_seconds <= 0
            || (c.track.duration_seconds - duration_sec).abs() <= 45;
        let strong_official_uncredited = (c.is_omv || (c.verified && c.view_count >= 500_000))
            && duration_close
            && title_tokens.len() >= 2
            && ((!norm_title.is_empty() && cand_norm.contains(norm_title))
                || title_overlap == title_tokens.len());
        if !artist_matched && !strong_official_uncredited {
            return None;
        }
        if duration_sec > 0 && c.track.duration_seconds > 0 {
            let diff = (c.track.duration_seconds - duration_sec).abs();
            if diff > 90
                && (c.track.duration_seconds > duration_sec * 2
                    || c.track.duration_seconds * 2 < duration_sec)
            {
                return None;
            }
        }

        // Check unfiltered word tokens so MATCH_NOISE_WORDS ("lyric", "lyrics", "audio")
        // are not stripped before penalty detection.
        let orig_raw_tokens = Self::raw_word_tokens(raw_track_title);
        let cand_raw_title_tokens = Self::raw_word_tokens(&c.track.title);
        let cand_raw_artist_tokens = Self::raw_word_tokens(&c.track.artist);
        let orig_lower = raw_track_title.to_ascii_lowercase();
        let title_lower = c.track.title.to_ascii_lowercase();
        let artist_lower = c.track.artist.to_ascii_lowercase();

        const HARD_SPAM_TOKENS: &[&str] = &[
            "8d",
            "16d",
            "3d",
            "slowed",
            "reverb",
            "reverbs",
            "lofi",
            "status",
            "whatsapp",
            "karaoke",
            "ringtone",
            "nightcore",
            "jukebox",
            "fanmade",
            "mashup",
            "sped",
            "instrumental",
            "bgm",
            "shorts",
            "amv",
        ];
        const HARD_SPAM_PHRASES: &[&str] = &[
            "lo-fi",
            "sped up",
            "speed up",
            "bass boosted",
            "fan made",
            "8d audio",
            "16d audio",
            "3d audio",
            "edit audio",
            "audio edit",
        ];
        const SECONDARY_NON_MV_TOKENS: &[&str] = &[
            "lyric",
            "lyrics",
            "lyrical",
            "cover",
            "unplugged",
            "remix",
            "live",
            "concert",
            "teaser",
            "trailer",
            "reaction",
            "tribute",
            "choreography",
            "dance",
            "zumba",
            "tutorial",
            "acoustic",
            "parody",
            "making",
            "bts",
            "interview",
            "dialogue",
            "promo",
        ];
        const SECONDARY_NON_MV_PHRASES: &[&str] = &[
            "full audio",
            "audio song",
            "official audio",
            "lyric video",
            "lyrics video",
            "with lyrics",
        ];

        let mut spam_hit = false;
        for tok in HARD_SPAM_TOKENS {
            if !orig_raw_tokens.contains(*tok)
                && (cand_raw_title_tokens.contains(*tok) || cand_raw_artist_tokens.contains(*tok))
            {
                spam_hit = true;
                break;
            }
        }
        if !spam_hit {
            for phrase in HARD_SPAM_PHRASES {
                if !orig_lower.contains(*phrase)
                    && (title_lower.contains(*phrase) || artist_lower.contains(*phrase))
                {
                    spam_hit = true;
                    break;
                }
            }
        }
        let mut secondary_hit = false;
        if !spam_hit {
            for tok in SECONDARY_NON_MV_TOKENS {
                if !orig_raw_tokens.contains(*tok)
                    && (cand_raw_title_tokens.contains(*tok)
                        || cand_raw_artist_tokens.contains(*tok))
                {
                    secondary_hit = true;
                    break;
                }
            }
            if !secondary_hit {
                for phrase in SECONDARY_NON_MV_PHRASES {
                    if !orig_lower.contains(*phrase) && title_lower.contains(*phrase) {
                        secondary_hit = true;
                        break;
                    }
                }
            }
            if !secondary_hit {
                for lang in MatchVocab::language_tokens() {
                    if orig_raw_tokens.contains(*lang) {
                        continue;
                    }
                    if title_lower.contains(&format!("{lang} version"))
                        || title_lower.contains(&format!("{lang} dub"))
                    {
                        secondary_hit = true;
                        break;
                    }
                }
            }
        }
        let has_audio_only =
            !orig_raw_tokens.contains("audio") && cand_raw_title_tokens.contains("audio");

        let mut score = (title_overlap as i32) * 20 - (c.rank as i32) * 5;
        if c.from_ytm && !norm_title.is_empty() && cand_norm == norm_title {
            // Canonical YouTube Music video entries use the bare track title with no reupload spam.
            score += 40;
        }
        if Self::short_title_diluted(&c.track.title, norm_title, title_tokens, artist_tokens) {
            score -= 75;
        }
        if artist_matched {
            if Self::candidate_shares_artist(&c.track, artist) || meta_shares_artist {
                score += 25;
            } else {
                score += 15;
            }
        } else {
            score -= 20;
        }
        if c.is_omv {
            score += 35;
        }
        if c.verified {
            score += 22;
        }
        if c.view_count >= 10_000_000 {
            score += 45;
        } else if c.view_count >= 1_000_000 {
            score += 30;
        } else if c.view_count >= 100_000 {
            score += 16;
        } else if c.view_count > 0 && c.view_count < 1_000 && !c.is_omv && !c.verified {
            score -= 60;
        } else if c.view_count > 0 && c.view_count < 10_000 && !c.is_omv {
            score -= 30;
        }
        if c.from_ytm && c.verified {
            score += 15;
        }

        if !spam_hit && !secondary_hit && !has_audio_only {
            if title_lower.contains("official music video")
                || title_lower.contains("official video")
                || title_lower.contains("full video song")
                || title_lower.contains("full video")
                || title_lower.contains("video song")
                || title_lower.contains("full song")
            {
                score += 40;
            } else if cand_raw_title_tokens.contains("mv") || title_lower.contains("music video") {
                score += 20;
            }
        }
        if orig_raw_tokens.contains("remix") && cand_raw_title_tokens.contains("remix") {
            score += 15;
        }

        if spam_hit {
            score -= 110;
        } else if secondary_hit {
            score -= 95;
        }
        if has_audio_only {
            score -= 40;
        }
        let _ = q_title;

        if duration_sec > 0 && c.track.duration_seconds > 0 {
            let diff = (c.track.duration_seconds - duration_sec).abs();
            if diff <= 15 {
                score += 25;
            } else if diff <= 35 {
                score += 10;
            } else if diff > 60 {
                score -= 20;
            }
        }
        Some(score)
    }

    async fn find_music_video_candidates(
        &self,
        title: &str,
        artist: &str,
        duration_sec: i64,
        exclude_video_id: &str,
    ) -> Vec<(String, bool)> {
        let q_title_owned = Self::mv_query_title(title, artist);
        let q_title = q_title_owned.as_str();
        let primary_artist = Self::primary_artist_for_match(artist);
        let q_artist = if primary_artist.is_empty() {
            artist.trim()
        } else {
            primary_artist.as_str()
        };
        let ytm_query = if q_artist.is_empty() {
            q_title.to_string()
        } else {
            format!("{q_title} {q_artist}")
        };
        let yt_query = format!("{ytm_query} official music video");

        let (ytm_res, yt_list) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(6), self.search_videos(&ytm_query, 10)),
            self.search_youtube_videos(&yt_query, 10),
        );
        let ytm_list = ytm_res.ok().and_then(Result::ok).unwrap_or_default();

        let mut merged: Vec<MusicVideoCandidate> = Vec::new();
        let mut by_id: HashMap<String, usize> = HashMap::new();
        let mut yt_ids: HashSet<String> = HashSet::new();
        for (idx, t) in ytm_list.into_iter().enumerate() {
            if t.video_id.is_empty() || t.video_id == exclude_video_id {
                continue;
            }
            if !by_id.contains_key(&t.video_id) {
                by_id.insert(t.video_id.clone(), merged.len());
                merged.push(MusicVideoCandidate {
                    track: t,
                    view_count: 0,
                    verified: false,
                    from_ytm: true,
                    rank: idx,
                    is_omv: false,
                    meta_hint: String::new(),
                });
            }
        }
        for c in yt_list {
            if c.track.video_id.is_empty() || c.track.video_id == exclude_video_id {
                continue;
            }
            yt_ids.insert(c.track.video_id.clone());
            if let Some(&pos) = by_id.get(&c.track.video_id) {
                let existing = &mut merged[pos];
                existing.rank = existing.rank.min(c.rank);
                existing.view_count = existing.view_count.max(c.view_count);
                existing.verified = existing.verified || c.verified;
                if existing.track.duration_seconds == 0 && c.track.duration_seconds > 0 {
                    existing.track.duration_seconds = c.track.duration_seconds;
                }
                if (existing.track.artist.is_empty()
                    || existing.track.artist.eq_ignore_ascii_case("Unknown artist")
                    || Self::contains_non_latin_alpha(&existing.track.artist))
                    && !c.track.artist.is_empty()
                {
                    existing.track.artist = c.track.artist;
                }
            } else {
                by_id.insert(c.track.video_id.clone(), merged.len());
                merged.push(c);
            }
        }

        let title_tokens = Self::tokens(q_title);
        let known_artist = Self::has_known_artist(artist);
        let artist_tokens: HashSet<String> = if known_artist {
            const NOISE: &[&str] = &["the", "and", "feat", "ft", "featuring", "with"];
            let full: HashSet<String> = Self::tokens(artist)
                .into_iter()
                .filter(|t| t.chars().count() >= 2 && !NOISE.contains(&t.as_str()))
                .collect();
            if full.is_empty() {
                Self::tokens(q_artist)
            } else {
                full
            }
        } else {
            HashSet::new()
        };
        let norm_title = Self::normalize(q_title);
        let query_is_ascii = !Self::contains_non_latin_alpha(q_title);

        // Fetch canonical YouTube WEB + WEB_REMIX player metadata concurrently without letting
        // YTM-first ordering starve localized or top-ranked YT MVs, while also inspecting top YTM-only hits.
        let mut meta_indices: Vec<usize> = Vec::new();
        let mut meta_seen: HashSet<usize> = HashSet::new();
        if query_is_ascii {
            for (i, c) in merged.iter().enumerate() {
                let localized = yt_ids.contains(&c.track.video_id)
                    && Self::contains_non_latin_alpha(&c.track.title)
                    && title_tokens
                        .intersection(&Self::tokens(&c.track.title))
                        .next()
                        .is_none();
                if localized && meta_seen.insert(i) {
                    meta_indices.push(i);
                    if meta_indices.len() >= 3 {
                        break;
                    }
                }
            }
        }
        let mut yt_ranked: Vec<usize> = merged
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                yt_ids.contains(&c.track.video_id) && (c.verified || c.view_count >= 100_000)
            })
            .map(|(i, _)| i)
            .collect();
        yt_ranked.sort_by(|&a, &b| {
            merged[a]
                .rank
                .cmp(&merged[b].rank)
                .then_with(|| merged[b].view_count.cmp(&merged[a].view_count))
        });
        for i in yt_ranked {
            if meta_indices.len() >= 6 {
                break;
            }
            if meta_seen.insert(i) {
                meta_indices.push(i);
            }
        }
        let mut ytm_only_count = 0usize;
        for (i, c) in merged.iter().enumerate() {
            if yt_ids.contains(&c.track.video_id) {
                continue;
            }
            if meta_indices.len() >= 8 || ytm_only_count >= 2 {
                break;
            }
            if meta_seen.insert(i) {
                meta_indices.push(i);
                ytm_only_count += 1;
            }
        }

        let mut meta_checked = vec![false; merged.len()];
        if !meta_indices.is_empty() {
            let meta_results = futures_util::future::join_all(
                meta_indices
                    .iter()
                    .map(|&idx| self.fetch_video_player_meta(&merged[idx].track.video_id)),
            )
            .await;
            for (idx, meta) in meta_indices.into_iter().zip(meta_results) {
                if let Some((canon_title, author, is_atv, is_omv, meta_views, meta_hint)) = meta {
                    meta_checked[idx] = true;
                    if is_atv {
                        merged[idx].track.video_id.clear();
                        continue;
                    }
                    if !canon_title.is_empty() {
                        merged[idx].track.title = canon_title;
                    }
                    if !author.is_empty()
                        && (merged[idx].track.artist.is_empty()
                            || merged[idx]
                                .track
                                .artist
                                .eq_ignore_ascii_case("Unknown artist")
                            || Self::contains_non_latin_alpha(&merged[idx].track.artist))
                    {
                        merged[idx].track.artist = author;
                    }
                    merged[idx].is_omv = merged[idx].is_omv || is_omv;
                    merged[idx].view_count = merged[idx].view_count.max(meta_views);
                    merged[idx].meta_hint = meta_hint;
                }
            }
        }

        const MIN_MUSIC_VIDEO_SCORE: i32 = 60;
        let mut scored: Vec<(i32, String, bool)> = merged
            .into_iter()
            .zip(meta_checked)
            .filter(|(c, _)| !c.track.video_id.is_empty())
            .filter_map(|(c, checked)| {
                let s = Self::score_music_video_candidate(
                    &c,
                    title,
                    q_title,
                    artist,
                    &title_tokens,
                    &artist_tokens,
                    &norm_title,
                    known_artist,
                    duration_sec,
                )?;
                if s < MIN_MUSIC_VIDEO_SCORE {
                    return None;
                }
                Some((s, c.track.video_id, checked))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored
            .into_iter()
            .map(|(_, id, checked)| (id, checked))
            .collect()
    }

    async fn music_video_options(
        &self,
        video_id: &str,
        client: &PlayerClient,
        script: Option<&PlayerScript>,
        gvs_po_token: Option<&str>,
    ) -> Result<(Vec<MusicVideoStream>, bool), InnerTubeError> {
        let visitor = self.current_web_config().2;
        let api_base = if client.name == "WEB_REMIX" {
            MUSIC_API
        } else {
            YOUTUBE_API
        };
        let url = format!("{api_base}/player?key={}&prettyPrint=false", client.api_key);
        let mut body = json!({
            "context": self.build_context(
                client.name,
                client.version,
                visitor.as_deref(),
                client.os_name,
                client.os_version,
                client.device_make,
                client.device_model,
                client.android_sdk_version,
                None,
            ),
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        if let Some(sts) = script.and_then(|s| s.sts) {
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "playbackContext".to_string(),
                    json!({ "contentPlaybackContext": { "signatureTimestamp": sts } }),
                );
            }
        }

        let origin = client.origin();
        let referer = client.referer();
        let root = self
            .post_json(
                &url,
                &body,
                client.name,
                client.version,
                client.user_agent,
                client.name == "WEB_REMIX" && self.connection().connected,
                Some(origin),
                Some(&referer),
                visitor.as_deref(),
                MAX_PLAYER_REQUEST_ATTEMPTS,
                None,
                None,
            )
            .await?;

        if root
            .get("playabilityStatus")
            .and_then(|s| s.get("status"))
            .and_then(Value::as_str)
            != Some("OK")
        {
            return Ok((Vec::new(), false));
        }

        if root
            .pointer("/videoDetails/musicVideoType")
            .and_then(Value::as_str)
            == Some("MUSIC_VIDEO_TYPE_ATV")
        {
            return Ok((Vec::new(), true));
        }

        let mut headers = client.stream_request_headers();
        if let Some(v) = visitor.as_deref().filter(|s| !s.is_empty()) {
            headers.insert("X-Goog-Visitor-Id".to_string(), v.to_string());
        }

        let streaming = root.get("streamingData");
        let mut formats = Vec::new();
        for key in ["formats", "adaptiveFormats"] {
            if let Some(arr) = streaming.and_then(|s| s.get(key)).and_then(Value::as_array) {
                for f in arr {
                    if let Some(obj) = f.as_object() {
                        formats.push(obj);
                    }
                }
            }
        }

        let mut by_height: BTreeMap<i32, (i32, MusicVideoStream)> = BTreeMap::new();
        for format in formats {
            let mime = val_str(format.get("mimeType"));
            let clean_mime = mime.split(';').next().unwrap_or("").trim().to_lowercase();
            if !clean_mime.starts_with("video/") {
                continue;
            }
            let lower_mime = mime.to_ascii_lowercase();
            if is_hdr_video_mime(&lower_mime) {
                continue;
            }
            let codec_rank = video_codec_rank(&lower_mime);
            let raw_url = format
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    let cipher = format
                        .get("signatureCipher")
                        .or_else(|| format.get("cipher"))
                        .and_then(Value::as_str)?;
                    self.decipher.decipher_url(cipher, script)
                });
            let Some(mut stream_url) = raw_url.filter(|u| !u.is_empty()) else {
                continue;
            };
            stream_url = Self::append_pot(&stream_url, gvs_po_token);
            let height = format.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
            if height < 144 {
                continue;
            }
            let bitrate = format.get("bitrate").and_then(Value::as_i64).unwrap_or(0) as i32;
            let label_raw = val_str(format.get("qualityLabel"));
            let label = if label_raw.is_empty() {
                format!("{height}p")
            } else {
                label_raw
            };
            let next = MusicVideoStream {
                label,
                height,
                bitrate,
                url: stream_url,
                mime_type: clean_mime,
                request_headers: headers.clone(),
            };
            let replace = match by_height.get(&height) {
                None => true,
                Some((prev_rank, prev)) => {
                    codec_rank > *prev_rank
                        || (codec_rank == *prev_rank && prefer_video(&next, prev))
                }
            };
            if replace {
                by_height.insert(height, (codec_rank, next));
            }
        }

        Ok((
            by_height.into_values().rev().map(|(_, s)| s).collect(),
            false,
        ))
    }

    fn ordered_fast_clients(&self, video_id: &str) -> Vec<&'static PlayerClient> {
        let mut order: Vec<&'static PlayerClient> = Vec::new();
        let mut add = |name: &str| {
            for c in PLAYER_CLIENTS {
                let ckey = c.key();
                if c.name == name
                    && !self.is_cooling(video_id, &ckey)
                    && !order.iter().any(|e| e.key() == ckey)
                {
                    order.push(c);
                    break;
                }
            }
        };

        add(FAST_PREFERRED_CLIENT);
        if let Ok(g) = self.last_successful_client_name.read() {
            if let Some(last) = g.as_deref() {
                if last != FAST_PREFERRED_CLIENT {
                    add(last);
                }
            }
        }
        for c in PLAYER_CLIENTS {
            let ckey = c.key();
            if !self.is_cooling(video_id, &ckey) && !order.iter().any(|e| e.key() == ckey) {
                order.push(c);
            }
        }
        // A failed prefetch cools every client for 60s, which made the real play fail
        // instantly; cooldown only reorders, it must never leave nothing to try.
        if order.is_empty() {
            order.extend(PLAYER_CLIENTS.iter());
        }
        order
    }

    async fn mint_po_token(&self, video_id: &str, force_refresh: bool) -> Option<PoTokenResult> {
        let engine = self.po_tokens.as_ref()?;
        if !self.po_token_enabled() || !engine.is_enabled() {
            return None;
        }
        if !force_refresh {
            let current = self.auth_store.current();
            if !current.is_po_token_stale() && !current.po_token.is_empty() {
                return Some(PoTokenResult {
                    player_token: current.po_token.clone(),
                    session_token: current.po_token,
                });
            }
        }
        tokio::time::timeout(
            Duration::from_secs(15),
            engine.mint_token(video_id, "lastwave_session", force_refresh),
        )
        .await
        .ok()
        .flatten()
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_direct_client_stream(
        &self,
        video_id: &str,
        client: &PlayerClient,
        visitor_data: Option<&str>,
        signature_timestamp: Option<i64>,
        script: Option<&PlayerScript>,
        player_po_token: Option<&str>,
        gvs_po_token: Option<&str>,
        auth_scope: &str,
        prefer_smallest: bool,
    ) -> Result<StreamCandidate, InnerTubeError> {
        let client_needs_cipher = client.requires_cipher();
        let mut body = json!({
            "context": self.build_context(
                client.name,
                client.version,
                visitor_data,
                client.os_name,
                client.os_version,
                client.device_make,
                client.device_model,
                client.android_sdk_version,
                player_po_token,
            ),
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        if client_needs_cipher {
            if let Some(sts) = signature_timestamp {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert(
                        "playbackContext".to_string(),
                        json!({ "contentPlaybackContext": { "signatureTimestamp": sts } }),
                    );
                }
            }
        }

        let player_api = if client.name == "WEB_REMIX" {
            MUSIC_API
        } else {
            YOUTUBE_API
        };
        let url = format!(
            "{player_api}/player?key={}&prettyPrint=false",
            client.api_key
        );
        let origin = client.origin();
        let referer = client.referer();
        let use_auth =
            self.connection().connected && matches!(client.name, "WEB_REMIX" | "TVHTML5" | "MWEB");
        let root = self
            .post_json(
                &url,
                &body,
                client.name,
                client.version,
                client.user_agent,
                use_auth,
                Some(origin),
                Some(&referer),
                visitor_data,
                MAX_PLAYER_REQUEST_ATTEMPTS,
                None,
                None,
            )
            .await?;

        let status = root.get("playabilityStatus");
        let state = status
            .and_then(|s| s.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("missing");
        if state != "OK" {
            let reason = status
                .and_then(|s| s.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if state == "UNPLAYABLE" && is_confirmed_unavailable(reason) {
                return Err(InnerTubeError::ConfirmedUnplayable(if reason.is_empty() {
                    state.to_string()
                } else {
                    reason.to_string()
                }));
            }
            return Err(InnerTubeError::InvalidState(if reason.is_empty() {
                format!("Player status {state}")
            } else {
                reason.to_string()
            }));
        }

        let mut headers = client.stream_request_headers();
        if let Some(v) = visitor_data.filter(|s| !s.is_empty()) {
            headers.insert("X-Goog-Visitor-Id".to_string(), v.to_string());
        }
        if use_auth {
            if let Some(cookies) = self.cookie_header_value() {
                headers.insert("Cookie".to_string(), cookies);
            }
            if let Some(auth) = self.authorization_header_value(Some(origin)) {
                headers.insert("Authorization".to_string(), auth);
            }
        }

        let streaming = root.get("streamingData");
        let now_ms = now_unix_ms();
        let response_expiry = streaming
            .and_then(|s| s.get("expiresInSeconds"))
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .map(|secs| now_ms + secs.max(1) * 1000);

        let mut formats = Vec::new();
        if let Some(arr) = streaming
            .and_then(|s| s.get("formats"))
            .and_then(Value::as_array)
        {
            for f in arr {
                if let Some(obj) = f.as_object() {
                    formats.push((obj, false));
                }
            }
        }
        if let Some(arr) = streaming
            .and_then(|s| s.get("adaptiveFormats"))
            .and_then(Value::as_array)
        {
            for f in arr {
                if let Some(obj) = f.as_object() {
                    formats.push((obj, true));
                }
            }
        }

        let client_key = client.key();
        let mut candidates = Vec::new();
        let mut sabr_count = 0usize;
        let mut decipher_fail_count = 0usize;

        for (format, adaptive) in formats {
            let raw_url = format
                .get("url")
                .and_then(Value::as_str)
                .map(|u| {
                    if client_needs_cipher {
                        self.decipher.decipher_direct_url(u, script)
                    } else {
                        u.to_string()
                    }
                })
                .or_else(|| {
                    let cipher = format
                        .get("signatureCipher")
                        .or_else(|| format.get("cipher"))
                        .and_then(Value::as_str)?;
                    let res = self.decipher.decipher_url(cipher, script);
                    if res.is_none() {
                        decipher_fail_count += 1;
                    }
                    res
                });
            let Some(mut stream_url) = raw_url.filter(|u| !u.is_empty()) else {
                continue;
            };
            if stream_url.starts_with("sabr:") {
                sabr_count += 1;
                continue;
            }
            stream_url = Self::append_pot(&stream_url, gvs_po_token);
            let mime = val_str(format.get("mimeType"));
            let codec = Self::extract_codec(&mime);
            let is_audio_only = Self::is_compatible_audio(&mime, codec.as_deref());
            let is_muxed =
                !is_audio_only && Self::is_compatible_muxed_audio(&mime, codec.as_deref());
            if !is_audio_only && !is_muxed {
                continue;
            }
            let bitrate = format.get("bitrate").and_then(Value::as_i64).unwrap_or(0);
            let url_expiry = Self::url_expiry_ms(&stream_url);
            let exp_ms = match (url_expiry, response_expiry) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
            .unwrap_or(now_ms + UNKNOWN_EXPIRY_TTL_MS);
            let expires_at = DateTime::from_timestamp_millis(exp_ms);

            let codec_label = match codec.as_deref().filter(|c| !c.is_empty()) {
                Some(c) => {
                    let lc = c.to_lowercase();
                    if lc.contains("opus") {
                        "OPUS".to_string()
                    } else if lc.contains("mp4a") || lc.contains("aac") {
                        "AAC".to_string()
                    } else {
                        c.to_uppercase()
                    }
                }
                None => {
                    let lm = mime.to_lowercase();
                    if lm.contains("opus") {
                        "OPUS".to_string()
                    } else if lm.contains("mp4") {
                        "AAC".to_string()
                    } else {
                        "AUDIO".to_string()
                    }
                }
            };
            let itag = format.get("itag").and_then(Value::as_i64).unwrap_or(-1);
            let clean_mime = mime.split(';').next().unwrap_or("").trim().to_string();

            candidates.push(StreamCandidate {
                stream: ResolvedStream {
                    url: stream_url,
                    mime_type: clean_mime,
                    // A muxed file's bitrate counts the picture too, so the badge would claim
                    // ~370 kbps for ~96 kbps AAC; 0 hides it.
                    bitrate_kbps: if is_audio_only {
                        ((bitrate as f64) / 1000.0).round() as i32
                    } else {
                        0
                    },
                    audio_codec: codec_label,
                    cache_key: format!(
                        "youtube:{video_id}:{client_key}:{itag}:{auth_scope}:{exp_ms}"
                    ),
                    request_headers: headers.clone(),
                    expires_at,
                    ..Default::default()
                },
                adaptive,
                bitrate,
                itag,
                is_audio_only,
            });
        }

        let hls_url = streaming
            .and_then(|s| s.get("hlsUrl").or_else(|| s.get("hlsManifestUrl")))
            .and_then(Value::as_str);
        if let Some(hls) = hls_url.filter(|u| !u.is_empty() && !u.starts_with("sabr:")) {
            let url_expiry = Self::url_expiry_ms(hls);
            let exp_ms = match (url_expiry, response_expiry) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
            .unwrap_or(now_ms + UNKNOWN_EXPIRY_TTL_MS);
            let expires_at = DateTime::from_timestamp_millis(exp_ms);
            candidates.push(StreamCandidate {
                stream: ResolvedStream {
                    url: hls.to_string(),
                    mime_type: "application/vnd.apple.mpegurl".to_string(),
                    bitrate_kbps: 128,
                    audio_codec: "AAC".to_string(),
                    cache_key: format!("youtube:{video_id}:{client_key}:hls:{auth_scope}:{exp_ms}"),
                    request_headers: headers,
                    expires_at,
                    ..Default::default()
                },
                adaptive: false,
                bitrate: 128_000,
                itag: -1,
                is_audio_only: false,
            });
        }

        Self::sort_stream_candidates(&mut candidates, prefer_smallest);
        if candidates.is_empty() {
            let total_fmt = streaming
                .and_then(|s| s.get("formats"))
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
                + streaming
                    .and_then(|s| s.get("adaptiveFormats"))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
            let has_hls = hls_url.is_some();
            DiagnosticsLog::info(&format!(
                "stream_empty client={client_key} video_id={video_id} raw_formats={total_fmt} sabr={sabr_count} decipher_fail={decipher_fail_count} has_hls={has_hls} has_script={} qjs_active={}",
                script.is_some(),
                self.decipher.quick_js.active_player().is_some()
            ));
        }
        candidates.into_iter().next().ok_or_else(|| {
            InnerTubeError::InvalidState(format!("{client_key} returned no usable audio URL"))
        })
    }

    fn sort_stream_candidates(candidates: &mut [StreamCandidate], prefer_smallest: bool) {
        candidates.sort_by(|a, b| {
            if a.is_audio_only != b.is_audio_only {
                return if a.is_audio_only {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            let a_hls = a.stream.mime_type.contains("mpegurl");
            let b_hls = b.stream.mime_type.contains("mpegurl");
            if a_hls != b_hls {
                return if a_hls {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Less
                };
            }
            let ad = (b.adaptive as i32).cmp(&(a.adaptive as i32));
            if ad != std::cmp::Ordering::Equal {
                return ad;
            }
            if prefer_smallest {
                let ab = if a.bitrate <= 0 { i64::MAX } else { a.bitrate };
                let bb = if b.bitrate <= 0 { i64::MAX } else { b.bitrate };
                ab.cmp(&bb)
            } else {
                b.bitrate.cmp(&a.bitrate)
            }
        });
    }

    pub async fn resolve_download_stream(&self, video_id: &str) -> Option<ResolvedStream> {
        self.resolve_download_stream_kind(video_id, false).await
    }

    pub async fn resolve_opus_download_stream(&self, video_id: &str) -> Option<ResolvedStream> {
        self.resolve_download_stream_kind(video_id, true).await
    }

    async fn resolve_download_stream_kind(
        &self,
        video_id: &str,
        prefer_opus: bool,
    ) -> Option<ResolvedStream> {
        if video_id.is_empty() {
            return None;
        }
        let script =
            tokio::time::timeout(Duration::from_secs(30), self.decipher.script_for(video_id))
                .await
                .ok()
                .flatten();
        let sts = script.as_ref().and_then(|s| s.sts);
        self.ensure_config().await;
        let visitor = self.current_web_config().2;

        let mut collected = Vec::new();
        for client in PLAYER_CLIENTS {
            let api = if client.name == "WEB_REMIX" {
                MUSIC_API
            } else {
                YOUTUBE_API
            };
            let url = format!("{api}/player?key={}&prettyPrint=false", client.api_key);
            let mut body = json!({
                "context": self.build_context(
                    client.name,
                    client.version,
                    visitor.as_deref(),
                    client.os_name,
                    client.os_version,
                    client.device_make,
                    client.device_model,
                    client.android_sdk_version,
                    None,
                ),
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true,
            });
            if client.requires_cipher() {
                if let Some(s) = sts {
                    if let Some(obj) = body.as_object_mut() {
                        obj.insert(
                            "playbackContext".to_string(),
                            json!({ "contentPlaybackContext": { "signatureTimestamp": s } }),
                        );
                    }
                }
            }
            let Ok(root) = self
                .post_json(
                    &url,
                    &body,
                    client.name,
                    client.version,
                    client.user_agent,
                    false,
                    Some(client.origin()),
                    Some(&client.referer()),
                    visitor.as_deref(),
                    1,
                    None,
                    None,
                )
                .await
            else {
                continue;
            };
            if root
                .get("playabilityStatus")
                .and_then(|s| s.get("status"))
                .and_then(Value::as_str)
                != Some("OK")
            {
                continue;
            }
            let streaming = root.get("streamingData");
            for key in ["formats", "adaptiveFormats"] {
                let Some(arr) = streaming.and_then(|s| s.get(key)).and_then(Value::as_array) else {
                    continue;
                };
                for f in arr.iter().filter_map(Value::as_object) {
                    let raw_url = f
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            let cipher = f
                                .get("signatureCipher")
                                .or_else(|| f.get("cipher"))
                                .and_then(Value::as_str)?;
                            self.decipher.decipher_url(cipher, script.as_ref())
                        });
                    let Some(stream_url) = raw_url.filter(|u| !u.starts_with("sabr:")) else {
                        continue;
                    };
                    let mime = val_str(f.get("mimeType"));
                    let codec = Self::extract_codec(&mime);
                    if prefer_opus {
                        if !mime.to_lowercase().starts_with("audio/") {
                            continue;
                        }
                    } else {
                        let audio_only = Self::is_compatible_audio(&mime, codec.as_deref());
                        let muxed =
                            !audio_only && Self::is_compatible_muxed_audio(&mime, codec.as_deref());
                        if !audio_only && !muxed {
                            continue;
                        }
                    }
                    let is_audio_only = Self::is_compatible_audio(&mime, codec.as_deref());
                    let bitrate = f.get("bitrate").and_then(Value::as_i64).unwrap_or(0);
                    let itag = f.get("itag").and_then(Value::as_i64).unwrap_or(-1);
                    let clean_mime = mime.split(';').next().unwrap_or("").trim().to_string();
                    let audio_codec = if prefer_opus {
                        codec
                            .as_deref()
                            .filter(|c| !c.is_empty())
                            .map(str::to_uppercase)
                            .unwrap_or_else(|| "AUDIO".to_string())
                    } else {
                        "AUDIO".to_string()
                    };
                    let exp = Self::url_expiry_ms(&stream_url)
                        .and_then(DateTime::from_timestamp_millis)
                        .or_else(|| {
                            DateTime::from_timestamp_millis(now_unix_ms() + UNKNOWN_EXPIRY_TTL_MS)
                        });
                    let cache_prefix = if prefer_opus { "yt-opus-dl" } else { "yt-dl" };
                    collected.push(StreamCandidate {
                        stream: ResolvedStream {
                            url: stream_url,
                            mime_type: clean_mime,
                            bitrate_kbps: ((bitrate as f64) / 1000.0).round() as i32,
                            audio_codec,
                            cache_key: format!("{cache_prefix}:{video_id}:{itag}"),
                            request_headers: client.stream_request_headers(),
                            expires_at: exp,
                            ..Default::default()
                        },
                        adaptive: true,
                        bitrate,
                        itag,
                        is_audio_only,
                    });
                }
            }
            if collected.len() >= 12 {
                break;
            }
        }

        let best = if prefer_opus {
            collected
                .iter()
                .filter(|c| {
                    c.stream.audio_codec.to_uppercase().contains("OPUS")
                        || c.stream.mime_type.to_lowercase().contains("opus")
                })
                .max_by_key(|c| c.bitrate)
                .or_else(|| {
                    collected
                        .iter()
                        .filter(|c| c.stream.mime_type.to_lowercase().contains("webm"))
                        .max_by_key(|c| c.bitrate)
                })
                .or_else(|| collected.iter().max_by_key(|c| c.bitrate))
                .cloned()
        } else {
            let audio_only: Vec<&StreamCandidate> =
                collected.iter().filter(|c| c.is_audio_only).collect();
            let pool: Vec<&StreamCandidate> = if audio_only.is_empty() {
                collected.iter().collect()
            } else {
                audio_only
            };
            pool.iter()
                .filter(|c| {
                    let m = c.stream.mime_type.to_lowercase();
                    m.contains("mp4") || m.contains("m4a")
                })
                .max_by_key(|c| c.bitrate)
                .copied()
                .or_else(|| pool.into_iter().max_by_key(|c| c.bitrate))
                .cloned()
        };

        let Some(candidate) = best else {
            return self.resolve_audio_stream(video_id, false, false).await;
        };
        let stage = if prefer_opus {
            "opus-download-probe"
        } else {
            "download-probe"
        };
        if self.probe_stream(&candidate.stream, stage, true).await {
            Some(candidate.stream)
        } else {
            self.resolve_audio_stream(video_id, false, false).await
        }
    }

    fn is_cooling(&self, video_id: &str, client_key: &str) -> bool {
        let prefix = format!("{video_id}|{client_key}|");
        let now_ms = now_unix_ms();
        let mut cooling = false;
        let mut has_expired = false;
        if let Ok(g) = self.failed_clients_until.read() {
            for (key, until_ms) in &g.map {
                if !key.starts_with(&prefix) {
                    continue;
                }
                if now_ms < *until_ms {
                    cooling = true;
                } else {
                    has_expired = true;
                }
            }
        }
        if has_expired {
            if let Ok(mut g) = self.failed_clients_until.write() {
                g.retain(|k, v| !(k.starts_with(&prefix) && now_ms >= *v));
            }
        }
        cooling
    }

    fn cool_client(&self, video_id: &str, client_key: &str, auth_scope: Option<&str>) {
        let scope = auth_scope
            .map(str::to_string)
            .unwrap_or_else(|| self.playback_auth_scope());
        let key = format!("{video_id}|{client_key}|{scope}");
        let until_ms = now_unix_ms() + CLIENT_COOLDOWN_MS;
        if let Ok(mut g) = self.failed_clients_until.write() {
            g.insert_lru(key, until_ms, 128);
        }
    }

    pub fn report_playback_failure(&self, video_id: &str) {
        let prefix = format!("{video_id}|");
        if let Ok(mut g) = self.stream_cache.write() {
            g.retain(|k, _| !k.starts_with(&prefix));
        }
        if let Some(disk) = self.current_disk() {
            disk.delete_stream_entries(video_id);
        }
        let prev_ref = self
            .last_resolved
            .write()
            .ok()
            .and_then(|mut g| g.remove(video_id));
        if let Some(r) = prev_ref {
            self.cool_client(video_id, &r.client_profile, Some(&r.auth_scope));
            log_stream(
                "report-failure",
                video_id,
                &r.client_profile,
                -1,
                "",
                "unknown",
                0,
                0,
                "",
            );
        } else {
            for c in PLAYER_CLIENTS.iter().take(MAX_STREAM_CLIENTS) {
                self.cool_client(video_id, &c.key(), None);
            }
            log_stream("report-failure", video_id, "", -1, "", "unknown", 0, 0, "");
        }
    }

    fn cache_resolved_stream(
        &self,
        video_id: &str,
        candidate: &StreamCandidate,
        client_profile: &str,
        auth_scope: &str,
        now_ms: i64,
        prefer_smallest: bool,
    ) {
        let stored = if prefer_smallest {
            mark_smallest_stream(&candidate.stream)
        } else {
            candidate.stream.clone()
        };
        let tier = if prefer_smallest { "min" } else { "max" };
        let exp_ms = stored.expires_at.map(|e| e.timestamp_millis()).unwrap_or(0);
        let key = format!(
            "{video_id}|{client_profile}|{}|{auth_scope}|{exp_ms}|{tier}",
            candidate.itag
        );

        if let Ok(mut cache) = self.stream_cache.write() {
            cache.insert(
                key,
                CachedStream {
                    stream: stored,
                    client_profile: client_profile.to_string(),
                    itag: candidate.itag,
                    adaptive: candidate.adaptive,
                    auth_scope: auth_scope.to_string(),
                    cached_at_ms: now_ms,
                },
            );
            if cache.len() > MAX_STREAM_CACHE_ENTRIES {
                let overflow = cache.len() - MAX_STREAM_CACHE_ENTRIES;
                let mut sorted: Vec<(String, i64)> = cache
                    .iter()
                    .map(|(k, v)| (k.clone(), v.cached_at_ms))
                    .collect();
                sorted.sort_by_key(|(_, ts)| *ts);
                for (doomed, _) in sorted.into_iter().take(overflow) {
                    cache.remove(&doomed);
                }
            }
        }

        if prefer_smallest {
            return;
        }
        if let Some(disk) = self.current_disk() {
            let headers_json = serde_json::to_string(&candidate.stream.request_headers)
                .unwrap_or_else(|_| "{}".to_string());
            disk.save_stream_entry(
                video_id,
                client_profile,
                candidate.itag,
                &candidate.stream.url,
                &headers_json,
                &candidate.stream.mime_type,
                i64::from(candidate.stream.bitrate_kbps),
                &candidate.stream.audio_codec,
                exp_ms,
                now_ms,
                auth_scope,
                &candidate.stream.watchtime_url,
            );
        }
    }

    fn is_fresh(c: &CachedStream, now_ms: i64) -> bool {
        if now_ms.saturating_sub(c.cached_at_ms) >= STREAM_TTL_MS {
            return false;
        }
        match c.stream.expires_at {
            None => true,
            Some(exp) => exp.timestamp_millis() - now_ms > URL_EXPIRY_MARGIN_MS,
        }
    }

    fn expiry_state(exp: Option<DateTime<Utc>>) -> &'static str {
        match exp {
            None => "unknown",
            Some(e) if e < Utc::now() => "expired",
            Some(_) => "fresh",
        }
    }

    /// Native's playback probe: read 16 KiB just past the 1 MiB mark (when `clen` reaches it).
    /// URLs that serve only the first MiB used to pass a 2-byte probe, then stall about a
    /// minute in; reading where that cut-off bites rejects them before mpv gets them.
    async fn probe_playback_url(&self, stream: &ResolvedStream) -> bool {
        const BOUNDARY: u64 = 1024 * 1024;
        const READ: u64 = 16 * 1024;
        let clen = Url::parse(&stream.url).ok().and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "clen")
                .and_then(|(_, v)| v.parse::<u64>().ok())
        });
        let start = match clen {
            Some(len) if len > BOUNDARY + READ => BOUNDARY,
            _ => 0,
        };
        let end = match clen {
            Some(len) if len > 0 => (start + READ - 1).min(len - 1),
            _ => start + READ - 1,
        };
        let mut req = self
            .client
            .get(&stream.url)
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes={start}-{end}"));
        for (k, v) in &stream.request_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let ok = tokio::time::timeout(Duration::from_secs(6), async {
            let res = req.send().await.ok()?;
            let status = res.status().as_u16();
            let ct = res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_lowercase();
            if !(status == 200 || status == 206)
                || ct.contains("text/html")
                || ct.contains("application/json")
                || ct.contains("text/plain")
            {
                return Some(false);
            }
            // A 200 (range ignored) would download the whole file: one chunk proves the body flows.
            let mut res = res;
            Some(res.chunk().await.ok().flatten().is_some_and(|b| !b.is_empty()))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(false);
        log_stream(
            "playback-probe",
            "",
            "",
            -1,
            &stream.mime_type,
            Self::expiry_state(stream.expires_at),
            0,
            0,
            &format!("valid={ok} range={start}-{end}"),
        );
        ok
    }

    async fn probe_stream(&self, stream: &ResolvedStream, stage: &str, adaptive: bool) -> bool {
        let now_ms = now_unix_ms();
        if let Some(exp) = stream.expires_at {
            if exp.timestamp_millis() - now_ms <= URL_EXPIRY_MARGIN_MS {
                log_stream(
                    stage,
                    "",
                    "",
                    -1,
                    &stream.mime_type,
                    "expired",
                    0,
                    0,
                    "expired=true",
                );
                return false;
            }
        }
        let mut req = self
            .client
            .get(&stream.url)
            .header("Accept-Encoding", "identity");
        if !adaptive {
            req = req.header("Range", "bytes=0-1");
        }
        for (k, v) in &stream.request_headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let res = match tokio::time::timeout(Duration::from_secs(10), req.send()).await {
            Ok(Ok(r)) => r,
            _ => {
                log_stream(
                    stage,
                    "",
                    "",
                    -1,
                    &stream.mime_type,
                    Self::expiry_state(stream.expires_at),
                    0,
                    0,
                    "error=timeout_or_net",
                );
                return false;
            }
        };

        let status = res.status().as_u16();
        let content_type = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        let valid_type = !content_type.contains("text/html")
            && !content_type.contains("application/json")
            && !content_type.contains("text/plain");
        let got_byte = tokio::time::timeout(Duration::from_secs(10), res.bytes())
            .await
            .ok()
            .and_then(Result::ok)
            .is_some_and(|b| !b.is_empty());

        let valid = (status == 200 || status == 206) && valid_type && got_byte;
        let short_ct: String = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .chars()
            .take(40)
            .collect();
        log_stream(
            stage,
            "",
            "",
            -1,
            &stream.mime_type,
            Self::expiry_state(stream.expires_at),
            0,
            status,
            &format!("valid={valid} type={short_ct}"),
        );
        valid
    }

    // Stream Format & URL Helpers

    pub fn has_video_codec(mime: &str) -> bool {
        let lower = mime.to_lowercase();
        [
            "avc1", "avc3", "hvc1", "hev1", "vp8", "vp9", "vp09", "av01", "mp4v", "theora",
        ]
        .iter()
        .any(|k| lower.contains(k))
    }

    pub fn is_compatible_audio(mime: &str, codec: Option<&str>) -> bool {
        let m = mime.to_lowercase();
        let c = codec.unwrap_or("").to_lowercase();
        if Self::has_video_codec(&m) || Self::has_video_codec(&c) {
            return false;
        }
        if m.starts_with("video/") {
            return false;
        }
        let base = m.split(';').next().unwrap_or("").trim();
        match base {
            "audio/webm" | "audio/ogg" => {
                c.is_empty() || c.contains("opus") || c.contains("vorbis")
            }
            "audio/mp4" | "audio/m4a" => c.is_empty() || c.contains("mp4a") || c.contains("aac"),
            "audio/mpeg" => true,
            _ => false,
        }
    }

    pub fn is_compatible_muxed_audio(mime: &str, codec: Option<&str>) -> bool {
        let m = mime.to_lowercase();
        let c = codec.unwrap_or("").to_lowercase();
        let has_audio =
            c.contains("mp4a") || c.contains("aac") || c.contains("opus") || c.contains("vorbis");
        if !has_audio {
            return false;
        }
        let base = m.split(';').next().unwrap_or("").trim();
        base == "video/mp4" || base == "video/webm"
    }

    pub fn extract_codec(mime: &str) -> Option<String> {
        static RE_CODEC: OnceLock<Regex> = OnceLock::new();
        let re = RE_CODEC.get_or_init(|| Regex::new(r#"(?i)codecs?=["']([^"']+)["']"#).unwrap());
        let cap = re.captures(mime)?.get(1)?.as_str();
        let parts: Vec<&str> = cap
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        for p in &parts {
            let lp = p.to_lowercase();
            if lp.contains("mp4a")
                || lp.contains("aac")
                || lp.contains("opus")
                || lp.contains("vorbis")
            {
                return Some((*p).to_string());
            }
        }
        parts.first().map(|s| (*s).to_string())
    }

    pub fn url_expiry_ms(url: &str) -> Option<i64> {
        let parsed = Url::parse(url).ok()?;
        let exp = parsed
            .query_pairs()
            .find(|(k, _)| k == "expire")
            .map(|(_, v)| v.into_owned())?;
        let secs = exp.parse::<i64>().ok()?;
        Some(secs * 1000)
    }

    pub fn append_pot(url: &str, token: Option<&str>) -> String {
        let Some(tok) = token.filter(|t| !t.is_empty()) else {
            return url.to_string();
        };
        let Ok(parsed) = Url::parse(url) else {
            return url.to_string();
        };
        if parsed.query_pairs().any(|(k, _)| k == "pot") {
            return url.to_string();
        }
        let (base, fragment) = match url.find('#') {
            Some(idx) => (&url[..idx], &url[idx..]),
            None => (url, ""),
        };
        let sep = if base.ends_with('?') || base.ends_with('&') {
            ""
        } else if base.contains('?') {
            "&"
        } else {
            "?"
        };
        let encoded_tok: String = url::form_urlencoded::byte_serialize(tok.as_bytes()).collect();
        format!("{base}{sep}pot={encoded_tok}{fragment}")
    }

    pub fn high_resolution_artwork(url: &str) -> String {
        static RE_GUSER_WH: OnceLock<Regex> = OnceLock::new();
        let mut u = if url.starts_with("//") {
            format!("https:{url}")
        } else {
            url.to_string()
        };
        if u.contains("googleusercontent.com") || u.contains("ggpht.com") {
            // Split off any ?query or #fragment so we never truncate signed params.
            let suffix_idx = u.find(['?', '#']).unwrap_or(u.len());
            let (path_part, tail) = u.split_at(suffix_idx);
            if let Some(eq_idx) = path_part.rfind('=') {
                let (base, params) = path_part.split_at(eq_idx);
                let wh_re = RE_GUSER_WH
                    .get_or_init(|| Regex::new(r"^=w\d+-h\d+(?:-l\d+)?(?:-rj)?$").unwrap());
                if wh_re.is_match(params) {
                    u = format!("{base}=w512-h512-l90-rj{tail}");
                }
            }
        }
        u
    }

    pub fn parse_duration(value: &str) -> Option<i64> {
        static RE_BIDI: OnceLock<Regex> = OnceLock::new();
        static RE_TIME: OnceLock<Regex> = OnceLock::new();
        let cleaned = RE_BIDI
            .get_or_init(|| Regex::new(r"[\u200e\u200f\u202a-\u202e\u2066-\u2069]").unwrap())
            .replace_all(value.trim(), "")
            .replace('：', ":");
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            return None;
        }
        let token = RE_TIME
            .get_or_init(|| Regex::new(r"(\d{1,2}:)+\d{2}").unwrap())
            .find(cleaned)
            .map(|m| m.as_str())
            .unwrap_or(cleaned);
        let nums: Option<Vec<i64>> = token.split(':').map(|p| p.parse::<i64>().ok()).collect();
        let nums = nums?;
        if nums.len() < 2 || nums.len() > 3 {
            return None;
        }
        let mut total = 0i64;
        for n in nums {
            total = total * 60 + n;
        }
        if total <= 0 || total > 24 * 3600 {
            None
        } else {
            Some(total)
        }
    }

    // JSON Renderer Parsers

    fn parse_two_row_song(&self, r: &Map<String, Value>) -> Option<YouTubeMusicTrack> {
        let video_id = r
            .get("navigationEndpoint")
            .and_then(|n| n.get("watchEndpoint"))
            .and_then(|w| w.get("videoId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if video_id.is_empty() {
            return None;
        }
        let title_obj = r.get("title")?;
        let title = title_obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| title_obj.get("runs").and_then(runs_text))
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            return None;
        }
        let mut artist = String::new();
        if let Some(sub) = r.get("subtitle") {
            let text = sub
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| sub.get("runs").and_then(runs_text))
                .unwrap_or_default();
            let parts: Vec<&str> = text.split('•').map(str::trim).collect();
            if !parts.is_empty() {
                if parts.len() > 1 && !is_likely_artist_detail(parts[0]) {
                    artist = parts[1].to_string();
                } else {
                    artist = parts[0].to_string();
                }
            }
        }
        if artist.is_empty() {
            artist = "Unknown artist".to_string();
        }
        Some(YouTubeMusicTrack {
            video_id: video_id.to_string(),
            title,
            artist,
            artwork_url: video_frame_artwork(
                r,
                video_id,
                extract_thumbnails_url(&Value::Object(r.clone())).unwrap_or_default(),
            ),
            is_explicit: is_explicit_renderer(r),
            ..Default::default()
        })
    }

    fn parse_two_row_entity(
        &self,
        r: &Map<String, Value>,
        kind: YouTubeEntityKind,
    ) -> Option<YouTubeMusicEntity> {
        let title_obj = r.get("title")?;
        let name = title_obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| title_obj.get("runs").and_then(runs_text))
            .unwrap_or_default();
        let subtitle = r
            .get("subtitle")
            .and_then(|s| {
                s.get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| s.get("runs").and_then(runs_text))
            })
            .unwrap_or_default();

        let nav = r.get("navigationEndpoint");
        let browse_id = nav
            .and_then(|n| n.get("browseEndpoint"))
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let playlist_id = nav
            .and_then(|n| n.get("watchEndpoint"))
            .and_then(|w| w.get("playlistId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if name.is_empty() || (browse_id.is_empty() && playlist_id.is_empty()) {
            return None;
        }
        Some(YouTubeMusicEntity {
            kind,
            name,
            artist: String::new(),
            subtitle,
            browse_id,
            playlist_id,
            artwork_url: extract_thumbnails_url(&Value::Object(r.clone())).unwrap_or_default(),
        })
    }

    fn parse_song_renderers(&self, root: &Value) -> Vec<YouTubeMusicTrack> {
        let mut renderers = Vec::new();
        collect_objects(root, "musicResponsiveListItemRenderer", &mut renderers);
        let mut songs: Vec<YouTubeMusicTrack> = renderers
            .iter()
            .filter_map(|r| self.parse_song(r))
            .collect();

        let mut queue_renderers = Vec::new();
        collect_objects(root, "playlistPanelVideoRenderer", &mut queue_renderers);
        songs.extend(
            queue_renderers
                .iter()
                .filter_map(|r| self.parse_playlist_panel_song(r)),
        );

        if songs.is_empty() {
            let mut yt_videos = Vec::new();
            collect_objects(root, "playlistVideoRenderer", &mut yt_videos);
            songs.extend(
                yt_videos
                    .iter()
                    .filter_map(|r| self.parse_playlist_video_renderer(r)),
            );
        }

        let mut seen = HashSet::new();
        songs
            .into_iter()
            .filter(|s| seen.insert(s.video_id.clone()))
            .collect()
    }

    fn direct_watch_video_id(&self, r: &Map<String, Value>) -> Option<String> {
        if let Some(vid) = r
            .get("playlistItemData")
            .and_then(|d| d.get("videoId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(vid.to_string());
        }
        if let Some(vid) = r
            .get("navigationEndpoint")
            .and_then(|n| n.get("watchEndpoint"))
            .and_then(|w| w.get("videoId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(vid.to_string());
        }
        if let Some(vid) = r
            .get("thumbnailOverlay")
            .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.get("musicPlayButtonRenderer"))
            .and_then(|p| p.get("playNavigationEndpoint"))
            .and_then(|n| n.get("watchEndpoint"))
            .and_then(|w| w.get("videoId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(vid.to_string());
        }
        None
    }

    fn parse_playlist_video_renderer(&self, r: &Map<String, Value>) -> Option<YouTubeMusicTrack> {
        let video_id = r.get("videoId").and_then(Value::as_str)?.to_string();
        if video_id.is_empty() {
            return None;
        }
        let title_obj = r.get("title")?;
        let title = title_obj.get("runs").and_then(runs_text).or_else(|| {
            title_obj
                .get("simpleText")
                .and_then(Value::as_str)
                .map(str::to_string)
        })?;
        if title.is_empty() {
            return None;
        }
        let artist = r
            .get("shortBylineText")
            .and_then(|b| b.get("runs"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|f| f.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("Unknown artist")
            .to_string();
        let duration = r
            .get("lengthSeconds")
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .or_else(|| v.as_i64())
            })
            .unwrap_or(0);
        let artwork_url = r
            .get("thumbnail")
            .and_then(|t| t.get("thumbnails"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|item| item.get("url"))
            .and_then(Value::as_str)
            .map(Self::high_resolution_artwork)
            .unwrap_or_default();

        Some(YouTubeMusicTrack {
            video_id,
            title,
            artist,
            artwork_url,
            duration_seconds: duration,
            ..Default::default()
        })
    }

    fn parse_playlist_panel_song(&self, r: &Map<String, Value>) -> Option<YouTubeMusicTrack> {
        if r.contains_key("unplayableText") {
            return None;
        }
        let video_id = r
            .get("videoId")
            .and_then(Value::as_str)
            .or_else(|| {
                r.get("navigationEndpoint")
                    .and_then(|n| n.get("watchEndpoint"))
                    .and_then(|w| w.get("videoId"))
                    .and_then(Value::as_str)
            })?
            .to_string();
        if video_id.is_empty() {
            return None;
        }
        let title_obj = r.get("title")?;
        let mut title = title_obj
            .get("runs")
            .and_then(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            title = title_obj
                .get("simpleText")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
        }
        if title.is_empty() {
            return None;
        }

        let details: Vec<&Map<String, Value>> = r
            .get("longBylineText")
            .or_else(|| r.get("shortBylineText"))
            .and_then(|b| b.get("runs"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();

        let mut artist = String::new();
        for run in &details {
            let bid = run
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("UC") {
                artist = val_str(run.get("text"));
                break;
            }
        }
        if artist.is_empty() {
            artist = details
                .iter()
                .filter_map(|e| e.get("text").and_then(Value::as_str))
                .find(|t| is_likely_artist_detail(t))
                .unwrap_or("Unknown artist")
                .to_string();
        }
        if artist.is_empty() {
            artist = "Unknown artist".to_string();
        }

        let mut album = String::new();
        let mut album_browse_id = String::new();
        for run in &details {
            let bid = run
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("MPRE") {
                album = val_str(run.get("text"));
                album_browse_id = bid.to_string();
                break;
            }
        }

        let mut duration = 0i64;
        if let Some(runs) = r
            .get("lengthText")
            .and_then(|l| l.get("runs"))
            .and_then(Value::as_array)
        {
            for e in runs {
                if let Some(d) = e
                    .get("text")
                    .and_then(Value::as_str)
                    .and_then(Self::parse_duration)
                {
                    duration = d;
                    break;
                }
            }
        }

        let artwork_url = video_frame_artwork(r, &video_id, renderer_artwork(r));
        Some(YouTubeMusicTrack {
            video_id,
            title,
            artist,
            album,
            artwork_url,
            duration_seconds: duration,
            album_browse_id,
            is_explicit: is_explicit_renderer(r),
            ..Default::default()
        })
    }

    fn parse_song(&self, r: &Map<String, Value>) -> Option<YouTubeMusicTrack> {
        let video_id = self
            .direct_watch_video_id(r)
            .or_else(|| find_string(&Value::Object(r.clone()), "videoId"))?;
        if video_id.is_empty() {
            return None;
        }
        let columns = r.get("flexColumns").and_then(Value::as_array);
        let col_text = |i: usize| -> Option<&Value> {
            columns?
                .get(i)?
                .get("musicResponsiveListItemFlexColumnRenderer")?
                .get("text")
        };
        let title = col_text(0)
            .and_then(|t| t.get("runs"))
            .and_then(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            return None;
        }
        let details: Vec<&Map<String, Value>> = col_text(1)
            .and_then(|t| t.get("runs"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();

        let mut artist = String::new();
        for run in &details {
            let bid = run
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("UC") {
                artist = val_str(run.get("text"));
                break;
            }
        }
        if artist.is_empty() {
            artist = details
                .iter()
                .filter_map(|e| e.get("text").and_then(Value::as_str))
                .find(|t| is_useful_detail(t) && Self::parse_duration(t).is_none())
                .unwrap_or("Unknown artist")
                .to_string();
        }
        if artist.is_empty() {
            artist = "Unknown artist".to_string();
        }

        let mut album = String::new();
        let mut album_browse_id = String::new();
        for run in &details {
            let bid = run
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("MPRE") {
                album = val_str(run.get("text"));
                album_browse_id = bid.to_string();
                break;
            }
        }

        let is_count = |run: &&Map<String, Value>| {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            !run.contains_key("navigationEndpoint")
                && text != artist
                && text.contains(|c: char| c.is_ascii_digit())
                && Self::parse_duration(text).is_none()
        };
        // Songs show plays in their own column; videos show views beside the uploader.
        let count_run = if find_string(&Value::Object(r.clone()), "musicVideoType")
            .is_some_and(|kind| kind != "MUSIC_VIDEO_TYPE_ATV")
        {
            details.iter().copied().rev().find(is_count)
        } else {
            col_text(2)
                .and_then(|t| t.pointer("/runs/0"))
                .and_then(Value::as_object)
                .filter(is_count)
        };
        let play_count = count_run
            .map(|run| val_str(run.get("text")).trim().to_string())
            .unwrap_or_default();

        let artwork_url = video_frame_artwork(r, &video_id, renderer_artwork(r));
        Some(YouTubeMusicTrack {
            video_id,
            title,
            artist,
            album,
            artwork_url,
            duration_seconds: duration_from_renderer(r),
            album_browse_id,
            is_explicit: is_explicit_renderer(r),
            play_count,
        })
    }

    fn parse_entity_renderers(
        &self,
        root: &Value,
        kind: YouTubeEntityKind,
    ) -> Vec<YouTubeMusicEntity> {
        let mut renderers = Vec::new();
        collect_objects(root, "musicResponsiveListItemRenderer", &mut renderers);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for r in renderers {
            if let Some(e) = self.parse_entity(&r, kind) {
                if seen.insert(e.browse_id.clone()) {
                    out.push(e);
                }
            }
        }
        out
    }

    fn parse_entity(
        &self,
        r: &Map<String, Value>,
        kind: YouTubeEntityKind,
    ) -> Option<YouTubeMusicEntity> {
        let browse = r
            .get("navigationEndpoint")
            .and_then(|n| n.get("browseEndpoint"))
            .and_then(Value::as_object)?;
        let browse_id = val_str(browse.get("browseId"));
        if browse_id.is_empty() {
            return None;
        }
        if kind == YouTubeEntityKind::Artist && !browse_id.starts_with("UC") {
            return None;
        }
        if kind == YouTubeEntityKind::Album && !browse_id.starts_with("MPRE") {
            return None;
        }
        let columns = r.get("flexColumns").and_then(Value::as_array);
        let name = columns
            .and_then(|cols| cols.first())
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|m| m.get("text"))
            .and_then(|t| t.get("runs"))
            .and_then(runs_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if name.is_empty() {
            return None;
        }
        let details: Vec<&Map<String, Value>> = columns
            .and_then(|cols| cols.get(1))
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|m| m.get("text"))
            .and_then(|t| t.get("runs"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_object).collect())
            .unwrap_or_default();

        let mut artist = String::new();
        if kind == YouTubeEntityKind::Album {
            for run in &details {
                let bid = run
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("browseEndpoint"))
                    .and_then(|b| b.get("browseId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if bid.starts_with("UC") {
                    artist = val_str(run.get("text"));
                    break;
                }
            }
        }
        let subtitle = details
            .iter()
            .filter_map(|e| e.get("text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|t| {
                !t.is_empty()
                    && !matches!(
                        *t,
                        "•" | "·"
                            | "Artist"
                            | "Album"
                            | "EP"
                            | "Single"
                            | "Artista"
                            | "Álbum"
                            | "Sencillo"
                            | "Artiste"
                            | "Künstler"
                            | "歌手"
                            | "艺人"
                            | "专辑"
                            | "单曲"
                            | "アーティスト"
                            | "アルバム"
                            | "シングル"
                            | "아티스트"
                            | "앨범"
                            | "싱글"
                            | "कलाकार"
                            | "एल्बम"
                    )
            })
            .collect::<Vec<_>>()
            .join(" • ");

        Some(YouTubeMusicEntity {
            kind,
            name,
            artist,
            subtitle,
            browse_id,
            playlist_id: find_string(&Value::Object(r.clone()), "playlistId").unwrap_or_default(),
            artwork_url: renderer_artwork(r),
        })
    }

    fn parse_playlist_renderers(&self, root: &Value) -> Vec<YouTubePlaylistSummary> {
        let mut renderers = Vec::new();
        for k in [
            "musicResponsiveListItemRenderer",
            "musicTwoRowItemRenderer",
            "gridPlaylistRenderer",
            "musicGridItemRenderer",
            "playlistRenderer",
        ] {
            collect_objects(root, k, &mut renderers);
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for r in renderers {
            if let Some(s) = parse_playlist_summary(&r) {
                if seen.insert(s.id.clone()) {
                    out.push(s);
                }
            }
        }
        out
    }

    fn playlist_track_containers(&self, root: &Value) -> Vec<Value> {
        let mut shelves = Vec::new();
        collect_objects(root, "musicPlaylistShelfRenderer", &mut shelves);
        collect_objects(root, "musicPlaylistShelfContinuation", &mut shelves);
        collect_objects(root, "playlistVideoListRenderer", &mut shelves);
        collect_objects(root, "playlistVideoListContinuation", &mut shelves);
        if !shelves.is_empty() {
            return shelves.into_iter().map(Value::Object).collect();
        }
        let mut music_shelves = Vec::new();
        collect_objects(root, "musicShelfRenderer", &mut music_shelves);
        for shelf in music_shelves {
            let v = Value::Object(shelf);
            if !self.parse_song_renderers(&v).is_empty() {
                return vec![v];
            }
        }
        if let Some(cont) = root
            .get("continuationContents")
            .and_then(|c| c.get("musicShelfContinuation"))
        {
            if cont.is_object() {
                return vec![cont.clone()];
            }
        }
        let mut out = Vec::new();
        for key in [
            "onResponseReceivedActions",
            "onResponseReceivedEndpoints",
            "onResponseReceivedCommands",
        ] {
            let Some(arr) = root.get(key).and_then(Value::as_array) else {
                continue;
            };
            for action in arr {
                let items = action
                    .get("appendContinuationItemsAction")
                    .and_then(|a| a.get("continuationItems"))
                    .or_else(|| {
                        action
                            .get("reloadContinuationItemsCommand")
                            .and_then(|r| r.get("continuationItems"))
                    });
                if let Some(it) = items {
                    out.push(it.clone());
                }
            }
        }
        out
    }

    fn continuation_token(&self, containers: &[Value], playlist_page: bool) -> Option<String> {
        for c in containers {
            let tok = if playlist_page {
                self.playlist_track_continuation_token(c)
            } else {
                generic_continuation_token(c)
            };
            if tok.as_deref().is_some_and(|t| !t.is_empty()) {
                return tok;
            }
        }
        None
    }

    fn playlist_track_continuation_token(&self, container: &Value) -> Option<String> {
        let contents = container
            .as_array()
            .or_else(|| container.get("contents").and_then(Value::as_array));
        if let Some(arr) = contents {
            if let Some(endpoint) = arr
                .last()
                .and_then(|l| l.get("continuationItemRenderer"))
                .and_then(|c| c.get("continuationEndpoint"))
            {
                let mut cmds = Vec::new();
                collect_objects(endpoint, "continuationCommand", &mut cmds);
                for cmd in cmds {
                    let token = val_str(cmd.get("token"));
                    let request = cmd.get("request").and_then(Value::as_str);
                    if !token.is_empty()
                        && (request.is_none()
                            || request == Some("CONTINUATION_REQUEST_TYPE_BROWSE"))
                    {
                        return Some(token);
                    }
                }
            }
        }
        if let Some(conts) = container.get("continuations").and_then(Value::as_array) {
            for c in conts {
                if let Some(token) = c
                    .get("nextContinuationData")
                    .and_then(|n| n.get("continuation"))
                    .and_then(Value::as_str)
                {
                    if !token.is_empty() {
                        return Some(token.to_string());
                    }
                }
            }
        }
        None
    }

    fn playlist_header(&self, root: &Value) -> Option<Map<String, Value>> {
        let first_header = |keys: &[&str]| -> Option<Map<String, Value>> {
            for k in keys {
                let mut found = Vec::new();
                collect_objects(root, k, &mut found);
                if let Some(first) = found.into_iter().next() {
                    return Some(first);
                }
            }
            None
        };

        if let Some(header) = root.get("header").and_then(Value::as_object) {
            let at = |path: &[&str]| -> Option<Map<String, Value>> {
                let mut node = Value::Object(header.clone());
                for p in path {
                    node = node.get(*p)?.clone();
                }
                node.as_object().cloned()
            };
            return at(&["musicDetailHeaderRenderer"])
                .or_else(|| at(&["musicResponsiveHeaderRenderer"]))
                .or_else(|| {
                    at(&[
                        "musicEditablePlaylistDetailHeaderRenderer",
                        "header",
                        "musicResponsiveHeaderRenderer",
                    ])
                })
                .or_else(|| {
                    at(&[
                        "musicEditablePlaylistDetailHeaderRenderer",
                        "header",
                        "musicDetailHeaderRenderer",
                    ])
                })
                .or_else(|| at(&["musicEditablePlaylistDetailHeaderRenderer"]))
                .or_else(|| at(&["musicVisualHeaderRenderer"]))
                .or_else(|| at(&["musicHeaderRenderer"]))
                .or_else(|| at(&["playlistHeaderRenderer"]))
                .or_else(|| {
                    first_header(&[
                        "musicResponsiveHeaderRenderer",
                        "musicDetailHeaderRenderer",
                        "musicEditablePlaylistDetailHeaderRenderer",
                        "musicVisualHeaderRenderer",
                        "musicHeaderRenderer",
                    ])
                });
        }

        first_header(&[
            "musicResponsiveHeaderRenderer",
            "musicDetailHeaderRenderer",
            "musicEditablePlaylistDetailHeaderRenderer",
            "musicVisualHeaderRenderer",
            "musicHeaderRenderer",
        ])
    }

    fn extract_title_from_header(
        &self,
        header: Option<&Map<String, Value>>,
        root: &Value,
    ) -> Option<String> {
        if let Some(h) = header {
            if let Some(text) = h
                .get("title")
                .and_then(|t| t.get("runs"))
                .and_then(runs_text)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                return Some(text);
            }
            if let Some(nested) = h.get("header").and_then(Value::as_object) {
                let inner = nested
                    .get("musicResponsiveHeaderRenderer")
                    .or_else(|| nested.get("musicDetailHeaderRenderer"))
                    .and_then(Value::as_object)
                    .unwrap_or(nested);
                if let Some(text) = inner
                    .get("title")
                    .and_then(|t| t.get("runs"))
                    .and_then(runs_text)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    return Some(text);
                }
            }
            if let Some(simple) = h
                .get("title")
                .and_then(|t| t.get("simpleText").or(Some(t)))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                return Some(simple);
            }
        }
        let mut titles = Vec::new();
        collect_objects(root, "musicResponsiveHeaderRenderer", &mut titles);
        for h in titles {
            if let Some(text) = h
                .get("title")
                .and_then(|t| t.get("runs"))
                .and_then(runs_text)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                return Some(text);
            }
        }
        None
    }

    fn extract_artwork_from_header(
        &self,
        header: Option<&Map<String, Value>>,
        root: &Value,
    ) -> Option<String> {
        if let Some(h) = header {
            if let Some(url) = extract_thumbnails_url(&Value::Object(h.clone())) {
                return Some(url);
            }
        }
        for k in [
            "musicResponsiveHeaderRenderer",
            "musicDetailHeaderRenderer",
            "musicEditablePlaylistDetailHeaderRenderer",
            "musicVisualHeaderRenderer",
            "musicThumbnailRenderer",
        ] {
            let mut found = Vec::new();
            collect_objects(root, k, &mut found);
            for f in found {
                if let Some(url) = extract_thumbnails_url(&Value::Object(f)) {
                    return Some(url);
                }
            }
        }
        None
    }
}

impl AlbumLookupApi for InnerTubeMusicApi {
    type AlbumItem = YouTubeMusicEntity;
    type SongItem = YouTubeMusicTrack;

    fn lookup_albums<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> AlbumBoxFuture<'a, Result<Vec<Self::AlbumItem>, String>> {
        Box::pin(async move {
            self.search_albums(query, limit)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn lookup_songs<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> AlbumBoxFuture<'a, Result<Vec<Self::SongItem>, String>> {
        Box::pin(async move {
            self.search_songs(query, limit)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

// Standalone Utility Helpers

fn add_cookie_pair(pairs: &mut BTreeMap<String, String>, name: &str, value: &str) {
    let n = name.trim();
    let mut v = value.trim();
    if n.is_empty() || v.is_empty() {
        return;
    }
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v = &v[1..v.len() - 1];
    }
    if v.is_empty() {
        return;
    }
    pairs.insert(n.to_string(), v.to_string());
}

fn now_unix_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn find_config(html: &str, key: &str) -> Option<String> {
    if html.is_empty() || key.is_empty() {
        return None;
    }
    let needle = format!("\"{key}\"");
    let mut search_from = 0;
    while let Some(rel) = html[search_from..].find(&needle) {
        let idx = search_from + rel + needle.len();
        search_from += rel + 1;
        let trimmed_colon = html[idx..].trim_start();
        if !trimmed_colon.starts_with(':') {
            continue;
        }
        let after_colon = trimmed_colon[1..].trim_start();
        if !after_colon.starts_with('"') {
            let numeric: String = after_colon
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if !numeric.is_empty() {
                return Some(numeric);
            }
            continue;
        }
        let value_start = &after_colon[1..];
        if let Some(end_quote) = value_start.find('"') {
            if end_quote == 0 {
                continue;
            }
            let m = &value_start[..end_quote];
            return Some(
                m.replace(r"\u003d", "=")
                    .replace(r"\x3d", "=")
                    .replace(r"\/", "/"),
            );
        }
    }
    None
}

fn val_str(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

fn scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_http_date(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc2822(raw) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%a, %d-%b-%Y %H:%M:%S GMT",
        "%a, %d %b %Y %H:%M:%S GMT",
        "%A, %d-%b-%y %H:%M:%S GMT",
        "%a %b %e %H:%M:%S %Y",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), fmt) {
            return Some(DateTime::from_naive_utc_and_offset(naive, Utc));
        }
    }
    None
}

fn is_digits(w: &str) -> bool {
    !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit())
}

fn is_confirmed_unavailable(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    CONFIRMED_UNAVAILABLE_REASONS
        .iter()
        .any(|r| lower.contains(r))
}

fn safe_error_detail(msg: &str) -> String {
    static RE_URL: OnceLock<Regex> = OnceLock::new();
    static RE_SPACE: OnceLock<Regex> = OnceLock::new();
    let stripped = RE_URL
        .get_or_init(|| Regex::new(r"https?://\S+").unwrap())
        .replace_all(msg, "<url>");
    let compact = RE_SPACE
        .get_or_init(|| Regex::new(r"\s+").unwrap())
        .replace_all(&stripped, " ")
        .trim()
        .to_string();
    if compact.chars().count() > 160 {
        let prefix: String = compact.chars().take(160).collect();
        format!("{prefix}…")
    } else {
        compact
    }
}

fn is_hdr_video_mime(lower_mime: &str) -> bool {
    lower_mime.contains("vp9.2")
        || lower_mime.contains("vp09.02")
        || (lower_mime.contains("av01") && lower_mime.contains(".10."))
}

fn video_codec_rank(lower_mime: &str) -> i32 {
    if lower_mime.contains("avc1") || lower_mime.contains("avc3") {
        3
    } else if lower_mime.contains("vp9") || lower_mime.contains("vp09") {
        2
    } else if lower_mime.contains("av01") {
        1
    } else {
        0
    }
}

fn prefer_video(next: &MusicVideoStream, prev: &MusicVideoStream) -> bool {
    let next_mp4 = i32::from(next.mime_type.contains("mp4"));
    let prev_mp4 = i32::from(prev.mime_type.contains("mp4"));
    if next_mp4 != prev_mp4 {
        next_mp4 > prev_mp4
    } else {
        next.bitrate > prev.bitrate
    }
}

fn mark_smallest_stream(stream: &ResolvedStream) -> ResolvedStream {
    let key = if let Some(rest) = stream.cache_key.strip_prefix("youtube:") {
        format!("youtube-min:{rest}")
    } else {
        format!("youtube-min:{}", stream.cache_key)
    };
    let mut cloned = stream.clone();
    cloned.cache_key = key;
    cloned
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongMoments {
    pub best_part_sec: Option<f64>,
    /// Length of the upload the best part was measured on.
    pub duration_sec: f64,
    pub view_count: u64,
}

fn parse_song_moments(root: &Value) -> SongMoments {
    let mut moments = SongMoments::default();
    let mut views = Vec::new();
    collect_objects(root, "videoViewCountRenderer", &mut views);
    if let Some(text) = views
        .first()
        .and_then(|v| v.get("viewCount")?.get("simpleText")?.as_str())
    {
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        moments.view_count = digits.parse().unwrap_or(0);
    }

    let mut lists = Vec::new();
    collect_objects(root, "markersList", &mut lists);
    let markers = lists
        .iter()
        .find(|list| {
            list.get("markerType").and_then(Value::as_str) == Some("MARKER_TYPE_HEATMAP")
        })
        .and_then(|list| list.get("markers")?.as_array());
    let points: Vec<(f64, f64, f64)> = markers
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let ms = |key: &str| {
                let v = m.get(key)?;
                v.as_f64().or_else(|| v.as_str()?.parse().ok())
            };
            let intensity = m.get("intensityScoreNormalized").and_then(Value::as_f64);
            Some((ms("startMillis")? / 1000.0, ms("durationMillis").unwrap_or(0.0) / 1000.0, intensity.unwrap_or(0.0)))
        })
        .collect();
    let Some((last_start, last_len, _)) = points.last() else {
        return moments;
    };
    moments.duration_sec = last_start + last_len;
    // Every video peaks at its start, where people begin watching.
    let intro = (moments.duration_sec * 0.1).max(20.0);
    moments.best_part_sec = points
        .iter()
        .filter(|(start, _, intensity)| *start >= intro && *intensity > 0.0)
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(start, _, _)| *start);
    moments
}

/// Official songs and music videos; not user uploads, nor videos YouTube Music has no type for.
fn counts_as_music(video_type: Option<&str>) -> bool {
    video_type.is_some_and(|kind| kind != "MUSIC_VIDEO_TYPE_UGC")
}

/// Removes user uploads with sexual titles from recommendations. Official releases always stay.
/// shortcut: English words only, extend the list if other languages get through.
fn drop_adult_uploads(value: &mut Value) {
    match value {
        Value::Array(items) => {
            items.retain(|item| !is_adult_upload(item));
            items.iter_mut().for_each(drop_adult_uploads);
        }
        Value::Object(map) => map.values_mut().for_each(drop_adult_uploads),
        _ => {}
    }
}

fn is_adult_upload(item: &Value) -> bool {
    static ADULT: OnceLock<Regex> = OnceLock::new();
    let Some(row) = [
        "musicResponsiveListItemRenderer",
        "musicTwoRowItemRenderer",
        "playlistPanelVideoRenderer",
    ]
    .iter()
    .find_map(|key| item.get(*key)) else {
        return false;
    };
    if find_string(row, "musicVideoType").as_deref() != Some("MUSIC_VIDEO_TYPE_UGC") {
        return false;
    }
    let title = row
        .pointer("/title/runs")
        .or_else(|| {
            row.pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs")
        })
        .and_then(runs_text)
        .unwrap_or_default();
    ADULT
        .get_or_init(|| {
            Regex::new(r"(?i)\b(?:nsfw|porno?|hentai|xxx|onlyfans|nudes?|naked|sexy|sexual|erotic|bikini|lingerie|twerk(?:ing)?|stripper|striptease|boobs?|milf)\b|\b18\s?\+").unwrap()
        })
        .is_match(&title)
}

/// The "E" YouTube Music shows on a row or card.
fn is_explicit_renderer(r: &Map<String, Value>) -> bool {
    ["badges", "subtitleBadges"]
        .iter()
        .filter_map(|key| r.get(*key)?.as_array())
        .flatten()
        .any(|badge| {
            badge
                .pointer("/musicInlineBadgeRenderer/icon/iconType")
                .and_then(Value::as_str)
                == Some("MUSIC_EXPLICIT_BADGE")
        })
}

/// Whether a search answer holds any result row or a top-result card.
fn has_search_results(root: &Value) -> bool {
    match root {
        Value::Object(map) => map.iter().any(|(key, child)| {
            matches!(
                key.as_str(),
                "musicResponsiveListItemRenderer" | "musicCardShelfRenderer"
            ) || has_search_results(child)
        }),
        Value::Array(items) => items.iter().any(has_search_results),
        _ => false,
    }
}

fn collect_objects(element: &Value, key: &str, out: &mut Vec<Map<String, Value>>) {
    match element {
        Value::Object(map) => {
            for (name, child) in map {
                if name == key {
                    if let Some(obj) = child.as_object() {
                        out.push(obj.clone());
                    }
                }
                collect_objects(child, key, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_objects(child, key, out);
            }
        }
        _ => {}
    }
}

fn collect_arrays<'a>(element: &'a Value, key: &str, out: &mut Vec<&'a [Value]>) {
    match element {
        Value::Object(map) => {
            for (name, child) in map {
                if name == key {
                    if let Some(arr) = child.as_array() {
                        out.push(arr.as_slice());
                    }
                }
                collect_arrays(child, key, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_arrays(child, key, out);
            }
        }
        _ => {}
    }
}

fn json_i64(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn parse_timed_lyrics_payload(page: &Value) -> Vec<YouTubeTimedLyricEntry> {
    let mut buckets = Vec::new();
    collect_arrays(page, "timedLyricsData", &mut buckets);
    if buckets.is_empty() {
        return Vec::new();
    }
    let mut entries: Vec<YouTubeTimedLyricEntry> = buckets
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let obj = node.as_object()?;
            let cue = obj.get("cueRange").and_then(Value::as_object)?;
            let start_ms = json_i64(cue.get("startTimeMilliseconds")).filter(|&ms| ms >= 0)?;
            let end_ms = json_i64(cue.get("endTimeMilliseconds"));
            let line = obj
                .get("lyricLine")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if line.is_empty() {
                return None;
            }
            let duration_ms = match end_ms {
                Some(end) if end > start_ms => end - start_ms,
                _ => 0,
            };
            Some(YouTubeTimedLyricEntry {
                start_ms,
                duration_ms,
                line: line.to_string(),
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.start_ms);
    entries
}

fn parse_description_shelf_lyrics(page: &Value) -> Option<String> {
    let mut shelves = Vec::new();
    collect_objects(page, "musicDescriptionShelfRenderer", &mut shelves);
    for shelf in shelves {
        let desc_obj = shelf.get("description");
        let desc =
            desc_obj.and_then(|d| d.get("runs").and_then(runs_text).or_else(|| runs_text(d)));
        if let Some(text) = desc.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            return Some(text);
        }
    }
    None
}

fn find_string(element: &Value, key: &str) -> Option<String> {
    match element {
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get(key) {
                return Some(s.clone());
            }
            for v in map.values() {
                if let Some(found) = find_string(v, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = find_string(v, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn runs_text(runs: &Value) -> Option<String> {
    let arr = runs.as_array()?;
    let mut out = String::new();
    for item in arr {
        if let Some(text) = item.get("text").and_then(Value::as_str) {
            out.push_str(text);
        }
    }
    Some(out)
}

fn search_handle_text(node: &Value) -> Option<String> {
    static RE_HANDLE: OnceLock<Regex> = OnceLock::new();
    let re = RE_HANDLE.get_or_init(|| Regex::new(r"@[\w.\-·]{1,39}").unwrap());
    match node {
        Value::String(s) => re.find(s).map(|m| m.as_str().to_string()),
        Value::Object(map) => {
            for k in ["runs", "simpleText", "text"] {
                if let Some(val) = map.get(k) {
                    if let Some(hit) = search_handle_text(val) {
                        return Some(hit);
                    }
                }
            }
            for (k, v) in map {
                if k == "runs" || k == "simpleText" || k == "text" {
                    continue;
                }
                if let Some(hit) = search_handle_text(v) {
                    return Some(hit);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(hit) = search_handle_text(v) {
                    return Some(hit);
                }
            }
            None
        }
        _ => None,
    }
}

fn account_email(h: &Map<String, Value>) -> String {
    match h.get("email") {
        Some(Value::Object(map)) => {
            if let Some(r) = map.get("runs").and_then(runs_text) {
                let t = r.trim();
                if !t.is_empty() {
                    return t.to_string();
                }
            }
            map.get("simpleText")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        }
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

fn switcher_page_id(item: &Map<String, Value>) -> String {
    static RE_PAGE_ID: OnceLock<Regex> = OnceLock::new();
    static RE_PAGE_PARAM: OnceLock<Regex> = OnceLock::new();
    let page_re = RE_PAGE_ID.get_or_init(|| Regex::new(r"^\d{15,25}$").unwrap());
    let param_re = RE_PAGE_PARAM.get_or_init(|| Regex::new(r"[?&]pageid=(\d+)").unwrap());

    let val = Value::Object(item.clone());
    let direct = find_string(&val, "pageId")
        .unwrap_or_default()
        .trim()
        .to_string();
    if page_re.is_match(&direct) {
        return direct;
    }
    let url = find_string(&val, "signinUrl")
        .or_else(|| find_string(&val, "signinurl"))
        .unwrap_or_default();
    if let Some(caps) = param_re.captures(&url) {
        let from_url = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        if page_re.is_match(from_url) {
            return from_url.to_string();
        }
    }
    String::new()
}

fn switcher_datasync_owner(item: &Map<String, Value>) -> Option<String> {
    let tokens = item
        .get("serviceEndpoint")
        .and_then(|v| v.get("selectActiveIdentityEndpoint"))
        .and_then(|v| v.get("supportedTokens"))
        .and_then(Value::as_array)?;
    tokens.iter().find_map(|token| {
        let raw = token
            .get("datasyncIdToken")
            .and_then(|v| v.get("datasyncIdToken"))
            .and_then(Value::as_str)?;
        let (first, second) = raw.split_once("||")?;
        let owner = if second.is_empty() { first } else { second };
        (!owner.is_empty()).then(|| owner.to_string())
    })
}

fn switcher_handle(item: &Map<String, Value>) -> String {
    let Some(node) = item.get("channelHandle") else {
        return String::new();
    };
    let runs = node
        .get("runs")
        .and_then(runs_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    if runs.starts_with('@') {
        return runs;
    }
    search_handle_text(node).unwrap_or_default()
}

fn first_browse_endpoint(node: &Value) -> Option<Map<String, Value>> {
    match node {
        Value::Object(map) => {
            if let Some(be) = map.get("browseEndpoint").and_then(Value::as_object) {
                if !val_str(be.get("browseId")).is_empty() {
                    return Some(be.clone());
                }
            }
            for v in map.values() {
                if let Some(found) = first_browse_endpoint(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = first_browse_endpoint(v) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn more_endpoint_of_carousel(carousel: &Map<String, Value>) -> Option<Map<String, Value>> {
    let header = carousel.get("header")?.as_object()?;
    for h in header.values() {
        if let Some(btn) = h.get("moreContentButton") {
            return first_browse_endpoint(btn);
        }
    }
    None
}

fn parse_mood_chips(root: &Value) -> Vec<YtMoodChip> {
    let mut chips = Vec::new();
    collect_objects(root, "chipCloudChipRenderer", &mut chips);
    chips
        .iter()
        .filter_map(|chip| {
            let endpoint = chip.get("navigationEndpoint")?.get("browseEndpoint")?;
            let browse_id = endpoint.get("browseId")?.as_str()?.to_string();
            // Chips without params (e.g. Podcasts) jump to another tab, not a mood page.
            let params = endpoint
                .get("params")?
                .as_str()
                .filter(|p| !p.is_empty())?
                .to_string();
            let title = home_shelf_title(chip.get("text"))?;
            Some(YtMoodChip {
                title,
                browse_id,
                params,
            })
        })
        .collect()
}

fn home_shelf_title(node: Option<&Value>) -> Option<String> {
    let obj = node?.as_object()?;
    let text = val_str(obj.get("text")).trim().to_string();
    if !text.is_empty() {
        return Some(text);
    }
    let runs = obj.get("runs").and_then(runs_text)?;
    let trimmed = runs.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn album_header_artist(header: Option<&Map<String, Value>>) -> Option<String> {
    let h = header?;
    for key in ["subtitle", "straplineTextOne"] {
        let Some(runs) = h
            .get(key)
            .and_then(|v| v.get("runs"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for run in runs {
            let bid = run
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("UC") {
                let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            if !is_likely_artist_detail(text)
                || (text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()))
            {
                continue;
            }
            return Some(text.to_string());
        }
    }
    None
}

fn first_run_text(node: Option<&Value>) -> Option<String> {
    let runs = node?.get("runs")?.as_array()?;
    let text = runs.first()?.get("text")?.as_str()?;
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn find_first_author(header: &Map<String, Value>) -> Option<String> {
    for k in ["subtitle", "straplineTextOne", "secondSubtitle"] {
        if let Some(text) = first_run_text(header.get(k)) {
            return Some(text);
        }
    }
    None
}

fn generic_continuation_token(root: &Value) -> Option<String> {
    let mut cmds = Vec::new();
    collect_objects(root, "continuationCommand", &mut cmds);
    for cmd in cmds {
        let token = val_str(cmd.get("token"));
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

/// Parses the `musicCardShelfRenderer` (Top result) of an unfiltered YT Music search.
fn parse_top_result(root: &Value) -> Option<YouTubeTopResult> {
    let mut cards = Vec::new();
    collect_objects(root, "musicCardShelfRenderer", &mut cards);
    let card = cards.into_iter().next()?;
    let title_run = card
        .get("title")
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .and_then(|runs| runs.first())
        .and_then(Value::as_object)?;
    let name = val_str(title_run.get("text")).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let endpoint = title_run
        .get("navigationEndpoint")
        .or_else(|| card.get("onTap"));
    let browse = endpoint.and_then(|e| e.get("browseEndpoint"));
    let browse_id = val_str(browse.and_then(|b| b.get("browseId")));
    let page_type = browse
        .and_then(|b| {
            b.pointer(
                "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
            )
        })
        .and_then(Value::as_str)
        .unwrap_or("");
    let watch = endpoint.and_then(|e| e.get("watchEndpoint"));
    let video_id = val_str(watch.and_then(|w| w.get("videoId")));
    let watch_type = watch
        .and_then(|w| {
            w.pointer("/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        })
        .and_then(Value::as_str)
        .unwrap_or("");

    let runs: Vec<&Map<String, Value>> = card
        .get("subtitle")
        .and_then(|s| s.get("runs"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let texts: Vec<String> = runs
        .iter()
        .map(|r| val_str(r.get("text")).trim().to_string())
        .filter(|t| !t.is_empty() && t != "•")
        .collect();
    let type_label = texts.first().cloned().unwrap_or_default();
    let mut artist = String::new();
    let mut artist_browse_id = String::new();
    for run in &runs {
        let bid = run
            .get("navigationEndpoint")
            .and_then(|n| n.get("browseEndpoint"))
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if bid.starts_with("UC") {
            artist = val_str(run.get("text"));
            artist_browse_id = bid.to_string();
            break;
        }
    }

    let kind = if page_type.ends_with("ARTIST") || browse_id.starts_with("UC") {
        "artist"
    } else if page_type.ends_with("ALBUM") || browse_id.starts_with("MPRE") {
        "album"
    } else if page_type.ends_with("PLAYLIST") || browse_id.starts_with("VL") {
        "playlist"
    } else if !video_id.is_empty() {
        if watch_type == "MUSIC_VIDEO_TYPE_ATV" || type_label.eq_ignore_ascii_case("song") {
            "song"
        } else {
            "video"
        }
    } else {
        return None;
    };

    Some(YouTubeTopResult {
        kind: kind.to_string(),
        name,
        subtitle: texts
            .iter()
            .skip(1)
            .cloned()
            .collect::<Vec<_>>()
            .join(" • "),
        type_label,
        artist,
        artist_browse_id,
        playlist_id: browse_id.strip_prefix("VL").unwrap_or("").to_string(),
        browse_id,
        video_id,
        artwork_url: renderer_artwork(&card),
    })
}

/// Music videos (OMV/UGC) come with a server-cropped square thumbnail that
/// cuts the sides off; use the full 16:9 frame instead, which the UI squeezes
/// into the 1:1 tile. Songs (ATV) keep their art.
fn video_frame_artwork(r: &Map<String, Value>, video_id: &str, artwork: String) -> String {
    let kind = find_string(&Value::Object(r.clone()), "musicVideoType").unwrap_or_default();
    if kind.ends_with("_OMV") || kind.ends_with("_UGC") {
        return format!("https://i.ytimg.com/vi/{video_id}/hq720.jpg");
    }
    artwork
}

fn renderer_artwork(r: &Map<String, Value>) -> String {
    let Some(thumb) = r.get("thumbnail").and_then(Value::as_object) else {
        return String::new();
    };
    if let Some(arr) = thumb
        .get("musicThumbnailRenderer")
        .and_then(|m| m.get("thumbnail"))
        .and_then(|t| t.get("thumbnails"))
        .and_then(Value::as_array)
    {
        if let Some(url) = arr
            .last()
            .and_then(|u| u.get("url"))
            .and_then(Value::as_str)
        {
            return InnerTubeMusicApi::high_resolution_artwork(url);
        }
    }
    if let Some(arr) = thumb.get("thumbnails").and_then(Value::as_array) {
        if let Some(url) = arr
            .last()
            .and_then(|u| u.get("url"))
            .and_then(Value::as_str)
        {
            return InnerTubeMusicApi::high_resolution_artwork(url);
        }
    }
    String::new()
}

fn extract_thumbnails_url(renderer: &Value) -> Option<String> {
    original_thumbnail_url(renderer).map(InnerTubeMusicApi::high_resolution_artwork)
}

fn original_thumbnail_url(renderer: &Value) -> Option<&str> {
    fn find<'a>(el: &'a Value, arrays: &mut Vec<&'a Vec<Value>>) {
        match el {
            Value::Object(map) => {
                if let Some(Value::Array(th)) = map.get("thumbnails") {
                    if !th.is_empty() {
                        arrays.push(th);
                    }
                }
                for v in map.values() {
                    find(v, arrays);
                }
            }
            Value::Array(arr) => {
                for v in arr {
                    find(v, arrays);
                }
            }
            _ => {}
        }
    }

    let node = match renderer {
        Value::Object(map) => map
            .get("thumbnail")
            .or_else(|| map.get("thumbnailRenderer"))
            .unwrap_or(renderer),
        other => other,
    };
    let mut arrays = Vec::new();
    find(node, &mut arrays);
    let arr = arrays.first()?;
    arr.iter()
        .rev()
        .find_map(|e| {
            e.get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            arr.iter().find_map(|e| {
                e.get("url")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
        })
}

fn duration_from_renderer(r: &Map<String, Value>) -> i64 {
    let length_seconds = r
        .get("lengthSeconds")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| v.as_i64())
        })
        .unwrap_or(0);
    if length_seconds > 0 && length_seconds <= 24 * 3600 {
        return length_seconds;
    }

    let from_text = |text: &Value| -> Option<i64> {
        match text {
            Value::String(s) => InnerTubeMusicApi::parse_duration(s),
            Value::Object(map) => {
                if let Some(simple) = map.get("simpleText").and_then(Value::as_str) {
                    if let Some(d) = InnerTubeMusicApi::parse_duration(simple) {
                        return Some(d);
                    }
                }
                if let Some(runs) = map.get("runs").and_then(Value::as_array) {
                    for run in runs {
                        if let Some(t) = run.get("text").and_then(Value::as_str) {
                            if let Some(d) = InnerTubeMusicApi::parse_duration(t) {
                                return Some(d);
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    };

    for key in ["flexColumns", "fixedColumns"] {
        if let Some(cols) = r.get(key).and_then(Value::as_array) {
            for col in cols {
                if let Some(obj) = col.as_object() {
                    for renderer in obj.values() {
                        if let Some(t) = renderer.get("text") {
                            if let Some(d) = from_text(t) {
                                return d;
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(lt) = r.get("lengthText") {
        if let Some(d) = from_text(lt) {
            return d;
        }
    }

    let mut overlays = Vec::new();
    collect_objects(
        &Value::Object(r.clone()),
        "thumbnailOverlayTimeStatusRenderer",
        &mut overlays,
    );
    for o in overlays {
        if let Some(t) = o.get("text") {
            if let Some(d) = from_text(t) {
                return d;
            }
        }
    }
    0
}

fn is_useful_detail(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() || matches!(v, "•" | "·") {
        return false;
    }
    let lower = v.to_lowercase();
    !matches!(
        lower.as_str(),
        "song"
            | "video"
            | "canción"
            | "cancion"
            | "vídeo"
            | "chanson"
            | "vidéo"
            | "titel"
            | "brano"
            | "música"
            | "musica"
            | "canção"
            | "cancao"
            | "lagu"
            | "bài hát"
            | "песня"
            | "видео"
            | "şarkı"
            | "歌曲"
            | "视频"
            | "曲"
            | "動画"
            | "노래"
            | "동영상"
            | "गीत"
            | "वीडियो"
            | "เพลง"
    )
}

fn is_likely_artist_detail(value: &str) -> bool {
    let v = value.trim();
    if !is_useful_detail(v) {
        return false;
    }
    let lower = v.to_lowercase();
    if matches!(
        lower.as_str(),
        "album"
            | "single"
            | "ep"
            | "playlist"
            | "albüm"
            | "tekli"
            | "oynatma listesi"
            | "álbum"
            | "sencillo"
            | "专辑"
            | "单曲"
            | "アルバム"
            | "シングル"
            | "앨범"
            | "싱글"
    ) {
        return false;
    }
    if InnerTubeMusicApi::parse_duration(v).is_some() {
        return false;
    }
    if v.len() == 4
        && (v.starts_with("19") || v.starts_with("20"))
        && v.chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    if lower.contains(" view") || lower.contains(" song") {
        return false;
    }
    true
}

fn parse_playlist_summary(r: &Map<String, Value>) -> Option<YouTubePlaylistSummary> {
    let nav = r
        .get("navigationEndpoint")
        .and_then(|n| n.get("browseEndpoint"))
        .and_then(Value::as_object)
        .or_else(|| {
            r.get("title")
                .and_then(|t| t.get("runs"))
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|f| f.get("navigationEndpoint"))
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(Value::as_object)
        })
        .or_else(|| {
            r.get("thumbnailOverlay")
                .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                .and_then(|m| m.get("content"))
                .and_then(|c| c.get("musicPlayButtonRenderer"))
                .and_then(|p| p.get("playNavigationEndpoint"))
                .and_then(|n| n.get("watchEndpoint"))
                .and_then(Value::as_object)
        })
        .or_else(|| {
            r.get("onTap")
                .and_then(|o| o.get("browseEndpoint"))
                .and_then(Value::as_object)
        })?;

    let browse_id = nav
        .get("browseId")
        .or_else(|| nav.get("playlistId"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if browse_id.is_empty() {
        return None;
    }
    let playlist_id = browse_id
        .strip_prefix("VL")
        .unwrap_or(browse_id)
        .to_string();

    let flex = r.get("flexColumns").and_then(Value::as_array);
    let title = flex
        .and_then(|cols| cols.first())
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|m| m.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(runs_text)
        .or_else(|| {
            let t = r.get("title")?;
            t.get("runs").and_then(runs_text).or_else(|| {
                t.get("simpleText")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        })?;
    if title.is_empty() {
        return None;
    }

    let subtitle_runs = flex
        .and_then(|cols| cols.get(1))
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|m| m.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .or_else(|| {
            r.get("subtitle")
                .and_then(|s| s.get("runs"))
                .and_then(Value::as_array)
        });

    let mut author = String::new();
    let mut track_count_text = String::new();
    if let Some(runs) = subtitle_runs {
        for e in runs {
            let bid = e
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if bid.starts_with("UC") {
                author = val_str(e.get("text"));
                break;
            }
        }
        if author.is_empty() {
            if let Some(first) = runs
                .first()
                .and_then(|f| f.get("text"))
                .and_then(Value::as_str)
            {
                if !first.eq_ignore_ascii_case("playlist") {
                    author = first.to_string();
                }
            }
        }
        for e in runs {
            let txt = e.get("text").and_then(Value::as_str).unwrap_or("");
            let low = txt.to_lowercase();
            if low.contains("song") || low.contains("track") {
                track_count_text = txt.to_string();
                break;
            }
        }
    }

    Some(YouTubePlaylistSummary {
        id: playlist_id,
        title: title.trim().to_string(),
        author: author.trim().to_string(),
        track_count_text,
        artwork_url: extract_thumbnails_url(&Value::Object(r.clone())).unwrap_or_default(),
    })
}

// Unit Tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn test_api() -> InnerTubeMusicApi {
        InnerTubeMusicApi::new(
            HttpClientFactory::create().expect("client"),
            Arc::new(SecureStore::in_memory()),
            None,
        )
    }

    fn auth_response(flag: &str) -> Value {
        json!({"responseContext": {"serviceTrackingParams": [{"params": [{"key": "logged_in", "value": flag}]}]}})
    }

    #[test]
    fn session_metadata_separates_account_index_and_channel() {
        let primary = InnerTubeMusicApi::session_metadata_from_html(
            r#"{"SESSION_INDEX":3,"DATASYNC_ID":"owner-a||","VISITOR_DATA":"visitor-a"}"#,
        )
        .unwrap();
        let brand = InnerTubeMusicApi::session_metadata_from_html(
            r#"{"SESSION_INDEX":"3","DATASYNC_ID":"brand-a||owner-a","VISITOR_DATA":"visitor-a"}"#,
        )
        .unwrap();
        let other = InnerTubeMusicApi::session_metadata_from_html(
            r#"{"SESSION_INDEX":7,"DATASYNC_ID":"owner-b||","VISITOR_DATA":"visitor-b"}"#,
        )
        .unwrap();
        assert_eq!(primary.account_id(), brand.account_id());
        assert_ne!(primary.account_id(), other.account_id());
        assert_eq!(primary.session_index, 3);
        assert_eq!(other.session_index, 7);
        assert!(InnerTubeMusicApi::session_metadata_from_html("consent or error page").is_err());
        let api = test_api();
        api.set_connection(YtConnection {
            connected: true,
            session_metadata: primary.clone(),
            ..Default::default()
        });
        assert_eq!(
            api.switch_channel("brand-a").unwrap().session_metadata,
            primary
        );
        assert_eq!(api.switch_channel("").unwrap().session_metadata, primary);
    }

    #[test]
    fn signed_in_observations_require_explicit_flags() {
        for (response, expected) in [
            (auth_response("1"), SignInObservation::SignedIn),
            (auth_response("0"), SignInObservation::SignedOut),
            (auth_response("unknown"), SignInObservation::Unknown),
            (json!({}), SignInObservation::Unknown),
            (Value::Null, SignInObservation::Unknown),
            (
                json!({"contents": {"text": "SIGN_IN"}}),
                SignInObservation::Unknown,
            ),
            (
                json!({"error": {"message": "consent required"}}),
                SignInObservation::Unknown,
            ),
            (
                json!("malformed or changed payload"),
                SignInObservation::Unknown,
            ),
        ] {
            assert_eq!(InnerTubeMusicApi::sign_in_observation(&response), expected);
            let api = test_api();
            api.observe_authenticated_browse(&response);
            assert_eq!(api.auth_stale(), expected == SignInObservation::SignedOut);
        }
    }

    #[test]
    fn empty_library_is_distinct_from_signed_out_and_changed_response() {
        let mut empty = auth_response("1");
        empty["contents"] = json!({"musicShelfRenderer": {"contents": []}});
        assert!(InnerTubeMusicApi::validate_library_response(&empty).is_ok());
        assert!(matches!(
            InnerTubeMusicApi::validate_library_response(&auth_response("0")),
            Err(InnerTubeError::SignedOut)
        ));
        assert!(matches!(
            InnerTubeMusicApi::validate_library_response(&json!({})),
            Err(InnerTubeError::UnexpectedResponse)
        ));
    }

    #[tokio::test]
    async fn authenticated_requests_use_session_headers_and_body_for_primary_and_brand() {
        use axum::{extract::Request, routing::post, Router};
        let observed = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&observed);
        let router = Router::new().route(
            "/browse",
            post(move |request: Request| {
                let captured = Arc::clone(&captured);
                async move {
                    let headers = request.headers().clone();
                    let bytes = axum::body::to_bytes(request.into_body(), 16_384)
                        .await
                        .unwrap();
                    let body: Value = serde_json::from_slice(&bytes).unwrap();
                    captured.lock().unwrap().push((headers, body));
                    axum::Json(json!({"ok": true}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/browse", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let api = test_api();
        api.web_config.write().unwrap().initialized = true;
        for (index, visitor, page_id) in [
            (3, "visitor-a", ""),
            (3, "visitor-a", "brand-a"),
            (7, "visitor-b", ""),
        ] {
            api.set_connection(YtConnection {
                connected: true,
                active_page_id: page_id.to_string(),
                session_metadata: YtSessionMetadata {
                    session_index: index,
                    visitor_data: visitor.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            });
            api.post_json(
                &url,
                &json!({"context": {"client": {"visitorData": "public"}}}),
                "WEB_REMIX",
                "test",
                "test",
                true,
                None,
                None,
                Some("public"),
                1,
                None,
                None,
            )
            .await
            .unwrap();
        }
        server.abort();
        let requests = observed.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for ((headers, body), (index, visitor, page)) in requests.iter().zip([
            ("3", "visitor-a", None),
            ("3", "visitor-a", Some("brand-a")),
            ("7", "visitor-b", None),
        ]) {
            assert_eq!(headers["X-Goog-AuthUser"], index);
            assert_eq!(headers["X-Goog-Visitor-Id"], visitor);
            assert_eq!(
                headers
                    .get("X-Goog-PageId")
                    .map(|value| value.to_str().unwrap()),
                page
            );
            assert_eq!(
                body.pointer("/context/client/visitorData")
                    .and_then(Value::as_str),
                Some(visitor)
            );
        }
    }

    #[tokio::test]
    async fn account_removal_and_sign_out_reject_late_rotations() {
        let api = test_api();
        let mut profiles = vec![
            YtProfile {
                account_id: "one".to_string(),
                cookies: "SID=test-one".to_string(),
                ..Default::default()
            },
            YtProfile {
                account_id: "two".to_string(),
                cookies: "SID=test-two".to_string(),
                ..Default::default()
            },
        ];
        crate::commands::extractor::save_yt_profiles(&api.secure, &mut profiles);
        let previous = YtConnection {
            connected: true,
            account_id: "one".to_string(),
            cookies: "SID=test-one".to_string(),
            ..Default::default()
        };
        api.set_connection(previous.clone());
        let replacement = api.remove_account("one").await.unwrap().unwrap();
        assert_eq!(replacement.account_id, "two");
        assert!(!api.connection().connected);
        assert_eq!(
            crate::commands::extractor::load_yt_profiles(&api.secure).len(),
            1
        );
        assert_eq!(
            api.secure
                .read(&crate::commands::extractor::yt_profile_cookie_key("two"))
                .as_deref(),
            Some("SID=test-two")
        );
        assert!(api
            .secure
            .read(&crate::commands::extractor::yt_profile_cookie_key("one"))
            .is_none());
        api.apply_rotated_set_cookies(
            &["SID=late; Domain=.youtube.com".to_string()],
            "music.youtube.com",
            &previous,
        )
        .await;
        assert!(!api.connection().connected);
        api.sign_out().await;
        api.apply_rotated_set_cookies(
            &["SID=late; Domain=.youtube.com".to_string()],
            "music.youtube.com",
            &previous,
        )
        .await;
        assert!(api.secure.read_yt_profiles().is_none());
        assert!(api.secure.read_yt_cookies().is_none());
        assert!(api
            .secure
            .read(&crate::commands::extractor::yt_profile_cookie_key("two"))
            .is_none());
    }

    #[tokio::test]
    async fn removing_an_inactive_account_preserves_the_active_session() {
        let api = test_api();
        let mut profiles = vec![YtProfile {
            account_id: "inactive".to_string(),
            ..Default::default()
        }];
        crate::commands::extractor::save_yt_profiles(&api.secure, &mut profiles);
        let session = YtConnection {
            connected: true,
            account_id: "active".to_string(),
            ..Default::default()
        };
        api.set_connection(session.clone());
        assert!(api.remove_account("inactive").await.unwrap().is_none());
        assert_eq!(api.connection(), session);
    }

    #[test]
    fn top_result_parses_artist_and_song_cards() {
        let artist = json!({"contents": [{"musicCardShelfRenderer": {
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://lh3.googleusercontent.com/a=w60-h60"}]}}},
            "title": {"runs": [{"text": "Arijit Singh", "navigationEndpoint": {"browseEndpoint": {
                "browseId": "UCDxKh1gFWeYsqePvgVzmPoQ",
                "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}}]},
            "subtitle": {"runs": [{"text": "Artist"}, {"text": " • "}, {"text": "41.2M monthly audience"}]}
        }}]});
        let r = parse_top_result(&artist).expect("artist card");
        assert_eq!(r.kind, "artist");
        assert_eq!(r.name, "Arijit Singh");
        assert_eq!(r.type_label, "Artist");
        assert_eq!(r.subtitle, "41.2M monthly audience");
        assert_eq!(r.browse_id, "UCDxKh1gFWeYsqePvgVzmPoQ");
        assert!(!r.artwork_url.is_empty());

        let song = json!({"musicCardShelfRenderer": {
            "title": {"runs": [{"text": "Full Set", "navigationEndpoint": {"watchEndpoint": {
                "videoId": "abc123XYZ00",
                "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}]},
            "subtitle": {"runs": [{"text": "Song"}, {"text": " • "},
                {"text": "Dhanda Nyoliwala", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCxyz"}}},
                {"text": " • "}, {"text": "3:46"}]}
        }});
        let r = parse_top_result(&song).expect("song card");
        assert_eq!(r.kind, "song");
        assert_eq!(r.video_id, "abc123XYZ00");
        assert_eq!(r.artist, "Dhanda Nyoliwala");
        assert_eq!(r.artist_browse_id, "UCxyz");
        assert_eq!(r.subtitle, "Dhanda Nyoliwala • 3:46");

        let tr_song = json!({"musicCardShelfRenderer": {
            "title": {"runs": [{"text": "Sebebi Yar", "navigationEndpoint": {"watchEndpoint": {
                "videoId": "tr123XYZ00",
                "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}]},
            "subtitle": {"runs": [{"text": "Şarkı"}, {"text": " • "},
                {"text": "BLOK3", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCtr1"}}},
                {"text": " • "}, {"text": "3:06"}]}
        }});
        let tr_r = parse_top_result(&tr_song).expect("turkish song card");
        assert_eq!(tr_r.artist, "BLOK3");

        assert!(parse_top_result(&json!({"contents": []})).is_none());

        assert!(has_search_results(&artist));

        let point = |second: u64, intensity: f64| {
            json!({"startMillis": (second * 1000).to_string(), "durationMillis": "30000",
                "intensityScoreNormalized": intensity})
        };
        let moments = parse_song_moments(&json!({
            "a": {"videoViewCountRenderer": {"viewCount": {"simpleText": "1,234,567 views"}}},
            "b": {"markersList": {"markerType": "MARKER_TYPE_HEATMAP", "markers": [
                point(0, 1.0), point(30, 0.2), point(60, 0.9), point(90, 0.4)]}},
        }));
        assert_eq!(moments, SongMoments {
            best_part_sec: Some(60.0), duration_sec: 120.0, view_count: 1_234_567,
        });
        assert_eq!(parse_song_moments(&json!({})), SongMoments::default());

        assert!(counts_as_music(Some("MUSIC_VIDEO_TYPE_ATV")));
        assert!(!counts_as_music(Some("MUSIC_VIDEO_TYPE_UGC")));
        assert!(!counts_as_music(None));
        let card = |title: &str, kind: &str| {
            json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": title}]},
                "navigationEndpoint": {"watchEndpoint": {"musicVideoType": kind}}}})
        };
        let mut shelf = json!({"contents": [
            card("Sexy bikini dance 18+", "MUSIC_VIDEO_TYPE_UGC"),
            card("Sexy And I Know It", "MUSIC_VIDEO_TYPE_OMV"),
            card("Essex live set", "MUSIC_VIDEO_TYPE_UGC"),
        ]});
        drop_adult_uploads(&mut shelf);
        assert_eq!(shelf["contents"].as_array().unwrap().len(), 2);

        let song_row = |video_type: &str, badge: &str, details: Value, third: Value| {
            json!({"musicResponsiveListItemRenderer": {
                "playlistItemData": {"videoId": "abc"},
                "navigationEndpoint": {"watchEndpoint": {"videoId": "abc",
                    "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": video_type}}}},
                "badges": [{"musicInlineBadgeRenderer": {"icon": {"iconType": badge}}}],
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Song"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": details}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [third]}}}
                ]
            }})
        };
        let api = test_api();
        let artist_run = json!({"text": "blink-182", "navigationEndpoint": {"browseEndpoint": {"browseId": "UC1"}}});
        let audio = song_row("MUSIC_VIDEO_TYPE_ATV", "MUSIC_EXPLICIT_BADGE",
            json!([artist_run.clone(), {"text": " • "}, {"text": "3:47"}]), json!({"text": "227M plays"}));
        let audio = &api.parse_song_renderers(&audio)[0];
        assert!(audio.is_explicit);
        assert_eq!(audio.play_count, "227M plays");
        let album = json!({"text": "1989", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPRE1"}}});
        let video = song_row("MUSIC_VIDEO_TYPE_OMV", "OTHER",
            json!([artist_run, {"text": " • "}, {"text": "359M views"}, {"text": " • "}, {"text": "3:47"}]), album.clone());
        let video = &api.parse_song_renderers(&video)[0];
        assert!(!video.is_explicit);
        assert_eq!(video.play_count, "359M views");
        let plain = song_row("MUSIC_VIDEO_TYPE_ATV", "OTHER", json!([{"text": "blink-182"}]), album);
        assert_eq!(api.parse_song_renderers(&plain)[0].play_count, "");
        assert!(!has_search_results(&json!({"contents": [{"messageRenderer": {}}]})));
    }

    #[test]
    fn normalize_cookies_supports_header_netscape_and_json() {
        let header = r#"SAPISID="abc/123"; SID=xyz; PREF=f6=400"#;
        let norm1 = InnerTubeMusicApi::normalize_cookies(header).expect("header ok");
        assert_eq!(norm1, "PREF=f6=400; SAPISID=abc/123; SID=xyz");

        let netscape = "\
# Netscape HTTP Cookie File
#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\t__Secure-3PAPISID\t3ptok
.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tsidval
";
        let norm2 = InnerTubeMusicApi::normalize_cookies(netscape).expect("netscape ok");
        assert_eq!(norm2, "SID=sidval; __Secure-3PAPISID=3ptok");

        let json_arr = r#"[{"name":"APISID","value":"ap1"},{"name":"HSID","value":"h1"}]"#;
        let norm3 = InnerTubeMusicApi::normalize_cookies(json_arr).expect("json ok");
        assert_eq!(norm3, "APISID=ap1; HSID=h1");

        let missing_sapisid = InnerTubeMusicApi::normalize_cookies("SID=1; HSID=2");
        assert!(missing_sapisid.is_err());
    }

    #[test]
    fn merge_rotated_cookies_adopts_short_lived_rotation_cookies() {
        let jar = "SID=keep_me; __Secure-1PSIDTS=old";
        let set_cookies = vec![
            "__Secure-1PSIDTS=new; Domain=.youtube.com; Secure".to_string(),
            "__Secure-3PSIDTS=fresh3; Domain=.youtube.com; Secure".to_string(),
            "SIDCC=cc; Domain=.google.com".to_string(),
            "NID=tracker; Domain=.google.com".to_string(),
            "__Secure-1PSIDCC=x; Max-Age=0; Domain=.youtube.com".to_string(),
        ];
        let rotated =
            InnerTubeMusicApi::merge_rotated_cookies(jar, &set_cookies, "accounts.youtube.com")
                .unwrap();
        assert_eq!(
            rotated,
            "SID=keep_me; __Secure-1PSIDTS=new; __Secure-3PSIDTS=fresh3; SIDCC=cc"
        );
    }

    #[test]
    fn rotate_cookies_token_is_read_from_the_page() {
        assert_eq!(
            rotate_cookies_token("init(  '1234567890' , 1)").as_deref(),
            Some("1234567890")
        );
        assert_eq!(
            rotate_cookies_token(r#"{"a":"12345678901"}"#).as_deref(),
            Some("12345678901")
        );
        assert_eq!(rotate_cookies_token("nothing here"), None);
    }

    #[test]
    fn merge_rotated_cookies_updates_existing_scoped_keys_only() {
        let jar = "SAPISID=old_sapi; __Secure-1PAPISIDTS=old_ts; SID=keep_me";
        let set_cookies = vec![
            "__Secure-1PAPISIDTS=new_ts; Domain=.youtube.com; Path=/; Secure".to_string(),
            "VISITOR_INFO1_LIVE=ignore_untracked; Domain=.youtube.com".to_string(),
            "SID=deleted; Max-Age=0; Domain=.youtube.com".to_string(),
            "SAPISID=evil; Domain=.example.com".to_string(),
        ];
        let rotated =
            InnerTubeMusicApi::merge_rotated_cookies(jar, &set_cookies, "music.youtube.com")
                .expect("should update __Secure-1PAPISIDTS");
        assert_eq!(
            rotated,
            "SAPISID=old_sapi; __Secure-1PAPISIDTS=new_ts; SID=keep_me"
        );
    }

    #[test]
    fn sort_stream_candidates_prefers_audio_only_adaptive_and_tier() {
        let mk = |itag: i64, bitrate: i64, adaptive: bool, audio_only: bool, mime: &str| {
            StreamCandidate {
                stream: ResolvedStream {
                    url: format!("https://example.com/{itag}"),
                    mime_type: mime.to_string(),
                    bitrate_kbps: (bitrate / 1000) as i32,
                    ..Default::default()
                },
                adaptive,
                bitrate,
                itag,
                is_audio_only: audio_only,
            }
        };
        let mut list = vec![
            mk(18, 96_000, false, false, "video/mp4"),
            mk(251, 160_000, true, true, "audio/webm"),
            mk(249, 50_000, true, true, "audio/webm"),
            mk(999, 128_000, false, false, "application/vnd.apple.mpegurl"),
        ];
        InnerTubeMusicApi::sort_stream_candidates(&mut list, false);
        assert_eq!(list[0].itag, 251);
        assert_eq!(list[1].itag, 249);
        assert_eq!(list[2].itag, 18);
        assert_eq!(list[3].itag, 999);

        InnerTubeMusicApi::sort_stream_candidates(&mut list, true);
        assert_eq!(list[0].itag, 249);
        assert_eq!(list[1].itag, 251);
    }

    #[test]
    fn match_scoring_and_normalization_parity() {
        assert_eq!(
            InnerTubeMusicApi::normalize("Ke$ha – TiK ToK"),
            "kesha tik tok"
        );
        assert_eq!(
            InnerTubeMusicApi::core_song_title(
                "Artist - Song Name (Official Video) ft. Guest",
                "Artist"
            ),
            "Song Name"
        );
        let orig = YouTubeMusicTrack {
            video_id: "id1".to_string(),
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            duration_seconds: 200,
            ..Default::default()
        };
        let remix = YouTubeMusicTrack {
            video_id: "id2".to_string(),
            title: "Blinding Lights (Slowed + Reverb Remix)".to_string(),
            artist: "The Weeknd".to_string(),
            duration_seconds: 230,
            ..Default::default()
        };
        assert!(
            InnerTubeMusicApi::match_score(&orig, "Blinding Lights", "The Weeknd")
                > InnerTubeMusicApi::match_score(&remix, "Blinding Lights", "The Weeknd")
        );

        let bieber = YouTubeMusicTrack {
            video_id: "DcDbKDAb7go".to_string(),
            title: "What Do You Mean?".to_string(),
            artist: "Justin Bieber".to_string(),
            ..Default::default()
        };
        let cover = YouTubeMusicTrack {
            video_id: "BlGOExzHJVI".to_string(),
            title: "What Do You Mean".to_string(),
            artist: "SibeRya".to_string(),
            ..Default::default()
        };
        let title_tagged = YouTubeMusicTrack {
            video_id: "vid3".to_string(),
            title: "Justin Bieber - What Do You Mean? (Audio)".to_string(),
            artist: "Pop Hits".to_string(),
            ..Default::default()
        };
        assert!(InnerTubeMusicApi::candidate_shares_artist(
            &bieber,
            "Justin Bieber"
        ));
        assert!(!InnerTubeMusicApi::candidate_shares_artist(
            &cover,
            "Justin Bieber"
        ));
        assert!(InnerTubeMusicApi::candidate_shares_artist(
            &title_tagged,
            "Justin Bieber"
        ));
        assert!(InnerTubeMusicApi::candidate_shares_artist(&cover, ""));
        assert!(InnerTubeMusicApi::candidate_shares_artist(
            &cover,
            "Unknown Artist"
        ));
    }

    #[tokio::test]
    async fn loopback_proxy_starts_and_handles_missing_token() {
        let client = HttpClientFactory::create().expect("client");
        let server = LocalLoopbackStreamServer::start(client.clone())
            .await
            .expect("loopback server");
        let url = server.register(
            "tok1",
            ResolvedStream {
                url: "https://example.invalid/audio.webm".to_string(),
                ..Default::default()
            },
        );
        assert!(url.starts_with(&format!("http://127.0.0.1:{}/stream/tok1", server.port())));
        let missing_res = client
            .get(format!("http://127.0.0.1:{}/stream/unknown", server.port()))
            .send()
            .await
            .expect("request");
        assert_eq!(missing_res.status().as_u16(), 404);
    }

    #[test]
    fn mood_chips_keep_title_and_browse_endpoint() {
        let root = json!({"header": {"chipCloudRenderer": {"chips": [
            {"chipCloudChipRenderer": {"text": {"runs": [{"text": "Relax"}]},
                "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_home", "params": "ggMPOg1uXzJ3"}}}},
            {"chipCloudChipRenderer": {"text": {"runs": [{"text": "Podcasts"}]},
                "navigationEndpoint": {"browseEndpoint": {"browseId": "FEmusic_podcasts"}}}}
        ]}}});
        let chips = parse_mood_chips(&root);
        assert_eq!(
            chips,
            vec![YtMoodChip {
                title: "Relax".into(),
                browse_id: "FEmusic_home".into(),
                params: "ggMPOg1uXzJ3".into(),
            }]
        );
    }

    #[test]
    fn grid_renderer_sections_parse_as_card_shelves() {
        let api = test_api();
        let root = json!({"contents": {"sectionListRenderer": {"contents": [{"gridRenderer": {
            "header": {"gridHeaderRenderer": {"title": {"runs": [{"text": "Featured playlists"}]}}},
            "items": [{"musicTwoRowItemRenderer": {
                "title": {"runs": [{"text": "Chill Vibes"}]},
                "subtitle": {"runs": [{"text": "YouTube Music"}]},
                "thumbnailRenderer": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://lh3.googleusercontent.com/x=w226-h226"}]}}},
                "navigationEndpoint": {"browseEndpoint": {"browseId": "VLRDCLAK5uy_chill",
                    "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_PLAYLIST"}}}}
            }}]
        }}]}}});
        let shelves = api.parse_home_shelves(&root, 10, 10);
        assert_eq!(shelves.len(), 1);
        assert_eq!(shelves[0].title, "Featured playlists");
        assert_eq!(shelves[0].entities.len(), 1);
        assert_eq!(shelves[0].entities[0].name, "Chill Vibes");
    }

    #[test]
    fn parse_switcher_channels_extracts_runs_name_and_preserves_avatar_url() {
        let api = test_api();
        let payload = json!({
            "actions": [
                {"accountItem": {
                    "accountName": {"runs": [{"text": "Primary account"}]},
                    "isSelected": true,
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "111||"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": { "runs": [{ "text": "Metanoia Music" }] },
                    "channelHandle": { "runs": [{ "text": "@TheMetanoia17" }] },
                    "accountPhoto": {
                        "thumbnails": [{
                            "url": "https://yt3.ggpht.com/ytc/AIdro_test=s88-c-k-c0x00ffffff-no-rj"
                        }]
                    },
                    "pageId": "108456789012345678901",
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "108456789012345678901||111"}},
                        {"pageIdToken": {"pageId": "108456789012345678901"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": {"runs": [{"text": "Other Google account brand"}]},
                    "pageId": "208456789012345678901",
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "208456789012345678901||222"}},
                        {"pageIdToken": {"pageId": "208456789012345678901"}}
                    ]}}
                }}
            ]
        });
        let channels = api.parse_switcher_channels(&payload);
        assert_eq!(channels.len(), 2);
        assert!(channels[0].is_main());
        assert_eq!(channels[1].name, "Metanoia Music");
        assert_eq!(channels[1].handle, "@TheMetanoia17");
        assert_eq!(channels[1].page_id, "108456789012345678901");
        assert_eq!(
            channels[1].photo_url,
            "https://yt3.ggpht.com/ytc/AIdro_test=s88-c-k-c0x00ffffff-no-rj"
        );
    }

    #[test]
    fn parse_switcher_channels_keeps_primary_account_without_page_id() {
        let api = test_api();
        let payload = json!({
            "actions": [
                {"accountItem": {
                    "accountName": {"runs": [{"text": "Primary Google account"}]},
                    "isSelected": true,
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "111||"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": {"runs": [{"text": "Brand channel"}]},
                    "pageId": "108456789012345678901",
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "108456789012345678901||111"}},
                        {"pageIdToken": {"pageId": "108456789012345678901"}}
                    ]}}
                }}
            ]
        });

        let channels = api.parse_switcher_channels(&payload);
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name, "Primary Google account");
        assert!(channels[0].is_main());
        assert_eq!(channels[1].page_id, "108456789012345678901");
    }

    #[test]
    fn parse_switcher_channels_keeps_owned_channels_when_brand_is_selected() {
        let api = test_api();
        let payload = json!({
            "actions": [
                {"accountItem": {
                    "accountName": {"simpleText": "Selected brand"},
                    "isSelected": true,
                    "pageId": "108456789012345678901",
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "108456789012345678901||111"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": {"simpleText": "Foreign primary"},
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "222||"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": {"simpleText": "Owned primary"},
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "111||"}}
                    ]}}
                }},
                {"accountItem": {
                    "accountName": {"simpleText": "Foreign brand"},
                    "pageId": "208456789012345678901",
                    "serviceEndpoint": {"selectActiveIdentityEndpoint": {"supportedTokens": [
                        {"datasyncIdToken": {"datasyncIdToken": "208456789012345678901||222"}}
                    ]}}
                }}
            ]
        });

        let channels = api.parse_switcher_channels(&payload);
        assert_eq!(channels.len(), 2);
        assert!(channels[0].is_main());
        assert_eq!(channels[0].name, "Owned primary");
        assert_eq!(channels[1].page_id, "108456789012345678901");
    }

    #[test]
    fn parse_switcher_channels_without_owner_keeps_only_selected_channel() {
        let api = test_api();
        let payload = json!({"actions": [
            {"accountItem": {
                "accountName": {"simpleText": "Selected brand"},
                "isSelected": true,
                "pageId": "108456789012345678901"
            }},
            {"accountItem": {
                "accountName": {"simpleText": "Unknown primary"}
            }}
        ]});

        let channels = api.parse_switcher_channels(&payload);
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "Selected brand");

        let unselected = json!({"accountItem": {
            "accountName": {"simpleText": "Unknown primary"}
        }});
        assert!(api.parse_switcher_channels(&unselected).is_empty());
    }

    #[test]
    fn channel_switch_increments_generation_without_replacing_session() {
        let api = test_api();
        api.set_connection(YtConnection {
            connected: true,
            cookies: "SID=active".to_string(),
            profile_email: "listener@example.test".to_string(),
            active_page_id: "old-page".to_string(),
            generation: 4,
            ..Default::default()
        });

        let switched = api.switch_channel("new-page").expect("switch channel");
        assert_eq!(switched.active_page_id, "new-page");
        assert_eq!(switched.generation, 5);
        assert_eq!(switched.cookies, "SID=active");
        assert_eq!(api.connection(), switched);
    }

    #[test]
    fn rotated_cookies_update_only_the_matching_profile() {
        let previous = YtConnection {
            profile_email: "one@example.test".to_string(),
            webview_profile: "account-one".to_string(),
            cookies: "SID=old-one".to_string(),
            ..Default::default()
        };
        let mut profiles = vec![
            YtProfile {
                email: "one@example.test".to_string(),
                webview_profile: "account-one".to_string(),
                cookies: "SID=old-one".to_string(),
                ..Default::default()
            },
            YtProfile {
                email: "two@example.test".to_string(),
                webview_profile: "account-two".to_string(),
                cookies: "SID=old-two".to_string(),
                ..Default::default()
            },
        ];

        assert!(YtProfile::update_rotated_cookies(
            &mut profiles,
            &previous,
            "SID=new-one"
        ));
        assert_eq!(profiles[0].cookies, "SID=new-one");
        assert_eq!(profiles[1].cookies, "SID=old-two");
    }

    #[test]
    fn high_resolution_artwork_preserves_avatars_and_query_params() {
        assert_eq!(
            InnerTubeMusicApi::high_resolution_artwork(
                "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj"
            ),
            "https://lh3.googleusercontent.com/abc=w512-h512-l90-rj"
        );
        assert_eq!(
            InnerTubeMusicApi::high_resolution_artwork(
                "//lh3.googleusercontent.com/abc=w60-h60-l90-rj?foo=bar"
            ),
            "https://lh3.googleusercontent.com/abc=w512-h512-l90-rj?foo=bar"
        );
        assert_eq!(
            InnerTubeMusicApi::high_resolution_artwork(
                "https://yt3.ggpht.com/ytc/avatar=s88-c-k-c0x00ffffff-no-rj"
            ),
            "https://yt3.ggpht.com/ytc/avatar=s88-c-k-c0x00ffffff-no-rj"
        );
        assert_eq!(
            InnerTubeMusicApi::high_resolution_artwork(
                "https://lh3.googleusercontent.com/xyz=w544-h544-p-k-no-nu"
            ),
            "https://lh3.googleusercontent.com/xyz=w544-h544-p-k-no-nu"
        );
    }

    #[test]
    fn parse_timed_lyrics_payload_sorts_and_computes_duration() {
        let payload = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [{
                        "elementRenderer": {
                            "newElement": {
                                "type": {
                                    "componentType": {
                                        "model": {
                                            "timedLyricsModel": {
                                                "lyricsData": {
                                                    "timedLyricsData": [
                                                        {
                                                            "lyricLine": "  Second phrase  ",
                                                            "cueRange": {
                                                                "startTimeMilliseconds": "5200",
                                                                "endTimeMilliseconds": "8100"
                                                            }
                                                        },
                                                        {
                                                            "lyricLine": "",
                                                            "cueRange": {
                                                                "startTimeMilliseconds": "4500",
                                                                "endTimeMilliseconds": "5000"
                                                            }
                                                        },
                                                        {
                                                            "lyricLine": "First phrase",
                                                            "cueRange": {
                                                                "startTimeMilliseconds": 1000,
                                                                "endTimeMilliseconds": 4000
                                                            }
                                                        },
                                                        {
                                                            "lyricLine": "Ignored negative",
                                                            "cueRange": {
                                                                "startTimeMilliseconds": "-100",
                                                                "endTimeMilliseconds": "500"
                                                            }
                                                        }
                                                    ]
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }]
                }
            }
        });
        let entries = parse_timed_lyrics_payload(&payload);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].line, "First phrase");
        assert_eq!(entries[0].start_ms, 1000);
        assert_eq!(entries[0].duration_ms, 3000);
        assert_eq!(entries[1].line, "Second phrase");
        assert_eq!(entries[1].start_ms, 5200);
        assert_eq!(entries[1].duration_ms, 2900);
    }

    #[test]
    fn parse_description_shelf_lyrics_reads_plain_fallback() {
        let payload = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [{
                        "musicDescriptionShelfRenderer": {
                            "description": {
                                "runs": [
                                    { "text": "Line A\n" },
                                    { "text": "Line B" }
                                ]
                            }
                        }
                    }]
                }
            }
        });
        assert!(parse_timed_lyrics_payload(&payload).is_empty());
        assert_eq!(
            parse_description_shelf_lyrics(&payload).as_deref(),
            Some("Line A\nLine B")
        );
    }

    #[test]
    fn parse_youtube_search_videos_extracts_views_badges_and_duration() {
        let payload = json!({
            "contents": {
                "twoColumnSearchResultsRenderer": {
                    "primaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "itemSectionRenderer": {
                                    "contents": [{
                                        "videoRenderer": {
                                            "videoId": "LWna8JKjfiQ",
                                            "title": { "runs": [{ "text": "Aaj Phir Full Video Song | Hate Story 2 | Arijit Singh" }] },
                                            "ownerText": { "runs": [{ "text": "T-Series" }] },
                                            "lengthText": { "simpleText": "4:17" },
                                            "viewCountText": { "simpleText": "275,328,053 views" },
                                            "ownerBadges": [{
                                                "metadataBadgeRenderer": { "style": "BADGE_STYLE_TYPE_VERIFIED" }
                                            }]
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });
        let items = InnerTubeMusicApi::parse_youtube_search_videos(&payload, 10);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].track.video_id, "LWna8JKjfiQ");
        assert_eq!(items[0].track.artist, "T-Series");
        assert_eq!(items[0].track.duration_seconds, 257);
        assert_eq!(items[0].view_count, 275_328_053);
        assert!(items[0].verified);
    }

    #[test]
    fn score_music_video_prefers_verified_full_mv_over_channel_8d_and_short_cuts() {
        let raw_title = "AAJ PHIR";
        let q_title = "AAJ PHIR";
        let artist = "ARIJIT SINGH";
        let title_tokens = InnerTubeMusicApi::tokens(q_title);
        let artist_tokens = InnerTubeMusicApi::tokens(artist);
        let norm_title = InnerTubeMusicApi::normalize(q_title);

        let fake_8d = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "68LNCRQWtR0".to_string(),
                title: "Aaj Phir Tumpe Pyaar Aaya Hai | Arijit Singh | Hate Story 2".to_string(),
                artist: "K.S 8d Audio".to_string(),
                duration_seconds: 256,
                ..Default::default()
            },
            view_count: 335,
            verified: false,
            from_ytm: true,
            rank: 5,
            is_omv: false,
            meta_hint: String::new(),
        };
        let short_cut = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "RalvLaiSZa0".to_string(),
                title: "Aaj Phir Video Song | Hate Story 2 | Arijit Singh".to_string(),
                artist: "T-Series".to_string(),
                duration_seconds: 180,
                ..Default::default()
            },
            view_count: 201_177_983,
            verified: true,
            from_ytm: false,
            rank: 1,
            is_omv: true,
            meta_hint: String::new(),
        };
        let official_full = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "LWna8JKjfiQ".to_string(),
                title: "Aaj Phir Full Video Song | Hate Story 2 | Arijit Singh".to_string(),
                artist: "T-Series".to_string(),
                duration_seconds: 257,
                ..Default::default()
            },
            view_count: 275_328_053,
            verified: true,
            from_ytm: false,
            rank: 0,
            is_omv: true,
            meta_hint: String::new(),
        };

        let s_8d = InnerTubeMusicApi::score_music_video_candidate(
            &fake_8d,
            raw_title,
            q_title,
            artist,
            &title_tokens,
            &artist_tokens,
            &norm_title,
            true,
            261,
        )
        .unwrap();
        let s_short = InnerTubeMusicApi::score_music_video_candidate(
            &short_cut,
            raw_title,
            q_title,
            artist,
            &title_tokens,
            &artist_tokens,
            &norm_title,
            true,
            261,
        )
        .unwrap();
        let s_official = InnerTubeMusicApi::score_music_video_candidate(
            &official_full,
            raw_title,
            q_title,
            artist,
            &title_tokens,
            &artist_tokens,
            &norm_title,
            true,
            261,
        )
        .unwrap();

        assert!(s_8d < 0, "channel 8d spam must score negative, got {s_8d}");
        assert!(
            s_official > s_short,
            "full official ({s_official}) must beat short cut ({s_short})"
        );
        assert!(s_official > s_8d);
    }

    #[test]
    fn score_music_video_keeps_label_omv_without_artist_in_title_and_beats_lyrics_uploads() {
        // Simulates WEB_REMIX stripped metadata or actor-only Bollywood label uploads where
        // the singer/composer lives in keywords/description (`meta_hint`) or label OMV alone.
        let t_aaj = InnerTubeMusicApi::tokens("AAJ PHIR");
        let a_aaj = InnerTubeMusicApi::tokens("ARIJIT SINGH");
        let n_aaj = InnerTubeMusicApi::normalize("AAJ PHIR");

        let ytm_stripped_omv = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "LWna8JKjfiQ".to_string(),
                title: "Aaj Phir (From \"Hate Story 2\")".to_string(),
                artist: "T-Series".to_string(),
                duration_seconds: 257,
                ..Default::default()
            },
            view_count: 275_331_450,
            verified: true,
            from_ytm: false,
            rank: 0,
            is_omv: true,
            meta_hint: String::new(),
        };
        let fan_lyrics = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "oosS1BkcO7w".to_string(),
                title: "Aaj Phir (LYRICS) - Arijit Singh, Samira Koppikar".to_string(),
                artist: "Superhit Music".to_string(),
                duration_seconds: 262,
                ..Default::default()
            },
            view_count: 5_695_962,
            verified: true,
            from_ytm: false,
            rank: 2,
            is_omv: false,
            meta_hint: String::new(),
        };
        let label_lyrical = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "43-iAj5PMNo".to_string(),
                title: "Lyrical: Aaj Phir Full Song with Lyrics | Hate Story 2 | Arijit Singh"
                    .to_string(),
                artist: "T-Series".to_string(),
                duration_seconds: 277,
                ..Default::default()
            },
            view_count: 16_522_126,
            verified: true,
            from_ytm: false,
            rank: 5,
            is_omv: false,
            meta_hint: String::new(),
        };

        let s_omv = InnerTubeMusicApi::score_music_video_candidate(
            &ytm_stripped_omv,
            "AAJ PHIR",
            "AAJ PHIR",
            "ARIJIT SINGH, ",
            &t_aaj,
            &a_aaj,
            &n_aaj,
            true,
            261,
        )
        .expect("verified label OMV must not be dropped when artist is omitted in title");
        let s_lyrics = InnerTubeMusicApi::score_music_video_candidate(
            &fan_lyrics,
            "AAJ PHIR",
            "AAJ PHIR",
            "ARIJIT SINGH, ",
            &t_aaj,
            &a_aaj,
            &n_aaj,
            true,
            261,
        )
        .unwrap();
        let s_label_lyrical = InnerTubeMusicApi::score_music_video_candidate(
            &label_lyrical,
            "AAJ PHIR",
            "AAJ PHIR",
            "ARIJIT SINGH, ",
            &t_aaj,
            &a_aaj,
            &n_aaj,
            true,
            261,
        )
        .unwrap();
        assert!(
            s_omv > s_lyrics,
            "label OMV ({s_omv}) must beat fan lyrics ({s_lyrics})"
        );
        assert!(
            s_omv > s_label_lyrical,
            "label OMV ({s_omv}) must beat lyrical video ({s_label_lyrical})"
        );

        // Badtameez Dil: WEB title credits PRITAM and "Full Song HD" over T-Series, plus keywords.
        let t_bd = InnerTubeMusicApi::tokens("Badtameez Dil");
        let a_bd = InnerTubeMusicApi::tokens("Pritam Benny Dayal");
        let n_bd = InnerTubeMusicApi::normalize("Badtameez Dil");
        let badtameez_official = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "II2EO3Nw4m0".to_string(),
                title: "Badtameez Dil Full Song HD Yeh Jawaani Hai Deewani | PRITAM | Ranbir Kapoor, Deepika Padukone".to_string(),
                artist: "T-Series".to_string(),
                duration_seconds: 271,
                ..Default::default()
            },
            view_count: 571_221_451,
            verified: true,
            from_ytm: false,
            rank: 0,
            is_omv: true,
            meta_hint: "Singer: Benny Dayal Music: Pritam".to_string(),
        };
        let badtameez_lyrics = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "B9CGEsexO24".to_string(),
                title: "Badtameez Dil Lyrics - Yeh Jawaani Hai Deewani | Pritam, Benny Dayal"
                    .to_string(),
                artist: "Vibe Bird".to_string(),
                duration_seconds: 253,
                ..Default::default()
            },
            view_count: 1_979_086,
            verified: false,
            from_ytm: false,
            rank: 5,
            is_omv: false,
            meta_hint: String::new(),
        };
        let s_bd_official = InnerTubeMusicApi::score_music_video_candidate(
            &badtameez_official,
            "Badtameez Dil",
            "Badtameez Dil",
            "Pritam, Benny Dayal",
            &t_bd,
            &a_bd,
            &n_bd,
            true,
            253,
        )
        .unwrap();
        let s_bd_lyrics = InnerTubeMusicApi::score_music_video_candidate(
            &badtameez_lyrics,
            "Badtameez Dil",
            "Badtameez Dil",
            "Pritam, Benny Dayal",
            &t_bd,
            &a_bd,
            &n_bd,
            true,
            253,
        )
        .unwrap();
        assert!(
            s_bd_official > s_bd_lyrics,
            "Badtameez official ({s_bd_official}) must beat lyrics ({s_bd_lyrics})"
        );

        // Ambiguous 1-word title with mismatched artist must still be rejected.
        let t_hello = InnerTubeMusicApi::tokens("Hello");
        let a_adele = InnerTubeMusicApi::tokens("Adele");
        let n_hello = InnerTubeMusicApi::normalize("Hello");
        let wrong_artist_hello = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "other123".to_string(),
                title: "Hello (Official Music Video)".to_string(),
                artist: "Lionel Richie".to_string(),
                duration_seconds: 295,
                ..Default::default()
            },
            view_count: 100_000_000,
            verified: true,
            from_ytm: false,
            rank: 0,
            is_omv: true,
            meta_hint: String::new(),
        };
        assert!(
            InnerTubeMusicApi::score_music_video_candidate(
                &wrong_artist_hello,
                "Hello",
                "Hello",
                "Adele",
                &t_hello,
                &a_adele,
                &n_hello,
                true,
                295,
            )
            .is_none(),
            "single-word title from another artist must still be rejected"
        );

        // Regression: "LYRICS" / "Audio" must trigger penalties even though they are in MATCH_NOISE_WORDS.
        assert!(
            s_lyrics < 60,
            "bare LYRICS upload must be penalized below MV threshold, got {s_lyrics}"
        );
        assert!(
            s_bd_lyrics < 60,
            "Lyrics upload must be penalized below MV threshold, got {s_bd_lyrics}"
        );

        // Regression: unrelated 14-view YTM upload containing a 1-word title in a lyric line must score < 60.
        let t_dua = InnerTubeMusicApi::tokens("Dua");
        let a_dhvani = InnerTubeMusicApi::tokens("Dhvani Bhanushali");
        let n_dua = InnerTubeMusicApi::normalize("Dua");
        let dua_spam = MusicVideoCandidate {
            track: YouTubeMusicTrack {
                video_id: "XAtblTnrK1Q".to_string(),
                title: "Vaaste jaa bhi du me dua na bhi du//Dhvani Bhanushali,//".to_string(),
                artist: "STAR WAR".to_string(),
                duration_seconds: 198,
                ..Default::default()
            },
            view_count: 14,
            verified: false,
            from_ytm: true,
            rank: 1,
            is_omv: false,
            meta_hint: String::new(),
        };
        let s_dua = InnerTubeMusicApi::score_music_video_candidate(
            &dua_spam,
            "Dua",
            "Dua",
            "Dhvani Bhanushali",
            &t_dua,
            &a_dhvani,
            &n_dua,
            true,
            177,
        )
        .unwrap_or(-999);
        assert!(
            s_dua < 60,
            "14-view wrong-song spam must not pass MV score floor, got {s_dua}"
        );

        // Regression: mv_query_title strips soundtrack/feat/edition suffixes for MV lookup.
        assert_eq!(
            InnerTubeMusicApi::mv_query_title("KALYANI (with Shreya Ghoshal) - Remix", "ARJN, KDS"),
            "KALYANI"
        );
        assert_eq!(
            InnerTubeMusicApi::mv_query_title("Afghan Jalebi (Multilingual Version)", "Pritam"),
            "Afghan Jalebi"
        );
        assert_eq!(
            InnerTubeMusicApi::mv_query_title(
                "Vaari Jaavan (From \"Dhurandhar The Revenge\") (feat. Reble)",
                "Shashwat Sachdev"
            ),
            "Vaari Jaavan"
        );
    }
}

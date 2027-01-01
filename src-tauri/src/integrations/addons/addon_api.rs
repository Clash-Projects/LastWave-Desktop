//! Personal addon source (LastWave addon protocol).
//!
//! Mirrors `LastWave Desktop`'s `lib/features/addons/addon_api.dart`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use chrono::{Duration as ChronoDuration, Utc};
use hmac::{Hmac, Mac};
use regex::Regex;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::watch;
use url::Url;

use crate::audio::playback_service::{LosslessResolveError, LosslessSourceBackend};
use crate::models::app_env::AppEnv;
use crate::models::match_vocab::MatchVocab;
use crate::models::stream_models::{AudioQualityTiers, ResolvedStream, ResolvedStreamCache};
use crate::storage::prefs::Prefs;
use crate::storage::trace_crumb::TraceCrumb;

use super::dash_assembler::layout_dir;
use super::hybrid_cenc::HybridPlan;
use super::local_media_server::LocalMediaServer;

type HmacSha256 = Hmac<Sha256>;
type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const MISS_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_MISSES: usize = 64;
const MANIFEST_TTL: Duration = Duration::from_secs(10 * 60);
const MINT_TIMEOUT: Duration = Duration::from_secs(4);
const MINT_BUDGET: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAddonUrl {
    pub root: String,
    pub token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub resources: Vec<String>,
}

impl AddonManifest {
    pub fn from_json(val: &serde_json::Value) -> Self {
        let obj = val.as_object();
        let resources = obj
            .and_then(|o| o.get("resources"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            id: obj
                .and_then(|o| o.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            name: obj
                .and_then(|o| o.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            version: obj
                .and_then(|o| o.get("version"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            resources,
        }
    }

    pub fn is_usable(&self) -> bool {
        if self.id.is_empty() || self.name.is_empty() {
            return false;
        }
        let lower: HashSet<String> = self.resources.iter().map(|r| r.to_lowercase()).collect();
        lower.contains("search") && lower.contains("stream")
    }
}

#[derive(Debug, Clone, Default)]
pub struct AddonTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_seconds: i64,
    pub format: String,
    pub audio_quality: String,
    pub atmos: bool,
    pub audio_mode: String,
    pub audio_modes: Vec<String>,
    pub quality: String,
    pub explicit: Option<bool>,
}

impl AddonTrack {
    pub fn from_json(val: &serde_json::Value) -> Self {
        let obj = val.as_object();
        let str_field = |k: &str| -> String {
            obj.and_then(|o| o.get(k))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let duration_seconds = obj
            .and_then(|o| o.get("duration"))
            .map(|v| {
                if let Some(n) = v.as_i64() {
                    n
                } else if let Some(f) = v.as_f64() {
                    f as i64
                } else if let Some(s) = v.as_str() {
                    s.parse::<f64>().unwrap_or(0.0) as i64
                } else {
                    0
                }
            })
            .unwrap_or(0);
        let audio_modes = obj
            .and_then(|o| o.get("audioModes"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let quality = str_field("quality");
        let audio_quality = {
            let aq = str_field("audioQuality");
            if !aq.is_empty() {
                aq
            } else {
                let aqs = str_field("audio_quality");
                if !aqs.is_empty() {
                    aqs
                } else {
                    quality.clone()
                }
            }
        };
        let explicit = obj
            .and_then(|o| o.get("explicit").or_else(|| o.get("isExplicit")))
            .and_then(|v| v.as_bool())
            .or_else(|| match str_field("contentRating").trim().to_lowercase().as_str() {
                "explicit" => Some(true),
                "clean" => Some(false),
                _ => None,
            });
        Self {
            id: obj
                .and_then(|o| o.get("id"))
                .and_then(|id| match id {
                    serde_json::Value::String(id) => Some(id.clone()),
                    serde_json::Value::Number(id) => id.as_u64().map(|id| id.to_string()),
                    _ => None,
                })
                .unwrap_or_default(),
            title: str_field("title"),
            artist: str_field("artist"),
            album: str_field("album"),
            duration_seconds,
            format: str_field("format"),
            audio_quality,
            atmos: obj
                .and_then(|o| o.get("atmos"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            audio_mode: str_field("audioMode"),
            audio_modes,
            quality,
            explicit,
        }
    }

    pub fn is_dolby_atmos(&self) -> bool {
        if self.atmos {
            return true;
        }
        let mode_up = self.audio_mode.to_uppercase();
        if mode_up.contains("ATMOS") || mode_up.contains("DOLBY") {
            return true;
        }
        if self.audio_modes.iter().any(|m| {
            let u = m.to_uppercase();
            u.contains("ATMOS") || u.contains("DOLBY")
        }) {
            return true;
        }
        let combined = format!(
            "{} {} {} {} {}",
            self.audio_quality,
            self.quality,
            self.format,
            self.audio_mode,
            self.audio_modes.join(" ")
        );
        ATMOS_FIELD_RE.is_match(&combined)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonQuota {
    pub limit: i64,
    pub used: i64,
    pub remaining: i64,
}

impl Default for AddonQuota {
    fn default() -> Self {
        Self {
            limit: 500,
            used: 0,
            remaining: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AddonQuotaError {
    pub retry_after_seconds: i64,
    pub remaining: i64,
    pub message: String,
}

impl AddonQuotaError {
    fn from_parts(headers: &HeaderMap, body: &str) -> Self {
        let header_i64 = |name: &str| -> Option<i64> {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<i64>().ok())
        };
        let retry_after_seconds = header_i64("retry-after").unwrap_or(0);
        let remaining = header_i64("x-quota-remaining").unwrap_or(0);
        let mut message = "Daily addon quota reached — resets at UTC midnight.".to_string();
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
            if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
                if !err.is_empty() {
                    message = err.to_string();
                }
            }
        }
        Self {
            retry_after_seconds,
            remaining,
            message,
        }
    }
}

// -- Compiled regexes ---------------------------------------------------------

static TOKEN_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(https?://[^/?#]+)/a/([^/?#]+)").expect("token path regex"));
static MALFORMED_A_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(https?://[^/?#]+)/a(/.*)?$").expect("malformed /a regex"));
static HEX_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]{16,}$").expect("hex token regex"));
static ROOT_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/a/([^/?#]+)$").expect("root token regex"));
static MANIFEST_SUFFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)/manifest(\.json)?$").expect("manifest suffix regex"));
static DEEPER_SUFFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)/(stream|search)(/.*)?$").expect("deeper suffix regex"));
static ATMOS_FIELD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)atmos|dolby|eac3[_-]?joc|ec-?3").expect("atmos field regex"));
static APOSTROPHE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"['’`]").expect("apostrophe regex"));
static DOLLAR_DIGIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$(\d)").expect("dollar digit regex"));
static NON_ALNUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M}]+").expect("non-alnum regex"));
static MULTI_WS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("multi ws regex"));
static FEAT_CLAUSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\(\[]\s*(?:feat(?:uring)?|ft|with)\.?\s+[^\)\]]*[\)\]]")
        .expect("feat clause regex")
});
static FEAT_LEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:feat(?:uring)?|ft|with)\.?\s+").expect("feat lead regex")
});
static TRAILING_FEAT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat(?:uring)?|ft)\.?\s+.+$").expect("trailing feat"));
static TRAILING_FEAT_LEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s+(?:feat(?:uring)?|ft)\.?\s+").expect("trailing feat lead")
});
static VERSION_CLAUSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\(\[][^\)\]]*(?:live|unplugged|remix(?:es|ed)?|rmx|rework|refix|bootleg|acoustic|demo|edit|remaster(?:ed)?|mono|stereo|explicit|clean|slowed|reverb|spee?d up|nightcore|lo[\s-]?fi|instrumental|karaoke|mashup|medley|8d)[^\)\]]*[\)\]]")
        .expect("version clause regex")
});
static TRAILING_VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:-\s+)?(?:explicit|clean|single version|single|radio edit|club mix|dub mix|extended mix|radio|edit|live|unplugged|acoustic|demo|remaster(?:ed)?(?: \d{4})?|mono|stereo|slowed|reverb|spee?d up|nightcore|lo[\s-]?fi|remix(?:es|ed)?|rmx|instrumental|karaoke|mashup)\s*$")
        .expect("trailing version regex")
});
static EXPLICIT_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bexplicit(?:\s+version)?\b").expect("explicit tag regex")
});
static CLEAN_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\(\[]\s*clean(?:\s+version)?\s*[\)\]]|\s*[-–—]\s*clean(?:\s+version)?\s*$")
        .expect("clean tag regex")
});
static FROM_CLAUSE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:[\(\[]\s*(?:music |songs |original motion picture soundtrack |original soundtrack )?from\b[^\)\]]*[\)\]]|\s+-\s+from\b.*$)"#)
        .expect("from clause regex")
});
static FROM_LEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:music|songs|original motion picture soundtrack|original soundtrack)?\s*from\s+")
        .expect("from lead regex")
});
static TITLE_HALF_SEP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*[-–—:|]+\s*").expect("title half sep regex"));
static LETTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{L}").expect("unicode letter regex"));
static LATIN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z]").expect("latin regex"));
static BRACKET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\(\[]([^\)\]]*)[\)\]]").expect("bracket regex"));
static DASH_TAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*[-–—:|]+\s*([^\-–—:|]+)$").expect("dash tail regex"));
static PRIMARY_FEAT_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+[(\[]?(?:feat\.?|ft\.?|featuring)\b").expect("primary feat split regex")
});
static COMMA_AND_THE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i),\s*(?:the|and)\b").expect("comma the/and regex"));
static COMMA_AMP_SPLIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*[,&]\s*").expect("comma/amp split regex"));
static CREDIT_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*(?:,|&|\band\b|\bx\b|\bfeat\.?|\bft\.?|\bfeaturing\b|\bwith\b)\s*")
        .expect("credit split regex")
});

static VARIANT_PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        (
            "instrumental",
            Regex::new(
                r"\binstrumentals?\b|\boff[\s-]?vocals?\b|\bminus[\s-]?(?:one|1)\b|\b(?:no|without)\s+(?:vocals?|lyrics|singing)\b|\bbgm\b|\bbackground\s+(?:music|score)\b|\btype\s+beat\b",
            )
            .expect("instrumental regex"),
        ),
        ("karaoke", Regex::new(r"\bkaraoke\b").expect("karaoke")),
        (
            "acapella",
            Regex::new(r"\ba\s*capp?ella\b|\bvocals?\s+only\b").expect("acapella"),
        ),
        (
            "backing",
            Regex::new(r"\bbacking(?:\s+track)?\b|\bstems?\b").expect("backing"),
        ),
        (
            "music-box",
            Regex::new(r"\bmusic\s+box\b|\blullab(?:y|ies)\b|\b8[\s-]?bit\b|\bringtone\b")
                .expect("music-box"),
        ),
        ("8d", Regex::new(r"\b8d(?:\s+audio)?\b").expect("8d")),
        (
            "solo-instrument",
            Regex::new(
                r"\b(?:piano|guitar|violin|cello|saxophone|sax)\s+(?:version|cover|instrumental|solo)\b|\bsolo\s+(?:piano|guitar|violin|cello)\b",
            )
            .expect("solo-instrument"),
        ),
        (
            "orchestral",
            Regex::new(r"\borchestral\b|\bsymphonic\b").expect("orchestral"),
        ),
        ("tribute", Regex::new(r"\btribute\b").expect("tribute")),
        ("cover", Regex::new(r"\bcover\b").expect("cover")),
        ("slowed", Regex::new(r"\bslowed\b").expect("slowed")),
        ("reverb", Regex::new(r"\breverb\b").expect("reverb")),
        ("sped-up", Regex::new(r"\bspee?d\s+up\b").expect("sped-up")),
        ("nightcore", Regex::new(r"\bnightcore\b").expect("nightcore")),
        (
            "remix",
            Regex::new(
                r"\bremix(?:es|ed)?\b|\brmx\b|\brefix\b|\brework\b|\bbootleg\b|\bflip\b|\bmegamix\b|\bclub\s+mix\b|\bdub\s+mix\b|\bextended\s+mix\b|\bvip\s+mix\b",
            )
            .expect("remix"),
        ),
        (
            "live",
            Regex::new(r"\blive\b|\bunplugged\b").expect("live"),
        ),
        (
            "acoustic",
            Regex::new(r"\bacoustic\b|\bunplugged\b").expect("acoustic"),
        ),
        ("lofi", Regex::new(r"\blo[\s-]?fi\b").expect("lofi")),
        ("mashup", Regex::new(r"\bmashup\b|\bmedley\b").expect("mashup")),
        (
            "chopped",
            Regex::new(r"\bchopped\b|\bscrewed\b").expect("chopped"),
        ),
        (
            "alternate-edit",
            Regex::new(r"\bradio\s+edit\b|\bclub\s+mix\b|\bdub\s+mix\b|\bmegamix\b|\bextended\s+mix\b").expect("alternate-edit"),
        ),
    ]
});

const ALBUM_SAFE_VARIANT_TAGS: &[&str] = &["cover"];
const ALBUM_NEUTRAL_VERSION_WORDS: &[&str] = &[
    "part",
    "pt",
    "chapter",
    "atmos",
    "dolby",
    "spatial",
    "version",
    "reprise",
    "deluxe",
    "bonus",
    "edition",
    "anniversary",
    "remaster",
    "remastered",
    "original",
    "explicit",
    "clean",
    "mono",
    "stereo",
];
const CREDIT_STOP: &[&str] = &["the", "and", "feat", "ft", "featuring", "with", "x", "&"];

// -- State & Backend ----------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedStreamEntry {
    media_cache_name: String,
    ext: String,
    mime_type: String,
    bitrate_kbps: i32,
    audio_codec: String,
    stream_cache_key: String,
    is_lossless: bool,
    bit_depth: i32,
    sampling_rate_khz: f64,
}

fn stream_index_path() -> std::path::PathBuf {
    layout_dir().join("stream_index.json")
}

fn load_disk_index() -> HashMap<String, PersistedStreamEntry> {
    let path = stream_index_path();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn spawn_save_disk_index(snapshot: HashMap<String, PersistedStreamEntry>) {
    tokio::spawn(async move {
        let path = stream_index_path();
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if let Ok(json) = serde_json::to_string(&snapshot) {
            let tmp = path.with_extension("json.tmp");
            if tokio::fs::write(&tmp, json).await.is_ok() {
                let _ = tokio::fs::rename(&tmp, &path).await;
            }
        }
    });
}

struct AddonState {
    stream_cache: ResolvedStreamCache,
    misses: HashMap<String, Instant>,
    miss_order: VecDeque<String>,
    inflight: HashMap<String, watch::Receiver<Option<Result<Option<ResolvedStream>, LosslessResolveError>>>>,
    manifests: HashMap<String, (AddonManifest, Instant)>,
    quota_by_base: HashMap<String, AddonQuota>,
    /// Tracks `cache_name` entries minted per `addon:v4:{title}|{artist}|` prefix
    /// so `invalidate_stream` can also evict loopback/disk assemblies.
    media_keys_by_prefix: HashMap<String, Vec<String>>,
    disk_index: HashMap<String, PersistedStreamEntry>,
    disk_index_loaded: bool,
}

impl Default for AddonState {
    fn default() -> Self {
        Self {
            stream_cache: ResolvedStreamCache::new(16),
            misses: HashMap::new(),
            miss_order: VecDeque::new(),
            inflight: HashMap::new(),
            manifests: HashMap::new(),
            quota_by_base: HashMap::new(),
            media_keys_by_prefix: HashMap::new(),
            disk_index: HashMap::new(),
            disk_index_loaded: false,
        }
    }
}

impl AddonState {
    fn ensure_disk_index_loaded(&mut self) {
        if !self.disk_index_loaded {
            self.disk_index = load_disk_index();
            self.disk_index_loaded = true;
        }
    }
}

pub struct AddonApi {
    http: reqwest::Client,
    prefs: Arc<Prefs>,
    state: Mutex<AddonState>,
}

impl AddonApi {
    pub fn new(http: reqwest::Client, prefs: Arc<Prefs>) -> Self {
        Self {
            http,
            prefs,
            state: Mutex::new(AddonState::default()),
        }
    }

    pub fn active_bases(&self) -> Vec<String> {
        self.prefs
            .active_addon_urls()
            .into_iter()
            .filter_map(|u| Self::parse_addon_url(&u).map(|p| p.root))
            .collect()
    }

    pub fn configured_bases(&self) -> Vec<String> {
        self.prefs
            .addon_urls()
            .into_iter()
            .filter_map(|u| Self::parse_addon_url(&u).map(|p| p.root))
            .collect()
    }

    pub fn quota_snapshot(&self) -> HashMap<String, AddonQuota> {
        self.state
            .lock()
            .map(|s| s.quota_by_base.clone())
            .unwrap_or_default()
    }

    // -- URL parsing ----------------------------------------------------------

    pub fn parse_addon_url(raw: &str) -> Option<ParsedAddonUrl> {
        let mut v = raw.trim().to_string();
        if v.is_empty() {
            return None;
        }
        let parsed = Url::parse(&v).ok()?;
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        if parsed.host_str().unwrap_or("").is_empty() {
            return None;
        }

        while v.ends_with('/') {
            v.pop();
        }
        v = MANIFEST_SUFFIX_RE.replace(&v, "").into_owned();

        if let Some(caps) = TOKEN_PATH_RE.captures(&v) {
            let base = &caps[1];
            let token = &caps[2];
            if !HEX_TOKEN_RE.is_match(token) {
                return None;
            }
            return Some(ParsedAddonUrl {
                root: format!("{base}/a/{token}/"),
                token: token.to_string(),
            });
        }

        if MALFORMED_A_RE.is_match(&v) {
            return None;
        }

        let mut clean_path = parsed.path().trim_end_matches('/').to_string();
        clean_path = MANIFEST_SUFFIX_RE.replace(&clean_path, "").into_owned();
        clean_path = DEEPER_SUFFIX_RE.replace(&clean_path, "").into_owned();

        let host = parsed.host_str()?;
        let origin = match parsed.port() {
            Some(port) => format!("{scheme}://{host}:{port}"),
            None => format!("{scheme}://{host}"),
        };
        let root = if clean_path.is_empty() || clean_path == "/" {
            format!("{origin}/")
        } else {
            format!("{origin}{clean_path}/")
        };

        Some(ParsedAddonUrl {
            root,
            token: String::new(),
        })
    }

    pub fn token_of_root(root: &str) -> String {
        let trimmed = root.trim().trim_end_matches('/');
        ROOT_TOKEN_RE
            .captures(trimmed)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default()
    }

    // -- Request signing (one-way lock) ---------------------------------------

    pub fn sign_for(
        secret: &str,
        method: &str,
        path: &str,
        token: &str,
        ts: &str,
    ) -> HashMap<String, String> {
        let payload = format!("{ts}\n{}\n{path}\n{token}", method.to_uppercase());
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
        mac.update(payload.as_bytes());
        let sign = hex::encode(mac.finalize().into_bytes());

        let mut map = HashMap::new();
        map.insert("X-LW-TS".to_string(), ts.to_string());
        map.insert("X-LW-Sign".to_string(), sign);
        map.insert("X-LW-Intent".to_string(), "stream".to_string());
        map.insert("User-Agent".to_string(), "LastWave-Player/1.0".to_string());
        map
    }

    fn sign_headers(&self, method: &str, root: &str, path: &str) -> HashMap<String, String> {
        let secret = AppEnv::addon_client_secret();
        let token = Self::token_of_root(root);
        if secret.is_empty() || token.is_empty() {
            let mut map = HashMap::new();
            map.insert("User-Agent".to_string(), "LastWave-Player/1.0".to_string());
            return map;
        }
        let ts = Utc::now().timestamp().to_string();
        Self::sign_for(&secret, method, path, &token, &ts)
    }

    fn apply_headers(
        mut req: reqwest::RequestBuilder,
        headers: &HashMap<String, String>,
    ) -> reqwest::RequestBuilder {
        for (k, v) in headers {
            req = req.header(k, v);
        }
        req
    }

    // -- Manifest -------------------------------------------------------------

    pub async fn manifest_for(&self, root: &str) -> Result<AddonManifest, String> {
        let root = Self::parse_addon_url(root)
            .map(|p| p.root)
            .unwrap_or_else(|| root.to_string());
        if let Ok(guard) = self.state.lock() {
            if let Some((manifest, at)) = guard.manifests.get(&root) {
                if at.elapsed() < MANIFEST_TTL {
                    return Ok(manifest.clone());
                }
            }
        }
        let parsed = Url::parse(&root).map_err(|e| e.to_string())?;
        let path = format!("{}manifest.json", parsed.path());
        let url = format!("{root}manifest.json");
        let headers = self.sign_headers("GET", &root, &path);
        let resp = Self::apply_headers(self.http.get(&url), &headers)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let json: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let manifest = AddonManifest::from_json(&json);
        if !manifest.is_usable() {
            return Err("Not a usable addon (manifest)".to_string());
        }
        if let Ok(mut guard) = self.state.lock() {
            guard
                .manifests
                .insert(root, (manifest.clone(), Instant::now()));
        }
        Ok(manifest)
    }

    // -- Search ---------------------------------------------------------------

    async fn search_tracks(
        &self,
        bases: &[String],
        query: &str,
        limit: usize,
        quality: &str,
        atmos: bool,
    ) -> Result<Vec<AddonTrack>, AddonQuotaError> {
        let atmos_str = if atmos { "auto" } else { "none" };
        for root in bases {
            let Ok(parsed) = Url::parse(root) else {
                continue;
            };
            let path = format!("{}search", parsed.path());
            let url = format!("{root}search");
            let headers = self.sign_headers("GET", root, &path);
            let resp = match Self::apply_headers(self.http.get(&url), &headers)
                .query(&[
                    ("q", query),
                    ("quality", quality),
                    ("atmos", atmos_str),
                ])
                .timeout(Duration::from_secs(12))
                .send()
                .await
            {
                Ok(r) => r,
                Err(_) => continue,
            };
            if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let hdrs = resp.headers().clone();
                let body = resp.text().await.unwrap_or_default();
                return Err(AddonQuotaError::from_parts(&hdrs, &body));
            }
            if !resp.status().is_success() {
                continue;
            }
            let Ok(data) = resp.json::<serde_json::Value>().await else {
                continue;
            };
            let Some(tracks) = data.get("tracks").and_then(|v| v.as_array()) else {
                continue;
            };
            let out: Vec<AddonTrack> = tracks
                .iter()
                .map(AddonTrack::from_json)
                .filter(|t| !t.id.is_empty() && !t.title.is_empty())
                .take(limit)
                .collect();
            if !out.is_empty() {
                return Ok(out);
            }
        }
        Ok(Vec::new())
    }

    // -- Text normalization & matching ----------------------------------------

    pub fn dice(a: &str, b: &str) -> i32 {
        if a == b {
            return 100;
        }
        let ac: Vec<char> = a.chars().collect();
        let bc: Vec<char> = b.chars().collect();
        if ac.len() < 2 || bc.len() < 2 {
            return 0;
        }
        let grams = |chars: &[char]| -> HashSet<(char, char)> {
            chars.windows(2).map(|w| (w[0], w[1])).collect()
        };
        let ga = grams(&ac);
        let gb = grams(&bc);
        if ga.is_empty() || gb.is_empty() {
            return 0;
        }
        let inter = ga.intersection(&gb).count();
        ((200 * inter) / (ga.len() + gb.len())) as i32
    }

    pub fn clean(s: &str) -> String {
        let lower = MatchVocab::fold_latin_diacritics(s);
        let v = APOSTROPHE_RE.replace_all(&lower, "");
        let v = DOLLAR_DIGIT_RE.replace_all(&v, "$1");
        let v = v.replace('$', "s");
        let v = NON_ALNUM_RE.replace_all(&v, " ");
        MULTI_WS_RE.replace_all(&v, " ").trim().to_string()
    }

    fn feat_part(title: &str) -> String {
        if let Some(m) = FEAT_CLAUSE_RE.find(title) {
            let mut inner = m.as_str().trim();
            inner = inner.trim_start_matches(['(', '[']).trim_start();
            inner = inner.trim_end_matches([')', ']']).trim_end();
            let stripped = FEAT_LEAD_RE.replace(inner, "");
            return Self::clean(&stripped);
        }
        if let Some(m) = TRAILING_FEAT_RE.find(title) {
            let stripped = TRAILING_FEAT_LEAD_RE.replace(m.as_str(), "");
            return Self::clean(&stripped);
        }
        String::new()
    }

    fn from_part(title: &str) -> String {
        let Some(m) = FROM_CLAUSE_RE.find(title) else {
            return String::new();
        };
        let mut inner = m.as_str().trim();
        inner = inner.trim_start_matches(['(', '[']).trim_start();
        inner = inner.trim_end_matches([')', ']']).trim_end();
        inner = inner.trim_start_matches('-').trim_start();
        let stripped = FROM_LEAD_RE.replace(inner, "");
        Self::clean(&stripped)
    }

    fn feat_bonus(candidate_title: &str, wanted_title: &str) -> i32 {
        let c = Self::feat_part(candidate_title);
        let w = Self::feat_part(wanted_title);
        if w.is_empty() && c.is_empty() {
            return 2;
        }
        if !w.is_empty() && !c.is_empty() {
            if c == w {
                return 3;
            }
            let ct: HashSet<&str> = c.split(' ').collect();
            let wt: HashSet<&str> = w.split(' ').collect();
            if ct.intersection(&wt).next().is_some() {
                return 1;
            }
            return -3;
        }
        if !w.is_empty() {
            return -2;
        }
        -1
    }

    fn title_forms(title: &str) -> Vec<String> {
        let mut forms = vec![title.to_string()];
        let mut seen: HashSet<String> = HashSet::from([title.to_lowercase()]);
        for half in TITLE_HALF_SEP_RE.split(title) {
            let h = half.trim();
            if h.chars().count() < 2 || !seen.insert(h.to_lowercase()) {
                continue;
            }
            if !LETTER_RE.is_match(h) {
                continue;
            }
            forms.add_if_unique(h.to_string());
        }
        forms
    }

    fn stripped_title(s: &str) -> String {
        let v = FEAT_CLAUSE_RE.replace_all(s, " ");
        let v = VERSION_CLAUSE_RE.replace_all(&v, " ");
        let v = FROM_CLAUSE_RE.replace_all(&v, " ");
        let v = TRAILING_FEAT_RE.replace_all(&v, " ");
        let mut prev = String::new();
        let mut cur = Self::clean(&v);
        while cur != prev {
            prev = cur.clone();
            let replaced = TRAILING_VERSION_RE.replace_all(&cur, " ");
            cur = Self::clean(&replaced);
        }
        cur
    }

    fn title_score(candidate_title: &str, wanted_title: &str) -> (i32, i32, bool) {
        let want_forms = Self::title_forms(wanted_title);
        let composite_request = want_forms.len() > 1;
        let cand_forms = Self::title_forms(candidate_title);

        let half_may_stand_in = |cf: &str| -> bool {
            if composite_request || cf == candidate_title {
                return true;
            }
            cand_forms
                .iter()
                .filter(|h| h.as_str() != candidate_title && h.as_str() != cf)
                .all(|h| !LATIN_RE.is_match(h))
        };

        let want_stripped_forms: Vec<String> =
            want_forms.iter().map(|f| Self::stripped_title(f)).collect();
        let mut raw = 0i32;
        let mut stripped = 0i32;
        let mut exact = false;

        for wf in &want_forms {
            let clean_w = Self::clean(wf);
            for cf in &cand_forms {
                if !half_may_stand_in(cf) {
                    continue;
                }
                let clean_c = Self::clean(cf);
                raw = raw.max(Self::dice(&clean_c, &clean_w));
                let stripped_c = Self::stripped_title(cf);
                for ws in &want_stripped_forms {
                    stripped = stripped
                        .max(Self::dice(&clean_c, ws).max(Self::dice(&stripped_c, ws)));
                    if stripped_c == *ws && !ws.is_empty() {
                        exact = true;
                    }
                }
            }
        }
        (raw, stripped, exact)
    }

    fn distinguishing_tokens(title: &str, artist_tokens: &HashSet<String>) -> HashSet<String> {
        let feat: HashSet<String> = Self::feat_part(title)
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .collect();
        let stripped: HashSet<String> = Self::stripped_title(title)
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .collect();
        let clean_toks: HashSet<String> = Self::clean(title)
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .collect();
        let mut from_toks = HashSet::new();
        for m in FROM_CLAUSE_RE.find_iter(title) {
            for t in Self::clean(m.as_str()).split(' ').filter(|t| !t.is_empty()) {
                from_toks.insert(t.to_string());
            }
        }
        let neutral = MatchVocab::neutral_words();
        let version_words = MatchVocab::version_words();

        let mut out = HashSet::new();
        for t in &feat {
            if !artist_tokens.contains(t) {
                out.insert(t.clone());
            }
        }
        for t in &clean_toks {
            if !stripped.contains(t)
                && !feat.contains(t)
                && !neutral.contains(t.as_str())
                && !from_toks.contains(t)
                && !artist_tokens.contains(t)
            {
                out.insert(t.clone());
            }
            if version_words.contains(t.as_str())
                && !neutral.contains(t.as_str())
                && !artist_tokens.contains(t)
            {
                out.insert(t.clone());
            }
        }
        out
    }

    fn variant_tags_of(raw: &str) -> HashSet<&'static str> {
        let norm = Self::clean(raw);
        if norm.is_empty() {
            return HashSet::new();
        }
        VARIANT_PATTERNS
            .iter()
            .filter(|(_, re)| re.is_match(&norm))
            .map(|(name, _)| *name)
            .collect()
    }

    fn bracket_or_dash_tokens(raw: &str) -> HashSet<String> {
        if raw.trim().is_empty() {
            return HashSet::new();
        }
        let mut segments = Vec::new();
        for caps in BRACKET_RE.captures_iter(raw) {
            if let Some(m) = caps.get(1) {
                segments.push(m.as_str().to_string());
            }
        }
        if let Some(caps) = DASH_TAIL_RE.captures(raw) {
            if let Some(m) = caps.get(1) {
                segments.push(m.as_str().to_string());
            }
        }
        let mut out = HashSet::new();
        for seg in segments {
            for t in Self::clean(&seg).split(' ').filter(|t| !t.is_empty()) {
                out.insert(t.to_string());
            }
        }
        out
    }

    fn explicit_language_tags(raw: &str) -> HashSet<String> {
        let langs = MatchVocab::language_tokens();
        Self::bracket_or_dash_tokens(raw)
            .into_iter()
            .filter(|t| langs.contains(t.as_str()))
            .collect()
    }

    pub fn gate_language(
        candidates: Vec<AddonTrack>,
        all_candidates: Option<&[AddonTrack]>,
        title: &str,
        album: &str,
    ) -> Vec<AddonTrack> {
        let pool = all_candidates.unwrap_or(&candidates);
        if pool.is_empty() {
            return candidates;
        }
        let combined = format!("{title} {album}");
        let want = MatchVocab::languages_of(&combined);
        let want_explicit = Self::explicit_language_tags(&combined);
        let langs_of_cand = |c: &AddonTrack| -> HashSet<String> {
            MatchVocab::languages_of(&format!("{} {}", c.title, c.album))
        };
        let explicit_of_cand = |c: &AddonTrack| -> HashSet<String> {
            MatchVocab::explicit_languages_of(&format!("{} {}", c.title, c.album))
        };

        if !want.is_empty() {
            let matching: Vec<AddonTrack> = candidates
                .iter()
                .filter(|c| langs_of_cand(c).intersection(&want).next().is_some())
                .cloned()
                .collect();
            if !matching.is_empty() {
                return matching;
            }
            if !want_explicit.is_empty() {
                return Vec::new();
            }
            return candidates
                .into_iter()
                .filter(|c| langs_of_cand(c).is_empty() && explicit_of_cand(c).is_empty())
                .collect();
        }

        let clean: Vec<AddonTrack> = candidates
            .iter()
            .filter(|c| langs_of_cand(c).is_empty() && explicit_of_cand(c).is_empty())
            .cloned()
            .collect();
        if !clean.is_empty() {
            return clean;
        }

        let mut distinct_langs = HashSet::new();
        for c in pool {
            distinct_langs.extend(langs_of_cand(c));
        }
        if distinct_langs.len() > 1 {
            return Vec::new();
        }
        let has_explicit_album_lang = pool
            .iter()
            .any(|c| !explicit_of_cand(c).is_empty() || !Self::explicit_language_tags(&format!("{} {}", c.title, c.album)).is_empty());
        if has_explicit_album_lang {
            return Vec::new();
        }
        candidates
    }

    pub fn is_faithful_version(
        candidate_title: &str,
        title: &str,
        artist: &str,
        candidate_album: &str,
        candidate_artist: &str,
        album: &str,
        allow_atmos: bool,
    ) -> bool {
        let artist_tokens: HashSet<String> = Self::clean(artist)
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| t.to_string())
            .collect();
        let album_langs = Self::explicit_language_tags(album);
        let want_forms = Self::title_forms(title);
        let composite_request = want_forms.len() > 1;
        let want_dists: Vec<HashSet<String>> = want_forms
            .into_iter()
            .map(|f| {
                let mut d = Self::distinguishing_tokens(&f, &artist_tokens);
                d.extend(album_langs.iter().cloned());
                d
            })
            .collect();

        let mut want_langs = MatchVocab::languages_of(&format!("{title} {album}"));
        want_langs.extend(MatchVocab::explicit_languages_of(artist));
        let cand_explicit_title_langs = MatchVocab::explicit_languages_of(candidate_title);
        if !cand_explicit_title_langs.is_empty()
            && cand_explicit_title_langs.difference(&want_langs).next().is_some()
        {
            return false;
        }

        let mut want_variants = Self::variant_tags_of(title);
        for v in Self::variant_tags_of(album) {
            if !ALBUM_SAFE_VARIANT_TAGS.contains(&v) {
                want_variants.insert(v);
            }
        }

        let mut cand_variants = Self::variant_tags_of(candidate_title);
        for v in Self::variant_tags_of(candidate_album) {
            if !ALBUM_SAFE_VARIANT_TAGS.contains(&v) {
                cand_variants.insert(v);
            }
        }
        for v in Self::variant_tags_of(candidate_artist) {
            if !ALBUM_SAFE_VARIANT_TAGS.contains(&v) {
                cand_variants.insert(v);
            }
        }
        if cand_variants.difference(&want_variants).next().is_some() {
            return false;
        }

        let version_words = MatchVocab::version_words();
        let neutral_words = MatchVocab::neutral_words();
        let lang_tokens = MatchVocab::language_tokens();
        let cand_album_extra: HashSet<String> = Self::bracket_or_dash_tokens(candidate_album)
            .into_iter()
            .filter(|t| {
                version_words.contains(t.as_str())
                    && !neutral_words.contains(t.as_str())
                    && !lang_tokens.contains(t.as_str())
                    && !ALBUM_NEUTRAL_VERSION_WORDS.contains(&t.as_str())
            })
            .collect();

        let cand_forms = Self::title_forms(candidate_title);
        for cf in &cand_forms {
            // Only let a hyphen/colon half stand in for the whole title when
            // the request is composite or the omitted half is non-Latin (bilingual title);
            // otherwise "Song - Remix" / "Song - Hindi" would bypass variant checks.
            if !composite_request
                && cf.as_str() != candidate_title
                && !cand_forms
                    .iter()
                    .filter(|h| h.as_str() != candidate_title && h.as_str() != cf.as_str())
                    .all(|h| !LATIN_RE.is_match(h))
            {
                continue;
            }
            let mut cd = Self::distinguishing_tokens(cf, &artist_tokens);
            cd.extend(cand_album_extra.iter().cloned());
            for wd in &want_dists {
                let mut diff = cd.difference(wd);
                if allow_atmos {
                    if diff.all(|t| matches!(t.as_str(), "atmos" | "dolby" | "spatial")) {
                        return true;
                    }
                } else if diff.next().is_none() {
                    return true;
                }
            }
        }
        false
    }

    pub fn primary_artist_for_match(artist: &str) -> String {
        let mut s = artist.split(';').next().unwrap_or("").trim();
        if s.is_empty() {
            return String::new();
        }
        if let Some(m) = PRIMARY_FEAT_SPLIT_RE.find(s) {
            s = s[..m.start()].trim();
        }
        if s.is_empty() {
            return String::new();
        }
        if COMMA_AND_THE_RE.is_match(s) && !s.contains(" & ") {
            return s.to_string();
        }
        let lower = s.to_lowercase();
        if lower == "unknown artist" || lower == "various artists" || lower == "unknown" {
            return String::new();
        }
        COMMA_AMP_SPLIT_RE
            .split(s)
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    }

    fn artist_credit_parts(artist: &str) -> Vec<HashSet<String>> {
        // Keep ", The ..." / ", And ..." (e.g. "Tyler, The Creator") intact as a single artist.
        let masked = COMMA_AND_THE_RE.replace_all(artist, |caps: &regex::Captures<'_>| {
            caps[0].replace(',', " ")
        });
        let mut out = Vec::new();
        for seg in masked.split(';').flat_map(|s| s.split(" / ")) {
            for part in CREDIT_SPLIT_RE.split(seg) {
                let toks = Self::credit_tokens_of_text(part);
                if !toks.is_empty() {
                    out.push(toks);
                }
            }
        }
        out
    }

    fn artist_ok(candidate: &str, target: &str) -> bool {
        let ta = Self::credit_tokens_of_text(candidate);
        let tb = Self::credit_tokens_of_text(target);
        if ta.is_empty() || tb.is_empty() {
            return false;
        }
        if ta == tb {
            return true;
        }
        // Only allow subset matching across explicit multi-artist credit boundaries
        // (e.g. "Sia, ZAYN" for "ZAYN"), never inside a single artist name ("Zayn Adam" != "ZAYN").
        let cand_parts = Self::artist_credit_parts(candidate);
        let targ_parts = Self::artist_credit_parts(target);
        cand_parts.len() > 1
            && !targ_parts.is_empty()
            && targ_parts
                .iter()
                .all(|tp| cand_parts.iter().any(|cp| cp == tp))
    }

    fn artist_ok_with_primary(candidate: &str, target: &str) -> bool {
        if Self::artist_ok(candidate, target) {
            return true;
        }
        let primary = Self::primary_artist_for_match(target);
        if !primary.is_empty() && Self::clean(&primary) != Self::clean(target) {
            if Self::artist_ok(candidate, &primary) {
                return true;
            }
        }
        let cand_primary = Self::primary_artist_for_match(candidate);
        if !cand_primary.is_empty() && Self::clean(&cand_primary) != Self::clean(candidate) {
            if Self::artist_ok(&cand_primary, target) {
                return true;
            }
        }
        false
    }

    fn artist_ok_feat_aware(
        c_title: &str,
        c_artist: &str,
        want_title: &str,
        want_artist: &str,
    ) -> bool {
        if Self::artist_ok_with_primary(c_artist, want_artist) {
            return true;
        }
        let c_feat = Self::feat_part(c_title);
        let w_feat = Self::feat_part(want_title);
        let exp_c = if c_feat.is_empty() {
            c_artist.to_string()
        } else {
            format!("{c_artist} {c_feat}")
        };
        let exp_w = if w_feat.is_empty() {
            want_artist.to_string()
        } else {
            format!("{want_artist} {w_feat}")
        };
        if Self::clean(&exp_c) != Self::clean(c_artist)
            || Self::clean(&exp_w) != Self::clean(want_artist)
        {
            if Self::artist_ok_with_primary(&exp_c, &exp_w) {
                return true;
            }
        }
        false
    }

    fn credit_names(artist: &str) -> Vec<HashSet<String>> {
        if artist.contains(';') {
            return Vec::new();
        }
        let mut names = Vec::new();
        for part in CREDIT_SPLIT_RE.split(artist) {
            let toks: HashSet<String> = Self::clean(part)
                .split(' ')
                .filter(|t| !t.is_empty() && !CREDIT_STOP.contains(t))
                .map(|t| t.to_string())
                .collect();
            if !toks.is_empty() {
                names.push(toks);
            }
        }
        if names.len() >= 2 {
            names
        } else {
            Vec::new()
        }
    }

    fn name_covered(name: &HashSet<String>, pool: &HashSet<String>) -> bool {
        let hit = name.iter().filter(|t| pool.contains(*t)).count();
        if name.len() == 1 {
            hit == 1
        } else {
            hit * 2 >= name.len()
        }
    }

    fn candidate_credit_tokens(c: &AddonTrack) -> HashSet<String> {
        let combined = format!("{} {}", Self::clean(&c.artist), Self::feat_part(&c.title));
        combined
            .split(' ')
            .filter(|t| !t.is_empty() && !CREDIT_STOP.contains(t))
            .map(|t| t.to_string())
            .collect()
    }

    fn credit_tokens_of_text(raw: &str) -> HashSet<String> {
        Self::clean(raw)
            .split(' ')
            .filter(|t| !t.is_empty() && !CREDIT_STOP.contains(t))
            .map(|t| t.to_string())
            .collect()
    }

    fn missing_credits(c: &AddonTrack, wanted_title: &str, wanted_artist: &str) -> usize {
        let wanted = Self::credit_names(wanted_artist);
        if wanted.is_empty() {
            return 0;
        }
        let pool = Self::candidate_credit_tokens(c);
        let title_credit = Self::credit_tokens_of_text(&Self::feat_part(wanted_title));
        wanted
            .iter()
            .filter(|n| !Self::name_covered(n, &pool) && !Self::name_covered(n, &title_credit))
            .count()
    }

    fn extra_credits(c: &AddonTrack, wanted_artist: &str) -> usize {
        let cand = Self::credit_names(&c.artist);
        if cand.is_empty() {
            return 0;
        }
        let pool = Self::credit_tokens_of_text(wanted_artist);
        cand.iter()
            .filter(|n| !Self::name_covered(n, &pool))
            .count()
    }

    pub fn best_match(
        candidates: &[AddonTrack],
        title: &str,
        artist: &str,
        expected_duration_seconds: i64,
        album: &str,
    ) -> Option<AddonTrack> {
        Self::best_matches(candidates, title, artist, expected_duration_seconds, album)
            .into_iter()
            .next()
    }

    pub fn best_matches(
        candidates: &[AddonTrack],
        title: &str,
        artist: &str,
        expected_duration_seconds: i64,
        album: &str,
    ) -> Vec<AddonTrack> {
        struct Scored {
            track: AddonTrack,
            title: i32,
            feat: i32,
            explicit_rank: i32,
            raw: i32,
            album: i32,
            extra: usize,
        }

        let want_clean = Self::explicit_preference(title, album, None) == Some(false);
        let want_album = Self::clean(album);
        let mut scored: Vec<Scored> = Vec::new();
        let mut relaxed: Vec<Scored> = Vec::new();
        for c in candidates {
            if !Self::is_faithful_version(
                &c.title,
                title,
                artist,
                &c.album,
                &c.artist,
                album,
                true,
            ) {
                continue;
            }
            let (raw_score, stripped_score, exact) = Self::title_score(&c.title, title);
            let title_score = raw_score.max(stripped_score);
            if !exact && title_score < 90 {
                continue;
            }
            let feat = Self::feat_bonus(&c.title, title);
            let mut album_bonus = 0i32;
            if !want_album.is_empty() {
                let cal = Self::clean(&c.album);
                let from_title = Self::from_part(&c.title);
                if cal == want_album || from_title == want_album {
                    album_bonus = 2;
                } else if !cal.is_empty() && (cal.contains(&want_album) || want_album.contains(&cal))
                {
                    album_bonus = 1;
                }
            }
            let artist_ok = Self::artist_ok_feat_aware(&c.title, &c.artist, title, artist);
            let is_title_matching_album =
                !want_album.is_empty() && want_album == Self::clean(title);
            let soundtrack_waives_artist = album_bonus >= 2 && !is_title_matching_album;
            if !artist_ok && !soundtrack_waives_artist {
                continue;
            }
            if !soundtrack_waives_artist && Self::missing_credits(c, title, artist) > 0 {
                continue;
            }
            let diff = (c.duration_seconds - expected_duration_seconds).abs();
            let explicit_rank = match Self::explicit_preference(&c.title, &c.album, c.explicit) {
                Some(is_explicit) if (!is_explicit) == want_clean => 1,
                Some(_) => -1,
                None => 0,
            };
            let entry = Scored {
                track: c.clone(),
                title: title_score,
                feat,
                explicit_rank,
                raw: raw_score,
                album: album_bonus,
                extra: Self::extra_credits(c, artist),
            };
            if expected_duration_seconds <= 0 || c.duration_seconds <= 0 || diff <= 8 {
                scored.push(entry);
            } else if c.duration_seconds >= 60 && diff <= 75 {
                // Keep music-video intro/outro skew candidates as a fallback only
                // if strict ±8s finds nothing at all.
                relaxed.push(entry);
            }
        }

        let used_relaxed = scored.is_empty() && !relaxed.is_empty();
        if used_relaxed {
            scored = relaxed;
        }

        let mut known_durations: Vec<i64> = scored
            .iter()
            .filter_map(|e| {
                if e.track.duration_seconds > 0 {
                    Some(e.track.duration_seconds)
                } else {
                    None
                }
            })
            .collect();
        known_durations.sort_unstable();
        let dur_target = if expected_duration_seconds > 0 && !used_relaxed {
            expected_duration_seconds
        } else if known_durations.is_empty() {
            0
        } else {
            known_durations[known_durations.len() / 2]
        };

        let dur_score = |t: &AddonTrack| -> i64 {
            if dur_target <= 0 {
                return 0;
            }
            if t.duration_seconds <= 0 {
                return -600;
            }
            -(t.duration_seconds - dur_target).abs()
        };

        scored.sort_by(|a, b| {
            b.title
                .cmp(&a.title)
                .then_with(|| b.feat.cmp(&a.feat))
                .then_with(|| b.explicit_rank.cmp(&a.explicit_rank))
                .then_with(|| b.album.cmp(&a.album))
                .then_with(|| a.extra.cmp(&b.extra))
                .then_with(|| dur_score(&b.track).cmp(&dur_score(&a.track)))
                .then_with(|| b.raw.cmp(&a.raw))
                .then_with(|| b.album.cmp(&a.album))
        });

        scored.into_iter().map(|s| s.track).collect()
    }

    fn explicit_preference(title: &str, album: &str, flag: Option<bool>) -> Option<bool> {
        if flag.is_some() {
            return flag;
        }
        let combined = format!("{title} {album}");
        if EXPLICIT_TAG_RE.is_match(&combined) {
            Some(true)
        } else if CLEAN_TAG_RE.is_match(title) || CLEAN_TAG_RE.is_match(album) {
            Some(false)
        } else {
            None
        }
    }

    pub fn search_queries(title: &str, artist: &str, album: &str) -> Vec<String> {
        let clean_t = Self::clean(title);
        let clean_a = Self::clean(artist);
        let mut out = Vec::new();
        let mut add = |q: String| {
            let t = q.trim().to_string();
            if !t.is_empty() && !out.contains(&t) {
                out.push(t);
            }
        };

        let album_langs = Self::explicit_language_tags(album);
        if album_langs.len() == 1 && !clean_a.is_empty() && !clean_t.is_empty() {
            let lang = album_langs.iter().next().unwrap();
            if !clean_t.contains(lang) {
                add(format!("{clean_a} {clean_t} {lang}"));
            }
        }
        if !clean_a.is_empty() && !clean_t.is_empty() {
            add(format!("{clean_a} {clean_t}"));
            add(format!("{clean_t} {clean_a}"));
        }
        let halves = Self::title_forms(title);
        if halves.len() > 1 && !clean_a.is_empty() {
            for h in halves.iter().skip(1).rev() {
                let ch = Self::clean(h);
                if !ch.is_empty() && ch != clean_t {
                    add(format!("{ch} {clean_a}"));
                }
            }
        }
        let plain_t = Self::stripped_title(title);
        if !clean_a.is_empty() && !plain_t.is_empty() && plain_t != clean_t {
            add(format!("{clean_a} {plain_t}"));
        }
        add(format!("{title} {artist}"));
        out.truncate(4);
        out
    }

    // -- Quality, Atmos & Stream Mapping -------------------------------------

    pub fn server_qualities_for_tier(tier: i64) -> &'static [&'static str] {
        match tier as i32 {
            AudioQualityTiers::DOLBY_ATMOS => &["atmos", "hi_res", "lossless", "high"],
            AudioQualityTiers::MAX_HI_RES | AudioQualityTiers::HI_RES_96 => {
                &["hi_res", "lossless", "high"]
            }
            AudioQualityTiers::CD_LOSSLESS => &["lossless", "hi_res", "high"],
            AudioQualityTiers::MP3_320 => &["high", "lossless"],
            AudioQualityTiers::DATA_SAVER => &[],
            _ => &["hi_res", "lossless", "high"],
        }
    }

    pub fn is_atmos_codec(codec: Option<&str>) -> bool {
        let c = codec.unwrap_or("").trim().to_lowercase();
        c.starts_with("ec-3")
            || c.starts_with("eac3")
            || c.starts_with("ac-3")
            || c.contains("atmos")
    }

    pub fn is_atmos_stream_url(url: &str) -> bool {
        let lower = url.to_lowercase();
        lower.contains("atmos") || lower.contains("eac3") || lower.contains("ec-3")
    }

    pub fn is_atmos_candidate(item: &AddonTrack) -> bool {
        item.is_dolby_atmos()
            || item.title.to_lowercase().contains("atmos")
            || item.title.to_lowercase().contains("dolby")
    }

    pub fn khz_from_server_sample_rate(raw: Option<&serde_json::Value>, hi_res: bool) -> f64 {
        let fallback = if hi_res { 96_000.0 } else { 44_100.0 };
        let hz = match raw {
            Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(fallback),
            Some(serde_json::Value::String(s)) => s.trim().parse::<f64>().unwrap_or(fallback),
            _ => fallback,
        };
        let khz = if hz > 1000.0 { hz / 1000.0 } else { hz };
        if !(8.0..=768.0).contains(&khz) {
            return if hi_res { 96.0 } else { 44.1 };
        }
        (khz * 10.0).round() / 10.0
    }

    pub fn is_decoy_url(url: &str) -> bool {
        let v = url.to_lowercase();
        v.contains("pranks-cdn") || v.contains("definatelynagato")
    }

    fn record_quota(&self, root: &str, headers: &HeaderMap) {
        let num = |k: &str| -> Option<i64> {
            headers
                .get(k)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<i64>().ok())
        };
        let limit = num("x-quota-limit");
        let used = num("x-quota-used");
        let remaining = num("x-quota-remaining");
        if limit.is_some() || used.is_some() || remaining.is_some() {
            if let Ok(mut guard) = self.state.lock() {
                guard.quota_by_base.insert(
                    root.to_string(),
                    AddonQuota {
                        limit: limit.unwrap_or(500),
                        used: used.unwrap_or(0),
                        remaining: remaining.unwrap_or(0),
                    },
                );
            }
        }
    }

    async fn fetch_track(
        &self,
        root: &str,
        track_id: &str,
        server_quality: &str,
        want_atmos: bool,
        is_atmos_preferred: bool,
        title: &str,
        artist: &str,
        timeout: Duration,
    ) -> Result<Option<(ResolvedStream, Option<String>)>, AddonQuotaError> {
        let Ok(parsed) = Url::parse(root) else {
            return Ok(None);
        };
        let path = format!("{}stream/{track_id}", parsed.path());
        let url = format!("{root}stream/{track_id}");
        let atmos_str = if want_atmos { "auto" } else { "none" };
        let mut data: Option<serde_json::Value> = None;

        for attempt in 0..2 {
            let headers = self.sign_headers("GET", root, &path);
            let req = Self::apply_headers(self.http.get(&url), &headers)
                .query(&[("quality", server_quality), ("atmos", atmos_str)])
                .timeout(timeout)
                .send();
            match tokio::time::timeout(timeout, req).await {
                Err(_) => {
                    TraceCrumb::write(&format!(
                        "resolve stage=stream-timeout tier={server_quality} budget_ms={}",
                        timeout.as_millis()
                    ));
                    return Ok(None);
                }
                Ok(Ok(resp)) => {
                    let hdrs = resp.headers().clone();
                    self.record_quota(root, &hdrs);
                    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                        let body = resp.text().await.unwrap_or_default();
                        return Err(AddonQuotaError::from_parts(&hdrs, &body));
                    }
                    if resp.status().is_success() {
                        if let Ok(json) = resp.json::<serde_json::Value>().await {
                            data = Some(json);
                            break;
                        }
                    }
                    if attempt == 0 {
                        TraceCrumb::write(&format!(
                            "resolve stage=stream-retry tier={server_quality} after_ms=150"
                        ));
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                    return Ok(None);
                }
                Ok(Err(_)) => {
                    if attempt == 0 {
                        TraceCrumb::write(&format!(
                            "resolve stage=stream-retry tier={server_quality} after_ms=150"
                        ));
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue;
                    }
                    return Ok(None);
                }
            }
        }

        let Some(resolved) = data else {
            return Ok(None);
        };
        Ok(self
            .to_resolved_stream(
                root,
                track_id,
                server_quality,
                &resolved,
                want_atmos,
                is_atmos_preferred,
                title,
                artist,
            )
            .await)
    }

    async fn to_resolved_stream(
        &self,
        root: &str,
        track_id: &str,
        server_quality: &str,
        data: &serde_json::Value,
        want_atmos: bool,
        is_atmos_preferred: bool,
        title: &str,
        artist: &str,
    ) -> Option<(ResolvedStream, Option<String>)> {
        let obj = data.as_object()?;
        let mlabel = format!("key={}|{} server={server_quality}", Self::clean(title), Self::clean(artist));
        let url_keys = [
            "url",
            "dataUrl",
            "directUrl",
            "streamUrl",
            "downloadUrl",
            "mediaUrl",
        ];
        let urls: Vec<String> = url_keys
            .iter()
            .filter_map(|k| obj.get(*k).and_then(|v| v.as_str()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if urls.iter().any(|u| Self::is_decoy_url(u)) {
            return None;
        }
        let manifest_xml = obj
            .get("manifestXml")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if Self::is_decoy_url(&manifest_xml) {
            return None;
        }

        let str_upper = |k: &str| -> String {
            obj.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_uppercase()
        };
        let is_stream_atmos = obj.get("atmos").and_then(|v| v.as_bool()) == Some(true)
            || str_upper("audioMode").contains("ATMOS")
            || str_upper("quality").contains("ATMOS")
            || Self::is_atmos_codec(obj.get("codec").and_then(|v| v.as_str()))
            || urls.iter().any(|u| Self::is_atmos_stream_url(u));

        // Atmos isolation: stereo tiers never accept spatial streams.
        if !is_atmos_preferred && is_stream_atmos {
            return None;
        }
        if !want_atmos && urls.iter().any(|u| Self::is_atmos_stream_url(u)) {
            return None;
        }

        let hi_res = server_quality == "hi_res";
        let mp3 = server_quality == "high";
        let bit_depth = if is_stream_atmos {
            16
        } else {
            obj.get("bitDepth")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(if hi_res { 24 } else { 16 })
        };
        let sample_rate = if is_stream_atmos {
            48.0
        } else {
            Self::khz_from_server_sample_rate(obj.get("sampleRate"), hi_res)
        };
        let bitrate_kbps = if is_stream_atmos {
            obj.get("bitrate")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(768)
        } else if mp3 {
            320
        } else if hi_res {
            (bit_depth as f64 * sample_rate * 2.0) as i32
        } else {
            1411
        };
        let codec = if is_stream_atmos {
            "DOLBY ATMOS"
        } else if mp3 {
            "MP3 320k"
        } else if hi_res {
            "HI-RES FLAC"
        } else {
            "LOSSLESS"
        };
        let host = Url::parse(root)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_string()))
            .unwrap_or_else(|| "addon".to_string());
        let cache_key = format!("addon:{host}:{track_id}:{server_quality}");
        let media_cache_name = format!("{host}_{track_id}_{server_quality}");
        let expires_at = Utc::now() + ChronoDuration::minutes(10);

        let mut inline_manifest = if !manifest_xml.is_empty() {
            Some(manifest_xml)
        } else {
            None
        };
        if inline_manifest.is_none() {
            for u in &urls {
                if u.starts_with("data:") {
                    if let Some(comma) = u.find(',') {
                        if let Ok(decoded) =
                            base64::engine::general_purpose::STANDARD.decode(&u[comma + 1..])
                        {
                            if let Ok(txt) = String::from_utf8(decoded) {
                                inline_manifest = Some(txt);
                                break;
                            }
                        }
                    }
                }
            }
        }

        // Prefer progressive `.flac` for lossless stereo tiers.
        if !mp3 && !is_stream_atmos {
            for u in &urls {
                if u.starts_with("data:") {
                    continue;
                }
                let base_part = u.split('?').next().unwrap_or("");
                if base_part.to_lowercase().ends_with(".flac") {
                    let local_url = LocalMediaServer::global()
                        .url_for_direct(
                            self.http.clone(),
                            u,
                            &media_cache_name,
                            "flac",
                            "audio/flac",
                        )
                        .await;
                    let (resolved_url, mcn, exp) = match local_url {
                        Some(lu) => (
                            lu,
                            Some(media_cache_name),
                            Utc::now() + ChronoDuration::hours(24),
                        ),
                        None => (u.clone(), None, expires_at),
                    };
                    return Some((
                        ResolvedStream {
                            url: resolved_url,
                            mime_type: "audio/flac".to_string(),
                            bitrate_kbps,
                            audio_codec: codec.to_string(),
                            cache_key,
                            is_lossless: true,
                            bit_depth,
                            sampling_rate_khz: sample_rate,
                            expires_at: Some(exp),
                            ..Default::default()
                        },
                        mcn,
                    ));
                }
            }
        }

        if let Some(hybrid_plan) = HybridPlan::from_json(obj.get("hybrid")) {
            TraceCrumb::write(&format!(
                "resolve stage=hybrid {mlabel} ranges={} enc={}",
                hybrid_plan.ranges.len(),
                hybrid_plan.encrypted
            ));
            let sw = Instant::now();
            let uri = LocalMediaServer::global()
                .url_for_hybrid(self.http.clone(), hybrid_plan, &media_cache_name)
                .await;
            TraceCrumb::write(&format!(
                "resolve stage=server-hybrid {mlabel} ms={} hit={}",
                sw.elapsed().as_millis(),
                uri.is_some()
            ));
            if let Some(local_url) = uri {
                return Some((
                    ResolvedStream {
                        url: local_url,
                        mime_type: "audio/mp4".to_string(),
                        bitrate_kbps,
                        audio_codec: codec.to_string(),
                        cache_key,
                        is_lossless: !mp3,
                        bit_depth,
                        sampling_rate_khz: sample_rate,
                        expires_at: Some(Utc::now() + ChronoDuration::hours(24)),
                        ..Default::default()
                    },
                    Some(media_cache_name),
                ));
            }
        }

        if let Some(ref xml) = inline_manifest {
            if xml.contains("<MPD") {
                TraceCrumb::write(&format!(
                    "resolve stage=manifest {mlabel} inline=true bytes={}",
                    xml.len()
                ));
                let sw = Instant::now();
                let uri = LocalMediaServer::global()
                    .url_for(self.http.clone(), xml, &media_cache_name)
                    .await;
                TraceCrumb::write(&format!(
                    "resolve stage=server {mlabel} ms={} hit={}",
                    sw.elapsed().as_millis(),
                    uri.is_some()
                ));
                let local_url = uri?;
                return Some((
                    ResolvedStream {
                        url: local_url,
                        mime_type: "audio/mp4".to_string(),
                        bitrate_kbps,
                        audio_codec: codec.to_string(),
                        cache_key,
                        is_lossless: !mp3,
                        bit_depth,
                        sampling_rate_khz: sample_rate,
                        expires_at: Some(Utc::now() + ChronoDuration::hours(24)),
                        ..Default::default()
                    },
                    Some(media_cache_name),
                ));
            }
        }

        let direct = urls
            .into_iter()
            .find(|u| !u.starts_with("data:"))
            .unwrap_or_default();
        if direct.is_empty() {
            return None;
        }
        let lower = direct.split('?').next().unwrap_or("").to_lowercase();
        if lower.ends_with(".mpd") {
            let msw = Instant::now();
            let xml_opt = self.manifest_text(&direct).await;
            TraceCrumb::write(&format!(
                "resolve stage=manifest {mlabel} inline=false ms={} hit={}",
                msw.elapsed().as_millis(),
                xml_opt.is_some()
            ));
            let xml = xml_opt?;
            let sw = Instant::now();
            let uri = LocalMediaServer::global()
                .url_for(self.http.clone(), &xml, &media_cache_name)
                .await;
            TraceCrumb::write(&format!(
                "resolve stage=server {mlabel} ms={} hit={}",
                sw.elapsed().as_millis(),
                uri.is_some()
            ));
            let local_url = uri?;
            return Some((
                ResolvedStream {
                    url: local_url,
                    mime_type: "audio/mp4".to_string(),
                    bitrate_kbps,
                    audio_codec: codec.to_string(),
                    cache_key,
                    is_lossless: !mp3,
                    bit_depth,
                    sampling_rate_khz: sample_rate,
                    expires_at: Some(Utc::now() + ChronoDuration::hours(24)),
                    ..Default::default()
                },
                Some(media_cache_name),
            ));
        }

        let (mime, ext): (&'static str, &'static str) = if is_stream_atmos {
            ("audio/mp4", "m4a")
        } else if lower.ends_with(".mp3") {
            ("audio/mpeg", "mp3")
        } else if lower.ends_with(".m4a") || lower.ends_with(".mp4") {
            ("audio/mp4", "m4a")
        } else {
            ("audio/flac", "flac")
        };
        // Extensionless progressive URLs (e.g. /st/track/<id>) used to be
        // handed straight to mpv on a single TLS connection, which buffered.
        // Every progressive addon stream goes through the loopback server so
        // the adaptive multi-connection fetcher actually sees it.
        if !is_stream_atmos {
            if let Some(local_url) = LocalMediaServer::global()
                .url_for_direct(self.http.clone(), &direct, &media_cache_name, ext, mime)
                .await
            {
                return Some((
                    ResolvedStream {
                        url: local_url,
                        mime_type: mime.to_string(),
                        bitrate_kbps,
                        audio_codec: codec.to_string(),
                        cache_key,
                        is_lossless: !mp3,
                        bit_depth,
                        sampling_rate_khz: sample_rate,
                        expires_at: Some(Utc::now() + ChronoDuration::hours(24)),
                        ..Default::default()
                    },
                    Some(media_cache_name),
                ));
            }
        }
        Some((
            ResolvedStream {
                url: direct,
                mime_type: mime.to_string(),
                bitrate_kbps,
                audio_codec: codec.to_string(),
                cache_key,
                is_lossless: !mp3,
                bit_depth,
                sampling_rate_khz: sample_rate,
                expires_at: Some(expires_at),
                ..Default::default()
            },
            None,
        ))
    }

    async fn manifest_text(&self, url: &str) -> Option<String> {
        let resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let text = tokio::time::timeout(Duration::from_secs(15), resp.text())
            .await
            .ok()?
            .ok()?;
        if text.contains("<MPD") {
            Some(text)
        } else {
            None
        }
    }

    fn stream_cache_key(title: &str, artist: &str, tier: i64, album: &str) -> String {
        format!(
            "addon:v5:{}|{}|{tier}|{}",
            Self::clean(title),
            Self::clean(artist),
            Self::clean(album)
        )
    }

    fn remember_miss_locked(state: &mut AddonState, key: String) {
        state.misses.remove(&key);
        state.miss_order.retain(|k| k != &key);
        state.misses.insert(key.clone(), Instant::now());
        state.miss_order.push_back(key);
        while state.misses.len() > MAX_MISSES {
            if let Some(oldest) = state.miss_order.pop_front() {
                state.misses.remove(&oldest);
            } else {
                break;
            }
        }
    }

    async fn resolve_stream_uncached(
        &self,
        bases: &[String],
        title: &str,
        artist: &str,
        album: &str,
        expected_duration_seconds: i64,
        preferred_quality: i64,
        prefix_key: &str,
    ) -> Result<Option<(ResolvedStream, Option<String>)>, LosslessResolveError> {
        let label = format!("key={}|{} q={preferred_quality}", Self::clean(title), Self::clean(artist));
        let total_sw = Instant::now();
        let queries = Self::search_queries(title, artist, album);
        let mut pool: Vec<AddonTrack> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut queries_ok = 0usize;

        let is_atmos_preferred = preferred_quality == AudioQualityTiers::DOLBY_ATMOS as i64;
        let search_quality = if is_atmos_preferred {
            "lossless"
        } else {
            Self::server_qualities_for_tier(preferred_quality)
                .first()
                .copied()
                .unwrap_or("lossless")
        };

        let search_sw = Instant::now();
        if let Some(first_q) = queries.first() {
            match self
                .search_tracks(bases, first_q, 30, search_quality, is_atmos_preferred)
                .await
            {
                Ok(items) => {
                    queries_ok += 1;
                    for item in items {
                        if seen_ids.insert(item.id.clone()) {
                            pool.push(item);
                        }
                    }
                }
                Err(q) => return Err(LosslessResolveError::Quota(q.message)),
            }
        }

        let faithful_of = |ranked: &[AddonTrack]| -> (Vec<AddonTrack>, bool) {
            let faithful: Vec<AddonTrack> = ranked
                .iter()
                .filter(|c| {
                    Self::is_faithful_version(
                        &c.title,
                        title,
                        artist,
                        &c.album,
                        &c.artist,
                        album,
                        is_atmos_preferred,
                    )
                })
                .cloned()
                .collect();
            let faithful_nonempty = !faithful.is_empty();
            let gated = Self::gate_language(faithful, Some(ranked), title, album);
            let lang_rejected = faithful_nonempty && gated.is_empty();
            let limit = if is_atmos_preferred { 4 } else { 3 };
            (gated.into_iter().take(limit).collect(), lang_rejected)
        };

        let mut ranked =
            Self::best_matches(&pool, title, artist, expected_duration_seconds, album);
        let (mut matches, mut lang_rejected) = faithful_of(&ranked);

        if matches.is_empty() && !lang_rejected && queries.len() > 1 {
            let mut futs = Vec::new();
            for q in queries.iter().skip(1) {
                futs.push(self.search_tracks(bases, q, 30, search_quality, is_atmos_preferred));
            }
            let results = futures_util::future::join_all(futs).await;
            for r in results {
                match r {
                    Ok(items) => {
                        queries_ok += 1;
                        for item in items {
                            if seen_ids.insert(item.id.clone()) {
                                pool.push(item);
                            }
                        }
                    }
                    Err(q) => return Err(LosslessResolveError::Quota(q.message)),
                }
            }
            ranked = Self::best_matches(&pool, title, artist, expected_duration_seconds, album);
            let res = faithful_of(&ranked);
            matches = res.0;
            lang_rejected = res.1;
            let _ = lang_rejected;
            TraceCrumb::write(&format!(
                "resolve stage=search-fallback {label} queries={} ok={queries_ok} kept={}",
                queries.len(),
                matches.len()
            ));
        }

        let search_ms = search_sw.elapsed().as_millis();
        TraceCrumb::write(&format!(
            "resolve stage=search {label} ms={search_ms} queries={} ok={queries_ok} pool={} bases={}",
            queries.len(),
            pool.len(),
            bases.len()
        ));

        if pool.is_empty() || ranked.is_empty() || matches.is_empty() {
            return Ok(None);
        }

        let mut ordered_matches = Vec::with_capacity(matches.len());
        if is_atmos_preferred {
            ordered_matches.extend(matches.iter().filter(|m| Self::is_atmos_candidate(m)).cloned());
            ordered_matches.extend(
                matches
                    .iter()
                    .filter(|m| !Self::is_atmos_candidate(m))
                    .cloned(),
            );
        } else {
            ordered_matches.extend(
                matches
                    .iter()
                    .filter(|m| !Self::is_atmos_candidate(m))
                    .cloned(),
            );
            ordered_matches.extend(matches.iter().filter(|m| Self::is_atmos_candidate(m)).cloned());
        }

        TraceCrumb::write(&format!(
            "resolve stage=match {label} pool={} ranked={} kept={} at_ms={}",
            pool.len(),
            ranked.len(),
            matches.len(),
            total_sw.elapsed().as_millis()
        ));

        let mut fetch_attempts = 0usize;
        let mint_sw = Instant::now();
        for server_quality in Self::server_qualities_for_tier(preferred_quality) {
            let want_atmos = *server_quality == "atmos";
            let filtered: Vec<AddonTrack> = if want_atmos {
                let atmos_only: Vec<AddonTrack> = ordered_matches
                    .iter()
                    .filter(|m| Self::is_atmos_candidate(m))
                    .cloned()
                    .collect();
                if atmos_only.is_empty() {
                    ordered_matches.clone()
                } else {
                    atmos_only
                }
            } else {
                let stereo_only: Vec<AddonTrack> = ordered_matches
                    .iter()
                    .filter(|m| !Self::is_atmos_candidate(m))
                    .cloned()
                    .collect();
                if stereo_only.is_empty() {
                    ordered_matches.clone()
                } else {
                    stereo_only
                }
            };

            let cand_limit = if want_atmos { 3 } else { 2 };
            for m in filtered.into_iter().take(cand_limit) {
                for root in bases {
                    let elapsed = mint_sw.elapsed();
                    if elapsed >= MINT_BUDGET {
                        TraceCrumb::write(&format!(
                            "resolve stage=stream-budget {label} spent_ms={} attempts={fetch_attempts} result=exhausted",
                            elapsed.as_millis()
                        ));
                        return Ok(None);
                    }
                    let remaining = MINT_BUDGET - elapsed;
                    if remaining <= Duration::from_millis(400) {
                        TraceCrumb::write(&format!(
                            "resolve stage=stream-budget {label} spent_ms={} attempts={fetch_attempts} result=exhausted",
                            elapsed.as_millis()
                        ));
                        return Ok(None);
                    }
                    let timeout = remaining.min(MINT_TIMEOUT);
                    fetch_attempts += 1;
                    let one_sw = Instant::now();
                    match self
                        .fetch_track(
                            root,
                            &m.id,
                            server_quality,
                            want_atmos,
                            is_atmos_preferred,
                            title,
                            artist,
                            timeout,
                        )
                        .await
                    {
                        Ok(Some((stream, media_cache_name))) => {
                            TraceCrumb::write(&format!(
                                "resolve stage=stream {label} tier={server_quality} attempt={fetch_attempts} ms={} result=hit",
                                one_sw.elapsed().as_millis()
                            ));
                            if let Some(ref mcn) = media_cache_name {
                                if let Ok(mut guard) = self.state.lock() {
                                    guard
                                        .media_keys_by_prefix
                                        .entry(prefix_key.to_string())
                                        .or_default()
                                        .push(mcn.clone());
                                }
                            }
                            return Ok(Some((stream, media_cache_name)));
                        }
                        Ok(None) => {
                            TraceCrumb::write(&format!(
                                "resolve stage=stream {label} tier={server_quality} attempt={fetch_attempts} ms={} result=miss",
                                one_sw.elapsed().as_millis()
                            ));
                        }
                        Err(q) => {
                            TraceCrumb::write(&format!(
                                "resolve stage=stream {label} tier={server_quality} result=quota"
                            ));
                            return Err(LosslessResolveError::Quota(q.message));
                        }
                    }
                }
            }
        }
        Ok(None)
    }
}

trait VecPushUnique {
    fn add_if_unique(&mut self, item: String);
}
impl VecPushUnique for Vec<String> {
    fn add_if_unique(&mut self, item: String) {
        if !self.contains(&item) {
            self.push(item);
        }
    }
}

impl LosslessSourceBackend for AddonApi {
    fn is_configured(&self) -> bool {
        !self.active_bases().is_empty()
    }

    fn resolve_stream<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
        album: &'a str,
        expected_duration_seconds: i64,
        preferred_quality: i64,
    ) -> BoxFuture<'a, Result<Option<ResolvedStream>, LosslessResolveError>> {
        Box::pin(async move {
            let bases = self.active_bases();
            if bases.is_empty() {
                return Ok(None);
            }
            if preferred_quality == AudioQualityTiers::YOUTUBE_ONLY as i64 {
                return Ok(None);
            }
            if preferred_quality == AudioQualityTiers::DATA_SAVER as i64 {
                TraceCrumb::write(&format!(
                    "resolve key={}|{} q={preferred_quality} skip=no-96k-addon",
                    Self::clean(title),
                    Self::clean(artist)
                ));
                return Ok(None);
            }
            if title.trim().is_empty() || artist.trim().is_empty() {
                return Ok(None);
            }

            let cache_key = Self::stream_cache_key(title, artist, preferred_quality, album);
            let prefix_key = format!(
                "addon:v4:{}|{}|",
                Self::clean(title),
                Self::clean(artist)
            );
            let label = format!("key={}|{} q={preferred_quality}", Self::clean(title), Self::clean(artist));

            enum Action {
                Hit(ResolvedStream),
                NegativeMiss,
                Wait(watch::Receiver<Option<Result<Option<ResolvedStream>, LosslessResolveError>>>),
                Run(watch::Sender<Option<Result<Option<ResolvedStream>, LosslessResolveError>>>),
            }

            let action = {
                let mut guard = self.state.lock().expect("addon state poisoned");
                if let Some(hit) = guard.stream_cache.get(&cache_key) {
                    Action::Hit(hit)
                } else if let Some(missed_at) = guard.misses.get(&cache_key).copied() {
                    if missed_at.elapsed() < MISS_TTL {
                        Action::NegativeMiss
                    } else {
                        guard.misses.remove(&cache_key);
                        if let Some(rx) = guard.inflight.get(&cache_key) {
                            Action::Wait(rx.clone())
                        } else {
                            let (tx, rx) = watch::channel(None);
                            guard.inflight.insert(cache_key.clone(), rx);
                            Action::Run(tx)
                        }
                    }
                } else if let Some(rx) = guard.inflight.get(&cache_key) {
                    Action::Wait(rx.clone())
                } else {
                    let (tx, rx) = watch::channel(None);
                    guard.inflight.insert(cache_key.clone(), rx);
                    Action::Run(tx)
                }
            };

            match action {
                Action::Hit(s) => {
                    TraceCrumb::write(&format!("resolve {label} cache=hit"));
                    Ok(Some(s))
                }
                Action::NegativeMiss => {
                    TraceCrumb::write(&format!("resolve {label} cache=negative"));
                    Ok(None)
                }
                Action::Wait(mut rx) => {
                    TraceCrumb::write(&format!("resolve {label} cache=inflight"));
                    loop {
                        if let Some(res) = rx.borrow().clone() {
                            return res;
                        }
                        if rx.changed().await.is_err() {
                            return rx
                                .borrow()
                                .clone()
                                .unwrap_or(Ok(None));
                        }
                    }
                }
                Action::Run(tx) => {
                    let sw = Instant::now();
                    let disk_entry = {
                        let mut guard = self.state.lock().expect("addon state poisoned");
                        guard.ensure_disk_index_loaded();
                        guard.disk_index.get(&cache_key).cloned()
                    };
                    if let Some(entry) = disk_entry {
                        if let Some(local_url) = LocalMediaServer::global()
                            .url_for_cached_file(&entry.media_cache_name, &entry.ext)
                            .await
                        {
                            let stream = ResolvedStream {
                                url: local_url,
                                mime_type: entry.mime_type,
                                bitrate_kbps: entry.bitrate_kbps,
                                audio_codec: entry.audio_codec,
                                cache_key: entry.stream_cache_key,
                                is_lossless: entry.is_lossless,
                                bit_depth: entry.bit_depth,
                                sampling_rate_khz: entry.sampling_rate_khz,
                                expires_at: Some(Utc::now() + ChronoDuration::hours(24)),
                                ..Default::default()
                            };
                            {
                                let mut guard = self.state.lock().expect("addon state poisoned");
                                guard.inflight.remove(&cache_key);
                                guard.stream_cache.put(cache_key.clone(), stream.clone());
                                guard.misses.remove(&cache_key);
                                guard
                                    .media_keys_by_prefix
                                    .entry(prefix_key.clone())
                                    .or_default()
                                    .push(entry.media_cache_name);
                            }
                            TraceCrumb::write(&format!(
                                "resolve {label} cache=disk-hit total_ms={}",
                                sw.elapsed().as_millis()
                            ));
                            let res = Ok(Some(stream));
                            let _ = tx.send(Some(res.clone()));
                            return res;
                        } else {
                            let mut guard = self.state.lock().expect("addon state poisoned");
                            guard.disk_index.remove(&cache_key);
                            spawn_save_disk_index(guard.disk_index.clone());
                        }
                    }

                    TraceCrumb::write(&format!("resolve {label} cache=miss"));
                    let res_with_mcn = self
                        .resolve_stream_uncached(
                            &bases,
                            title,
                            artist,
                            album,
                            expected_duration_seconds,
                            preferred_quality,
                            &prefix_key,
                        )
                        .await;
                    let res = res_with_mcn.map(|opt| {
                        opt.map(|(stream, mcn)| {
                            (stream, mcn)
                        })
                    });
                    let public_res: Result<Option<ResolvedStream>, LosslessResolveError> = {
                        let mut guard = self.state.lock().expect("addon state poisoned");
                        guard.inflight.remove(&cache_key);
                        match res {
                            Ok(Some((s, mcn))) => {
                                guard.stream_cache.put(cache_key.clone(), s.clone());
                                guard.misses.remove(&cache_key);
                                if let Some(media_cache_name) = mcn {
                                    guard.ensure_disk_index_loaded();
                                    let ext = if s.mime_type == "audio/flac" {
                                        "flac"
                                    } else {
                                        "m4a"
                                    };
                                    guard.disk_index.insert(
                                        cache_key.clone(),
                                        PersistedStreamEntry {
                                            media_cache_name,
                                            ext: ext.to_string(),
                                            mime_type: s.mime_type.clone(),
                                            bitrate_kbps: s.bitrate_kbps,
                                            audio_codec: s.audio_codec.clone(),
                                            stream_cache_key: s.cache_key.clone(),
                                            is_lossless: s.is_lossless,
                                            bit_depth: s.bit_depth,
                                            sampling_rate_khz: s.sampling_rate_khz,
                                        },
                                    );
                                    spawn_save_disk_index(guard.disk_index.clone());
                                }
                                Ok(Some(s))
                            }
                            Ok(None) => {
                                Self::remember_miss_locked(&mut guard, cache_key.clone());
                                Ok(None)
                            }
                            Err(e) => Err(e),
                        }
                    };
                    let outcome = match &public_res {
                        Ok(Some(_)) => "hit",
                        Ok(None) => "miss",
                        Err(_) => "quota",
                    };
                    TraceCrumb::write(&format!(
                        "resolve {label} result={outcome} total_ms={}",
                        sw.elapsed().as_millis()
                    ));
                    let _ = tx.send(Some(public_res.clone()));
                    public_res
                }
            }
        })
    }

    fn invalidate_stream(&self, title: &str, artist: &str) {
        let prefix = format!(
            "addon:v4:{}|{}|",
            Self::clean(title),
            Self::clean(artist)
        );
        let media_names = {
            let mut guard = self.state.lock().expect("addon state poisoned");
            guard.ensure_disk_index_loaded();
            guard.stream_cache.invalidate_where(|k| k.starts_with(&prefix));
            let drop_keys: Vec<String> = guard
                .misses
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            for k in &drop_keys {
                guard.misses.remove(k);
            }
            guard.miss_order.retain(|k| !k.starts_with(&prefix));
            let mut names = guard.media_keys_by_prefix.remove(&prefix).unwrap_or_default();
            let disk_drop: Vec<String> = guard
                .disk_index
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            if !disk_drop.is_empty() {
                for k in &disk_drop {
                    if let Some(entry) = guard.disk_index.remove(k) {
                        names.push(entry.media_cache_name);
                    }
                }
                spawn_save_disk_index(guard.disk_index.clone());
            }
            names
        };
        if !media_names.is_empty() {
            tokio::spawn(async move {
                for name in media_names {
                    LocalMediaServer::global().evict(&name).await;
                }
            });
        }
    }

    fn clear_stream_cache(&self) {
        let mut guard = self.state.lock().expect("addon state poisoned");
        guard.stream_cache.clear();
        guard.misses.clear();
        guard.miss_order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_token(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    fn track(id: &str, title: &str, artist: &str, dur: i64) -> AddonTrack {
        AddonTrack {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_seconds: dur,
            ..Default::default()
        }
    }

    #[test]
    fn addon_track_accepts_numeric_ids_without_losing_precision() {
        for (id, expected) in [
            (serde_json::json!(42), "42"),
            (serde_json::json!(u64::MAX), "18446744073709551615"),
        ] {
            let item = AddonTrack::from_json(&serde_json::json!({
                "id": id,
                "title": "Resolver Fixture",
                "artist": "Test Artist"
            }));
            assert_eq!(item.id, expected);
        }
    }

    #[test]
    fn addon_track_does_not_turn_invalid_ids_into_stream_paths() {
        for id in [
            serde_json::Value::Null,
            serde_json::json!(true),
            serde_json::json!({"value": 42}),
            serde_json::json!([42]),
            serde_json::json!(-42),
            serde_json::json!(42.5),
        ] {
            let item = AddonTrack::from_json(&serde_json::json!({"id": id}));
            assert!(item.id.is_empty());
        }
        let item = AddonTrack::from_json(&serde_json::json!({"id": "catalog:42"}));
        assert_eq!(item.id, "catalog:42");
    }

    #[tokio::test]
    async fn numeric_search_id_resolves_lossless_instead_of_falling_back() {
        assert_addon_resolves(serde_json::json!(42)).await;
    }

    #[tokio::test]
    async fn string_search_id_still_resolves_lossless() {
        assert_addon_resolves(serde_json::json!("42")).await;
    }

    async fn assert_addon_resolves(id: serde_json::Value) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}/", listener.local_addr().unwrap());
        let media_url = format!("{root}fixture.flac");
        let stream_requests = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&stream_requests);
        let app = axum::Router::new()
            .route(
                "/manifest.json",
                axum::routing::get(|| async {
                    axum::Json(serde_json::json!({
                        "id": "resolver-fixture",
                        "name": "Resolver Fixture",
                        "resources": ["search", "stream"]
                    }))
                }),
            )
            .route(
                "/search",
                axum::routing::get(move || {
                    let id = id.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "tracks": [{
                                "id": id,
                                "title": "Resolver Fixture",
                                "artist": "Test Artist",
                                "duration": 180
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/stream/42",
                axum::routing::get(move || {
                    count.fetch_add(1, Ordering::SeqCst);
                    let media_url = media_url.clone();
                    async move {
                        (
                            [("x-quota-used", "1")],
                            axum::Json(serde_json::json!({
                                "url": media_url,
                                "bitDepth": 24,
                                "sampleRate": 96000
                            })),
                        )
                    }
                }),
            )
            .route(
                "/fixture.flac",
                axum::routing::get(|| async { axum::http::StatusCode::NO_CONTENT }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let api = AddonApi::new(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            Arc::new(Prefs::in_memory()),
        );
        assert!(api.manifest_for(&root).await.unwrap().is_usable());
        let result = api
            .resolve_stream_uncached(
                std::slice::from_ref(&root),
                "Resolver Fixture",
                "Test Artist",
                "",
                180,
                AudioQualityTiers::MAX_HI_RES as i64,
                "lwd346-fixture",
            )
            .await
            .unwrap();
        server.abort();
        assert_eq!(
            stream_requests.load(Ordering::SeqCst),
            1,
            "A usable manifest and matching search result must reach /stream/42"
        );
        let (stream, _) = result.expect("A numeric addon ID must not cause a YouTube fallback");
        assert!(stream.is_lossless);
        assert_eq!(stream.mime_type, "audio/flac");
        assert_eq!(stream.bit_depth, 24);
        assert_eq!(stream.sampling_rate_khz, 96.0);
        assert_eq!(api.quota_snapshot().get(&root).unwrap().used, 1);
    }

    #[test]
    fn parse_addon_url_cases() {
        let tok = hex_token('a');
        let p = AddonApi::parse_addon_url(&format!("https://addons.example.com/a/{tok}/")).unwrap();
        assert_eq!(p.root, format!("https://addons.example.com/a/{tok}/"));
        assert_eq!(p.token, tok);

        let p2 = AddonApi::parse_addon_url(&format!(
            "https://x.test/a/{tok}/stream/abc123?quality=lossless"
        ))
        .unwrap();
        assert_eq!(p2.root, format!("https://x.test/a/{tok}/"));

        let bare = AddonApi::parse_addon_url("https://x.test/manifest.json").unwrap();
        assert_eq!(bare.root, "https://x.test/");
        assert!(bare.token.is_empty());

        assert!(AddonApi::parse_addon_url("https://x.test/a/abc123").is_none());
        assert!(AddonApi::parse_addon_url("").is_none());
    }

    #[test]
    fn sign_for_matches_wire_vector() {
        let tok = hex_token('a');
        let path = format!("/a/{tok}/manifest.json");
        let h = AddonApi::sign_for("test-secret-1", "get", &path, &tok, "1727000000");
        assert_eq!(h.get("X-LW-TS").map(String::as_str), Some("1727000000"));
        assert_eq!(h.get("X-LW-Intent").map(String::as_str), Some("stream"));

        let mut mac = HmacSha256::new_from_slice(b"test-secret-1").unwrap();
        mac.update(format!("1727000000\nGET\n{path}\n{tok}").as_bytes());
        let expected = hex::encode(mac.finalize().into_bytes());
        assert_eq!(h.get("X-LW-Sign"), Some(&expected));
    }

    #[test]
    fn tier_qualities_and_atmos_isolation() {
        assert_eq!(
            AddonApi::server_qualities_for_tier(28),
            &["atmos", "hi_res", "lossless", "high"]
        );
        assert_eq!(
            AddonApi::server_qualities_for_tier(27),
            &["hi_res", "lossless", "high"]
        );
        assert_eq!(
            AddonApi::server_qualities_for_tier(6),
            &["lossless", "hi_res", "high"]
        );
        assert_eq!(AddonApi::server_qualities_for_tier(5), &["high", "lossless"]);
        assert!(AddonApi::server_qualities_for_tier(4).is_empty());

        assert!(AddonApi::is_atmos_codec(Some("eac3-joc")));
        assert!(!AddonApi::is_atmos_codec(Some("flac")));
        assert!(AddonApi::is_faithful_version(
            "Song (Dolby Atmos)",
            "Song",
            "Artist",
            "",
            "",
            "",
            true
        ));
        assert!(!AddonApi::is_faithful_version(
            "Song (Dolby Atmos)",
            "Song",
            "Artist",
            "",
            "",
            "",
            false
        ));
    }

    #[test]
    fn decoy_and_sample_rate_helpers() {
        assert_eq!(AddonApi::clean("Ke$ha - $100"), "kesha 100");
        assert!(AddonApi::is_decoy_url("https://pranks-cdn.example.com/x.mp3"));
        assert!(AddonApi::is_decoy_url(
            "https://cdn.example.com/DefinatelyNagato/track.mp3"
        ));
        assert!(!AddonApi::is_decoy_url("https://media.example.com/a.flac"));

        let hz = serde_json::json!(48000);
        assert_eq!(AddonApi::khz_from_server_sample_rate(Some(&hz), true), 48.0);
        assert_eq!(AddonApi::khz_from_server_sample_rate(None, true), 96.0);
        assert_eq!(AddonApi::khz_from_server_sample_rate(None, false), 44.1);
    }

    #[test]
    fn best_match_ranking_and_duet_guard() {
        let duet = "Rahat Fateh Ali Khan & Momina Mustehsan";
        assert!(AddonApi::best_match(
            &[track("solo", "Afreen Afreen", "Rahat Fateh Ali Khan", 180)],
            "Afreen Afreen",
            duet,
            0,
            ""
        )
        .is_none());

        let m = AddonApi::best_match(
            &[
                track("orig", "Dracula", "Tame Impala", 180),
                track("remix", "Dracula (feat. JENNIE)", "Tame Impala", 180),
            ],
            "Dracula (feat. JENNIE)",
            "Tame Impala",
            0,
            "",
        )
        .unwrap();
        assert_eq!(m.id, "remix");
    }

    #[test]
    fn duration_relaxed_fallback_handles_music_video_skew_without_matching_far_lengths() {
        // Radio / music-video durations observed in logs (Bhussi 246s->184s,
        // Chikni Chameli 330s->302s, Dilbar 199s->184s) fall back when strict ±8s matches nothing.
        let bhussi = AddonApi::best_match(
            &[track("bhussi", "Bhussi", "Seedhe Maut", 184)],
            "Bhussi",
            "Seedhe Maut",
            246,
            "",
        )
        .unwrap();
        assert_eq!(bhussi.id, "bhussi");

        let chikni = AddonApi::best_match(
            &[track("chikni", "Chikni Chameli", "Shreya Ghoshal", 302)],
            "Chikni Chameli",
            "Shreya Ghoshal",
            330,
            "",
        )
        .unwrap();
        assert_eq!(chikni.id, "chikni");

        let dilbar = AddonApi::best_match(
            &[track("dilbar", "Dilbar", "Neha Kakkar", 184)],
            "Dilbar",
            "Neha Kakkar",
            199,
            "",
        )
        .unwrap();
        assert_eq!(dilbar.id, "dilbar");

        // Strict ±8s match wins over relaxed candidate when present.
        let strict_wins = AddonApi::best_match(
            &[
                track("relaxed", "Song", "Artist", 210),
                track("strict", "Song", "Artist", 242),
            ],
            "Song",
            "Artist",
            246,
            "",
        )
        .unwrap();
        assert_eq!(strict_wins.id, "strict");

        // Far mismatches, megamixes, and short previews still reject.
        assert!(AddonApi::best_match(
            &[track("far", "Song", "Artist", 420)],
            "Song",
            "Artist",
            180,
            "",
        )
        .is_none());
        assert!(AddonApi::best_match(
            &[track("preview", "Song", "Artist", 30)],
            "Song",
            "Artist",
            180,
            "",
        )
        .is_none());
    }

    #[test]
    fn artist_match_rejects_unrelated_artist_sharing_first_name() {
        // Regression: "sHe" by "ZAYN" with unknown duration/album must not match
        // "She" by "Zayn Adam" (243s) over "sHe" by "ZAYN" (190s).
        assert!(AddonApi::best_match(
            &[track("205306825", "She", "Zayn Adam", 243)],
            "sHe",
            "ZAYN",
            0,
            "",
        )
        .is_none());

        let m = AddonApi::best_match(
            &[
                track("205306825", "She", "Zayn Adam", 243),
                track("58627897", "sHe", "ZAYN", 190),
            ],
            "sHe",
            "ZAYN",
            0,
            "",
        )
        .unwrap();
        assert_eq!(m.id, "58627897");

        // Multi-artist credits still match when separated by credit delimiters,
        // while ", The" stays intact as a single artist name.
        assert!(AddonApi::best_match(
            &[track("collab", "She", "Sia, ZAYN", 200)],
            "She",
            "ZAYN",
            0,
            "",
        )
        .is_some());
        assert!(AddonApi::best_match(
            &[track("tyler", "See You Again", "Tyler, The Creator", 180)],
            "See You Again",
            "Tyler",
            0,
            "",
        )
        .is_none());
        assert!(AddonApi::best_match(
            &[track("tyler2", "See You Again", "Tyler, The Creator, Kali Uchis", 180)],
            "See You Again",
            "Tyler, The Creator",
            0,
            "",
        )
        .is_some());
    }
}

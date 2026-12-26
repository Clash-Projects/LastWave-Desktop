//! Opt-in HTTPS companion for the desktop playback session.

use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, UdpSocket},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Query, Request, State},
    http::{
        header::{AUTHORIZATION, CACHE_CONTROL},
        HeaderValue, StatusCode,
    },
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use axum_server::{tls_rustls::RustlsConfig, Handle};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use if_addrs::IfAddr;
use rand::{rngs::OsRng, RngCore};
use rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    companion_library::{LibrarySnapshot, LibrarySync, SyncError, LIBRARY_BODY_LIMIT, LIBRARY_SYNC_PREF},
    audio::{
        output_controller::AudioOutputController,
        playback_service::{PlaybackService, QueueEntry, TrackLoad},
        system_volume,
    },
    integrations::search::search_repository::{SearchRepository, SearchTab},
    models::{
        player_state::PlayerSnapshot,
        stream_models::{PlayableTrack, RepeatMode},
    },
    storage::{prefs::Prefs, secure_store::SecureStore},
};

pub const BIND_PREF: &str = "lw_companion_bind_address";
/// "mask|adapter name" of the address in [`BIND_PREF`].
pub const BIND_NETWORK_PREF: &str = "lw_companion_bind_network";
/// System output the phone's volume controls. Empty: LastWave's own volume.
pub const VOLUME_OUTPUT_PREF: &str = "lw_companion_volume_output";
const IDENTITY_KEY: &str = "lastwave.companion_identity";
const TOKEN_KEY: &str = "lastwave.companion_token_hash";
pub(crate) const PORT: u16 = 47457;
const PAIRING_TTL: Duration = Duration::from_secs(120);
const SEARCH_RESULT_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_SEARCH_RESULTS: usize = 240;
const QUEUE_BODY_LIMIT: usize = 4 * 1024 * 1024;
const MAX_QUEUE_TRACKS: usize = 5_000;
type SecretHash = [u8; 32];

const CGNAT_MASK: Ipv4Addr = Ipv4Addr::new(255, 192, 0, 0);

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (b & 0b1100_0000) == 64
}

fn is_local_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private() || is_cgnat(ip)
}

#[derive(Clone)]
struct LanAddress {
    ip: Ipv4Addr,
    mask: Ipv4Addr,
    name: String,
}

impl LanAddress {
    fn from_interface(ip: Ipv4Addr, mask: Ipv4Addr, name: String) -> Option<Self> {
        if !is_local_ipv4(ip) || mask.is_unspecified() {
            return None;
        }
        // Tailscale's tailscale0 is point-to-point (/32); widen to CGNAT /10 so tailnet peers pass contains().
        let mask = if is_cgnat(ip) && mask == Ipv4Addr::BROADCAST {
            CGNAT_MASK
        } else {
            mask
        };
        Some(Self { ip, mask, name })
    }

    fn contains(&self, peer: IpAddr) -> bool {
        let IpAddr::V4(peer) = peer else { return false };
        let mask = u32::from(self.mask);
        is_local_ipv4(peer) && (u32::from(peer) & mask) == (u32::from(self.ip) & mask)
    }
}

fn lan_addresses() -> Result<Vec<LanAddress>, String> {
    let mut addresses = if_addrs::get_if_addrs()
        .map_err(|e| format!("Could not list network addresses: {e}"))?
        .into_iter()
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(addr) => {
                LanAddress::from_interface(addr.ip, addr.netmask, interface.name)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    addresses.sort_unstable_by_key(|address| address.ip);
    addresses.dedup_by_key(|address| address.ip);
    Ok(addresses)
}

/// Address this computer reaches other networks from. Virtual adapters
/// (VirtualBox, WSL, Docker) have no default route, and no phone can reach them.
fn default_route_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // Connecting a UDP socket only picks the route: nothing is sent.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

/// Where to listen again: the saved address, or the one that replaced it on the
/// same adapter and subnet. Never another network, such as a VPN whose wider
/// subnet happens to include the saved address. Without a saved `network` (set by
/// an older version) only the exact address counts.
fn resume_address(
    addresses: &[LanAddress],
    saved: Ipv4Addr,
    network: Option<(Ipv4Addr, &str)>,
) -> Option<Ipv4Addr> {
    let matches = |address: &&LanAddress| match network {
        Some((mask, name)) => {
            address.mask == mask && address.name == name && address.contains(saved.into())
        }
        None => address.ip == saved,
    };
    addresses
        .iter()
        .filter(matches)
        // Several addresses can share an adapter: prefer the one the user chose.
        .min_by_key(|address| address.ip != saved)
        .map(|address| address.ip)
}

fn bind_listener(address: SocketAddrV4) -> std::io::Result<TcpListener> {
    let listener = TcpListener::bind(address)?;
    // Tokio adopts this socket through axum-server and requires nonblocking I/O.
    listener.set_nonblocking(true)?;
    Ok(listener)
}

#[derive(Serialize, Deserialize)]
struct Certificate {
    cert: String,
    key: String,
}

fn tls_identity(store: &SecureStore) -> Result<(RustlsConfig, String), String> {
    let identity = if let Some(value) = store.read(IDENTITY_KEY) {
        serde_json::from_str::<Certificate>(&value).map_err(|_| "Invalid companion identity")?
    } else {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["lastwave-companion.local".into()])
                .map_err(|e| e.to_string())?;
        let identity = Certificate {
            cert: URL_SAFE_NO_PAD.encode(cert.der()),
            key: URL_SAFE_NO_PAD.encode(signing_key.serialize_der()),
        };
        let encoded = serde_json::to_string(&identity).map_err(|e| e.to_string())?;
        store.write(IDENTITY_KEY, Some(&encoded));
        identity
    };
    let cert = URL_SAFE_NO_PAD
        .decode(identity.cert)
        .map_err(|e| e.to_string())?;
    let key = URL_SAFE_NO_PAD
        .decode(identity.key)
        .map_err(|e| e.to_string())?;
    let pin = URL_SAFE_NO_PAD.encode(Sha256::digest(&cert));
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(vec![cert.into()], PrivatePkcs8KeyDer::from(key).into())
            .map_err(|e| e.to_string())?;
    Ok((RustlsConfig::from_config(Arc::new(config)), pin))
}

fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn secret_hash(secret: &str) -> SecretHash {
    Sha256::digest(secret.as_bytes()).into()
}

#[derive(Default)]
struct Pairing {
    pending: Option<(SecretHash, Instant)>,
    paired: Option<SecretHash>,
}

impl Pairing {
    fn issue(&mut self, now: Instant) -> String {
        let ticket = random_secret();
        self.pending = Some((secret_hash(&ticket), now + PAIRING_TTL));
        ticket
    }

    fn redeem(&mut self, ticket: &str, now: Instant) -> Option<String> {
        let (expected, until) = self.pending?;
        if now >= until || !bool::from(expected.ct_eq(&secret_hash(ticket))) {
            return None;
        }
        self.pending = None;
        let token = random_secret();
        self.paired = Some(secret_hash(&token));
        Some(token)
    }

    fn accepts(&self, token: &str) -> bool {
        self.paired
            .is_some_and(|expected| bool::from(expected.ct_eq(&secret_hash(token))))
    }
}

struct Running {
    address: SocketAddrV4,
    pin: String,
    handle: Handle<SocketAddr>,
    task: tokio::task::JoinHandle<()>,
}

impl Running {
    fn is_available(&self, addresses: &[LanAddress]) -> bool {
        !self.task.is_finished()
            && addresses
                .iter()
                .any(|address| address.ip == *self.address.ip())
    }
}

#[derive(Serialize)]
pub struct HostAddress {
    ip: Ipv4Addr,
    name: String,
    recommended: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    addresses: Vec<HostAddress>,
    can_allow_firewall: bool,
    listening: Option<SocketAddrV4>,
    preferred_address: Option<Ipv4Addr>,
    paired: bool,
    library_sync_enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    code: String,
    qr_width: usize,
    qr_modules: Vec<bool>,
    expires_in_seconds: u64,
}

pub struct CompanionHost {
    prefs: Arc<Prefs>,
    secure: Arc<SecureStore>,
    library: Arc<LibrarySync>,
    pairing: Arc<Mutex<Pairing>>,
    running: AsyncMutex<Option<Running>>,
}

impl CompanionHost {
    pub(crate) fn new(prefs: Arc<Prefs>, secure: Arc<SecureStore>, library: Arc<LibrarySync>) -> Self {
        Self {
            prefs,
            secure,
            library,
            pairing: Arc::default(),
            running: AsyncMutex::new(None),
        }
    }

    pub async fn status(&self) -> Result<HostStatus, String> {
        let running = self.running.lock().await;
        let addresses = lan_addresses()?;
        let listening = running
            .as_ref()
            .filter(|running| running.is_available(&addresses))
            .map(|running| running.address);
        let route = default_route_address();
        let mut addresses: Vec<_> = addresses
            .into_iter()
            .map(|address| HostAddress {
                recommended: Some(address.ip) == route,
                ip: address.ip,
                name: address.name,
            })
            .collect();
        addresses.sort_by_key(|address| !address.recommended);
        Ok(HostStatus {
            addresses,
            can_allow_firewall: cfg!(windows),
            listening,
            preferred_address: self.saved_address(),
            library_sync_enabled: self.prefs.get_bool(LIBRARY_SYNC_PREF).unwrap_or(false),
            paired: if listening.is_some() {
                self.pairing
                    .lock()
                    .map_err(|_| "Companion state unavailable")?
                    .paired
                    .is_some()
            } else {
                self.secure.read(TOKEN_KEY).is_some()
            },
        })
    }

    pub fn saved_address(&self) -> Option<Ipv4Addr> {
        self.prefs.get_string(BIND_PREF)?.parse().ok()
    }

    pub async fn configure(
        &self,
        address: Option<Ipv4Addr>,
        playback: Arc<PlaybackService>,
        output: Arc<AudioOutputController>,
        search: Arc<SearchRepository>,
    ) -> Result<(), String> {
        let mut running = self.running.lock().await;
        self.configure_locked(&mut running, address, playback, output, search)
            .await
    }

    /// Listens again after the network came up late, dropped, or gave this
    /// computer a new address. Does nothing while the remote is off or running.
    pub async fn resume(
        &self,
        playback: Arc<PlaybackService>,
        output: Arc<AudioOutputController>,
        search: Arc<SearchRepository>,
    ) -> Result<(), String> {
        // Read under the lock, so a remote being turned off is not turned back on.
        let mut running = self.running.lock().await;
        let Some(saved) = self.saved_address() else {
            return Ok(());
        };
        let addresses = lan_addresses()?;
        if running
            .as_ref()
            .is_some_and(|current| current.is_available(&addresses))
        {
            return Ok(());
        }
        let saved_network = self.prefs.get_string(BIND_NETWORK_PREF);
        let network = saved_network
            .as_deref()
            .and_then(|value| value.split_once('|'))
            .and_then(|(mask, name)| Some((mask.parse().ok()?, name)));
        let Some(address) = resume_address(&addresses, saved, network) else {
            return Ok(());
        };
        self.configure_locked(&mut running, Some(address), playback, output, search)
            .await
    }

    async fn configure_locked(
        &self,
        running: &mut Option<Running>,
        address: Option<Ipv4Addr>,
        playback: Arc<PlaybackService>,
        output: Arc<AudioOutputController>,
        search: Arc<SearchRepository>,
    ) -> Result<(), String> {
        let mut saved_network = String::new();
        let replacement = if let Some(address) = address {
            let addresses = lan_addresses()?;
            let network = addresses
                .iter()
                .find(|candidate| candidate.ip == address)
                .cloned()
                .ok_or("Choose an available private IPv4 address")?;
            saved_network = format!("{}|{}", network.mask, network.name);
            if running.as_ref().is_some_and(|current| {
                *current.address.ip() == address && current.is_available(&addresses)
            }) {
                return Ok(());
            }
            let address = SocketAddrV4::new(address, PORT);
            let listener = bind_listener(address)
                .map_err(|e| format!("Could not listen on {address}: {e}"))?;
            let (tls, pin) = tls_identity(&self.secure)?;
            let server = axum_server::from_tcp_rustls(listener, tls).map_err(|e| e.to_string())?;
            Some((network, address, pin, server))
        } else {
            None
        };

        if let Some(previous) = running.take() {
            previous.handle.shutdown();
            let _ = previous.task.await;
        }
        *self
            .pairing
            .lock()
            .map_err(|_| "Companion state unavailable")? = Pairing {
            paired: self
                .secure
                .read(TOKEN_KEY)
                .and_then(|value| hex::decode(value).ok())
                .and_then(|bytes| bytes.try_into().ok()),
            pending: None,
        };
        if let Some((network, address, pin, server)) = replacement {
            let router = routes(Arc::new(ServerState {
                network,
                playback,
                output,
                search,
                secure: Arc::clone(&self.secure),
                prefs: Arc::clone(&self.prefs),
                library: Arc::clone(&self.library),
                pairing: Arc::clone(&self.pairing),
                results: AsyncMutex::new(SearchResults::default()),
                command_lock: AsyncMutex::new(()),
                session: uuid::Uuid::new_v4(),
            }));
            let handle = Handle::new();
            let task_handle = handle.clone();
            let task = tokio::spawn(async move {
                if let Err(err) = server
                    .handle(task_handle)
                    .serve(router.into_make_service_with_connect_info::<SocketAddr>())
                    .await
                {
                    crate::storage::diagnostics_log::DiagnosticsLog::info(&format!(
                        "LAN companion stopped: {err}"
                    ));
                }
            });
            *running = Some(Running {
                address,
                pin,
                handle,
                task,
            });
        }
        self.prefs.set_string(BIND_NETWORK_PREF, &saved_network);
        self.prefs.set_string(
            BIND_PREF,
            &address.map(|ip| ip.to_string()).unwrap_or_default(),
        );
        Ok(())
    }

    pub async fn pair_code(&self) -> Result<PairingCode, String> {
        let running = self.running.lock().await;
        let host = running
            .as_ref()
            .filter(|host| !host.task.is_finished())
            .ok_or("Enable LAN remote first")?;
        if !host.is_available(&lan_addresses()?) {
            self.pairing
                .lock()
                .map_err(|_| "Companion state unavailable")?
                .pending = None;
            return Err(
                "Network address changed. Choose an available address and restart LAN remote."
                    .into(),
            );
        }
        let ticket = self
            .pairing
            .lock()
            .map_err(|_| "Companion state unavailable")?
            .issue(Instant::now());
        let code = format!("LW1|{}|{}|{ticket}", host.address, host.pin);
        let qr = qrcode::QrCode::new(code.as_bytes()).map_err(|error| error.to_string())?;
        Ok(PairingCode {
            code,
            qr_width: qr.width(),
            qr_modules: qr
                .into_colors()
                .into_iter()
                .map(|color| color == qrcode::Color::Dark)
                .collect(),
            expires_in_seconds: PAIRING_TTL.as_secs(),
        })
    }

    pub async fn revoke(&self) -> Result<(), String> {
        let _running = self.running.lock().await;
        *self
            .pairing
            .lock()
            .map_err(|_| "Companion state unavailable")? = Pairing::default();
        self.secure.delete(TOKEN_KEY);
        self.library.clear_export_snapshots();
        Ok(())
    }
}

struct ServerState {
    network: LanAddress,
    playback: Arc<PlaybackService>,
    output: Arc<AudioOutputController>,
    search: Arc<SearchRepository>,
    secure: Arc<SecureStore>,
    prefs: Arc<Prefs>,
    library: Arc<LibrarySync>,
    pairing: Arc<Mutex<Pairing>>,
    results: AsyncMutex<SearchResults>,
    command_lock: AsyncMutex<()>,
    session: uuid::Uuid,
}

fn routes(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/v1/state", get(snapshot))
        .route("/v1/search", get(search))
        .route("/v1/suggestions", get(suggestions))
        .route("/v1/command", post(command))
        .route(
            "/v1/queue",
            post(replace_queue).layer(DefaultBodyLimit::max(QUEUE_BODY_LIMIT)),
        )
        .route(
            "/v1/library",
            get(export_library)
                .post(sync_library)
                .layer(DefaultBodyLimit::max(LIBRARY_BODY_LIMIT)),
        )
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_token,
        ))
        .route("/v1/pair", post(pair))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_lan,
        ))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(state)
}

async fn require_lan(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if !state.network.contains(peer.ip()) {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

fn authorized(state: &ServerState, headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|header| header.strip_prefix("Bearer "))
        .filter(|token| token.len() == 43)
        .is_some_and(|token| {
            state
                .pairing
                .lock()
                .is_ok_and(|pairing| pairing.accepts(token))
        })
}

async fn require_token(
    State(state): State<Arc<ServerState>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if !authorized(&state, request.headers()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
struct PairRequest {
    ticket: String,
}

#[derive(Serialize)]
struct PairResponse {
    token: String,
}

async fn pair(
    State(state): State<Arc<ServerState>>,
    Json(request): Json<PairRequest>,
) -> Result<Json<PairResponse>, StatusCode> {
    let mut pairing = state
        .pairing
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let token = pairing
        .redeem(&request.ticket, Instant::now())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    state
        .secure
        .write(TOKEN_KEY, Some(&hex::encode(secret_hash(&token))));
    Ok(Json(PairResponse { token }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Track<'a> {
    title: &'a str,
    artist: &'a str,
    album: &'a str,
    artwork_url: &'a str,
    duration_ms: i64,
    video_id: &'a str,
    is_podcast: bool,
}

impl<'a> From<&'a PlayableTrack> for Track<'a> {
    fn from(track: &'a PlayableTrack) -> Self {
        Self {
            title: &track.title,
            artist: &track.artist,
            album: &track.album,
            artwork_url: if track.artwork_url.starts_with("https://") {
                &track.artwork_url
            } else {
                ""
            },
            duration_ms: track.duration_ms,
            video_id: &track.video_id,
            is_podcast: track.is_podcast,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateQuery {
    queue_version: Option<u64>,
    session: Option<uuid::Uuid>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    session: uuid::Uuid,
    current: Option<Track<'a>>,
    queue: Option<Vec<Track<'a>>>,
    queue_version: u64,
    current_index: i32,
    is_playing: bool,
    is_buffering: bool,
    position_ms: u64,
    duration_ms: u64,
    volume: f64,
    shuffle_enabled: bool,
    repeat_mode: RepeatMode,
    library_sync_enabled: bool,
}

fn volume_output(prefs: &Prefs) -> Option<String> {
    prefs
        .get_string(VOLUME_OUTPUT_PREF)
        .filter(|output| !output.is_empty())
}

async fn snapshot(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<StateQuery>,
) -> Response {
    let PlayerSnapshot {
        current,
        queue,
        queue_version,
        current_index,
        is_playing,
        is_buffering,
        position_ms,
        duration_ms,
        mut volume,
        shuffle_enabled,
        repeat_mode,
        ..
    } = state.playback.companion_snapshot();
    if let Some(output) = volume_output(&state.prefs) {
        volume = system_volume::volume(&output).await.unwrap_or(volume);
    }
    let queue_changed =
        query.session != Some(state.session) || query.queue_version != Some(queue_version);
    axum::response::IntoResponse::into_response(Json(Snapshot {
        session: state.session,
        current: current.as_ref().map(Track::from),
        queue: queue_changed.then(|| queue.iter().map(Track::from).collect()),
        queue_version,
        current_index,
        is_playing,
        is_buffering,
        position_ms,
        duration_ms,
        volume,
        shuffle_enabled,
        repeat_mode,
        library_sync_enabled: state.prefs.get_bool(LIBRARY_SYNC_PREF).unwrap_or(false),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryQuery {
    cursor: Option<String>,
    #[serde(default = "default_true")]
    export: bool,
}

fn default_true() -> bool {
    true
}

fn map_sync_error(err: SyncError) -> StatusCode {
    match err {
        SyncError::Invalid => StatusCode::BAD_REQUEST,
        SyncError::Conflict => StatusCode::CONFLICT,
        SyncError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        SyncError::Storage => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn verify_library_access(
    state: &ServerState,
    headers: &axum::http::HeaderMap,
) -> Result<(), StatusCode> {
    if !authorized(state, headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !state.prefs.get_bool(LIBRARY_SYNC_PREF).unwrap_or(false) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

async fn export_library(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<LibraryQuery>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    verify_library_access(&state, &headers)?;
    let library = Arc::clone(&state.library);
    let body = tokio::task::spawn_blocking(move || library.export_page(query.cursor.as_deref()))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(map_sync_error)?;
    Ok(([(axum::http::header::CONTENT_TYPE, "application/json")], body))
}

async fn sync_library(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<LibraryQuery>,
    Json(incoming): Json<LibrarySnapshot>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    verify_library_access(&state, &headers)?;
    let library = Arc::clone(&state.library);
    let body = tokio::task::spawn_blocking(move || {
        library.sync(&incoming, query.cursor.as_deref(), query.export)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(map_sync_error)?;
    Ok(([(axum::http::header::CONTENT_TYPE, "application/json")], body))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

async fn suggestions(
    State(state): State<Arc<ServerState>>,
    Query(args): Query<SearchQuery>,
) -> Result<Json<Vec<CompanionSuggestion>>, StatusCode> {
    let query = args.q.trim();
    if query.len() > 320 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let rows = state.search.get_suggestions(query).await;
    Ok(Json(
        rows.into_iter()
            .map(|row| CompanionSuggestion {
                text: row.text,
                subtitle: row.subtitle,
                artist: if row.tab == SearchTab::Tracks {
                    row.artist
                } else {
                    String::new()
                },
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct CompanionSuggestion {
    text: String,
    subtitle: String,
    artist: String,
}

#[derive(Serialize)]
struct SearchTrack<'a> {
    id: &'a str,
    #[serde(flatten)]
    track: Track<'a>,
}

#[derive(Default)]
struct SearchResults {
    rows: VecDeque<(Instant, String, PlayableTrack)>,
}

impl SearchResults {
    fn remember(&mut self, rows: Vec<(String, PlayableTrack)>, now: Instant) {
        self.expire(now);
        self.rows
            .extend(rows.into_iter().map(|(id, track)| (now, id, track)));
        let excess = self.rows.len().saturating_sub(MAX_SEARCH_RESULTS);
        self.rows.drain(..excess);
    }

    fn get(&mut self, id: &str, now: Instant) -> Option<PlayableTrack> {
        self.expire(now);
        self.rows
            .iter()
            .find(|(_, key, _)| key == id)
            .map(|(_, _, track)| track.clone())
    }

    fn expire(&mut self, now: Instant) {
        while self
            .rows
            .front()
            .is_some_and(|(created, _, _)| now.duration_since(*created) >= SEARCH_RESULT_TTL)
        {
            self.rows.pop_front();
        }
    }
}

async fn search(
    State(state): State<Arc<ServerState>>,
    Query(args): Query<SearchQuery>,
) -> Result<Response, StatusCode> {
    let query = args.q.trim();
    if query.is_empty() || query.len() > 320 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let rows = state
        .search
        .search(SearchTab::Tracks, query)
        .await
        .into_iter()
        .filter(|row| !row.video_id.is_empty())
        .take(30)
        .map(|row| {
            (
                uuid::Uuid::new_v4().to_string(),
                PlayableTrack {
                    title: row.name,
                    artist: row.artist,
                    artwork_url: row.artwork_url,
                    video_id: row.video_id,
                    duration_ms: row.duration_seconds.saturating_mul(1000),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    let response = axum::response::IntoResponse::into_response(Json(
        rows.iter()
            .map(|(id, track)| SearchTrack {
                id,
                track: Track::from(track),
            })
            .collect::<Vec<_>>(),
    ));
    state.results.lock().await.remember(rows, Instant::now());
    Ok(response)
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Command {
    Play,
    Pause,
    Next,
    Previous,
    Seek {
        position_ms: u64,
    },
    Volume {
        volume: f64,
    },
    Select {
        index: usize,
        queue_version: u64,
        session: uuid::Uuid,
    },
    Add {
        id: String,
    },
    Shuffle {
        enabled: bool,
    },
    Repeat {
        mode: RepeatMode,
    },
}

async fn command(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Json(command): Json<Command>,
) -> Result<StatusCode, StatusCode> {
    let _guard = state.command_lock.lock().await;
    if !authorized(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    match command {
        Command::Play => {
            let snapshot = state.playback.snapshot();
            if snapshot.current.is_none() && !snapshot.queue.is_empty() {
                if !state
                    .playback
                    .seek_to_queue_version(0, Some(snapshot.queue_version), TrackLoad::Background)
                    .await
                {
                    return Err(StatusCode::CONFLICT);
                }
            } else if snapshot.current.is_some() {
                state.playback.resume_from_companion().await;
            }
        }
        Command::Pause => state.playback.pause().await,
        Command::Next => state.playback.next_with_load(TrackLoad::Background).await,
        Command::Previous => {
            state
                .playback
                .previous_with_load(TrackLoad::Background)
                .await
        }
        Command::Seek { position_ms } => {
            let snap = state.playback.snapshot();
            let position = if snap.duration_ms > 0 {
                position_ms.min(snap.duration_ms)
            } else {
                position_ms
            };
            state.playback.seek(Duration::from_millis(position)).await;
        }
        Command::Volume { volume } if (0.0..=1.0).contains(&volume) => {
            // An unplugged output falls back to LastWave's volume, as the snapshot does.
            let handled = match volume_output(&state.prefs) {
                Some(output) => system_volume::set_volume(&output, volume).await,
                None => false,
            };
            if !handled {
                state.output.set_volume(volume).await
            }
        }
        Command::Volume { .. } => return Err(StatusCode::BAD_REQUEST),
        Command::Select {
            index,
            queue_version,
            session,
        } => {
            if session != state.session
                || !state
                    .playback
                    .seek_to_queue_version(index, Some(queue_version), TrackLoad::Background)
                    .await
            {
                return Err(StatusCode::CONFLICT);
            }
        }
        Command::Add { id } => {
            let track = state
                .results
                .lock()
                .await
                .get(&id, Instant::now())
                .ok_or(StatusCode::CONFLICT)?;
            state.playback.add_to_queue(track).await;
        }
        Command::Shuffle { enabled } => {
            if state.playback.snapshot().shuffle_enabled != enabled {
                state.playback.toggle_shuffle().await;
            }
        }
        Command::Repeat { mode } => state.playback.set_repeat(mode).await,
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueUpdate {
    session: uuid::Uuid,
    queue_version: u64,
    items: Vec<QueueItem>,
    play: Option<PlayAt>,
    #[serde(default)]
    endless: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayAt {
    index: usize,
    #[serde(default)]
    position_ms: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum QueueItem {
    Keep { index: usize },
    New(PhoneTrack),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoneTrack {
    title: String,
    artist: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    artwork_url: String,
    #[serde(default)]
    video_id: String,
    #[serde(default)]
    duration_ms: i64,
    #[serde(default)]
    is_podcast: bool,
}

impl PhoneTrack {
    /// Metadata only: a phone can never make the desktop open a path or URL of its choosing.
    fn into_playable(self) -> Option<PlayableTrack> {
        let valid_id = self.video_id.is_empty()
            || (self.video_id.len() == 11
                && self
                    .video_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        if self.title.trim().is_empty() || !valid_id {
            return None;
        }
        Some(PlayableTrack {
            title: self.title,
            artist: self.artist,
            album: self.album,
            artwork_url: if self.artwork_url.starts_with("https://") {
                self.artwork_url
            } else {
                String::new()
            },
            video_id: self.video_id,
            duration_ms: self.duration_ms.max(0),
            is_podcast: self.is_podcast,
            ..Default::default()
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueueReply {
    queue_version: u64,
}

async fn replace_queue(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Json(update): Json<QueueUpdate>,
) -> Result<Json<QueueReply>, StatusCode> {
    let _guard = state.command_lock.lock().await;
    if !authorized(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if update.items.len() > MAX_QUEUE_TRACKS {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    if update.session != state.session {
        return Err(StatusCode::CONFLICT);
    }
    let entries = update
        .items
        .into_iter()
        .map(|item| match item {
            QueueItem::Keep { index } => Some(QueueEntry::Keep(index)),
            QueueItem::New(track) => track.into_playable().map(QueueEntry::New),
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(StatusCode::BAD_REQUEST)?;
    let play = update
        .play
        .map(|at| (at.index, Duration::from_millis(at.position_ms)));
    state
        .playback
        .replace_queue(update.queue_version, entries, play, update.endless)
        .await
        .map(|queue_version| Json(QueueReply { queue_version }))
        .ok_or(StatusCode::CONFLICT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_queue_accepts_metadata_but_never_a_playback_location() {
        let update: QueueUpdate = serde_json::from_str(
            r#"{"session":"00000000-0000-0000-0000-000000000000","queueVersion":3,
                "play":{"index":1},"items":[{"index":4},
                {"title":"Song","artist":"A","videoId":"dQw4w9WgXcQ",
                 "artworkUrl":"file:///etc/passwd","playbackUrl":"/etc/passwd"}]}"#,
        )
        .unwrap();
        let mut items = update.items.into_iter();
        assert!(matches!(items.next(), Some(QueueItem::Keep { index: 4 })));
        let Some(QueueItem::New(track)) = items.next() else {
            panic!("a row without an index is a new track");
        };
        let track = track.into_playable().unwrap();
        assert_eq!(track.video_id, "dQw4w9WgXcQ");
        assert!(track.playback_url.is_empty() && track.artwork_url.is_empty());

        let bad_id: PhoneTrack =
            serde_json::from_str(r#"{"title":"Song","artist":"A","videoId":"../../x"}"#).unwrap();
        assert!(bad_id.into_playable().is_none());
    }

    #[test]
    fn search_results_survive_other_searches_until_expired_or_evicted() {
        let now = Instant::now();
        let mut results = SearchResults::default();
        let track = PlayableTrack::new("Track", "Artist");
        results.remember(vec![("newer-query".into(), track.clone())], now);
        let later = now + Duration::from_secs(1);
        results.remember(vec![("slower-query".into(), track.clone())], later);
        assert!(results.get("newer-query", later).is_some());
        assert!(results.get("slower-query", later).is_some());

        let expired = now + SEARCH_RESULT_TTL;
        assert!(results.get("newer-query", expired).is_none());
        assert!(results.get("slower-query", expired).is_some());
        results.remember(
            (0..MAX_SEARCH_RESULTS)
                .map(|i| (i.to_string(), track.clone()))
                .collect(),
            expired,
        );
        assert_eq!(results.rows.len(), MAX_SEARCH_RESULTS);
        assert!(results.get("slower-query", expired).is_none());
        assert!(results.get("0", expired).is_some());
    }

    #[tokio::test]
    async fn running_socket_is_unavailable_after_an_address_change() {
        let address = Ipv4Addr::new(192, 168, 12, 15);
        let listener = Running {
            address: SocketAddrV4::new(address, PORT),
            pin: String::new(),
            handle: Handle::new(),
            task: tokio::spawn(std::future::pending()),
        };
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        assert!(listener.is_available(&[LanAddress { ip: address, mask, name: String::new() }]));
        assert!(!listener.is_available(&[LanAddress {
            ip: Ipv4Addr::new(192, 168, 12, 16),
            mask,
            name: String::new(),
        }]));
        listener.task.abort();
    }

    #[test]
    fn pairing_is_expiring_single_use_and_rotates_access() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let first = pairing.issue(now);
        assert!(pairing.redeem("wrong", now).is_none());
        let token = pairing.redeem(&first, now).unwrap();
        assert!(pairing.accepts(&token));
        assert!(pairing.redeem(&first, now).is_none());
        let replacement = pairing.issue(now);
        assert!(pairing.redeem(&replacement, now + PAIRING_TTL).is_none());
        let replacement = pairing.issue(now);
        let replacement_token = pairing.redeem(&replacement, now).unwrap();
        assert!(!pairing.accepts(&token));
        assert!(pairing.accepts(&replacement_token));
    }

    #[tokio::test]
    async fn tls_uses_the_persisted_desktop_identity() {
        let store = SecureStore::in_memory();
        let (tls, first_pin) = tls_identity(&store).unwrap();
        let (_, second_pin) = tls_identity(&store).unwrap();
        assert_eq!(first_pin, second_pin);
        let saved: Certificate = serde_json::from_str(&store.read(IDENTITY_KEY).unwrap()).unwrap();
        let der = URL_SAFE_NO_PAD.decode(saved.cert).unwrap();
        let listener = bind_listener(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let handle = Handle::new();
        let server = axum_server::from_tcp_rustls(listener, tls)
            .unwrap()
            .handle(handle.clone());
        let app = Router::new().route("/v1/state", get(|| async { StatusCode::NO_CONTENT }));
        let task = tokio::spawn(async move { server.serve(app.into_make_service()).await });
        let trusted = reqwest::Client::builder()
            .no_proxy()
            .resolve("lastwave-companion.local", address)
            .timeout(Duration::from_secs(5))
            .add_root_certificate(reqwest::Certificate::from_der(&der).unwrap())
            .build()
            .unwrap();
        let untrusted = reqwest::Client::builder()
            .no_proxy()
            .resolve("lastwave-companion.local", address)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let url = format!(
            "https://lastwave-companion.local:{}/v1/state",
            address.port()
        );
        let valid_response = trusted.get(&url).send().await;
        let invalid_response = untrusted.get(&url).send().await;
        handle.shutdown();
        task.await.unwrap().unwrap();
        assert_eq!(valid_response.unwrap().status(), StatusCode::NO_CONTENT);
        assert!(invalid_response.is_err());
    }

    #[test]
    fn resumes_only_on_the_network_the_user_chose() {
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        let lan = |name: &str, ip: [u8; 4], mask| LanAddress {
            ip: ip.into(),
            mask,
            name: name.into(),
        };
        let saved = Ipv4Addr::new(10, 1, 2, 3);
        let chosen = Some((mask, "Wi-Fi"));
        let current = lan("Wi-Fi", [10, 1, 2, 3], mask);
        let renewed = lan("Wi-Fi", [10, 1, 2, 7], mask);
        let vpn = lan("VPN", [10, 0, 0, 2], Ipv4Addr::new(255, 0, 0, 0));
        let others = [
            vpn,
            lan("Ethernet", [10, 1, 2, 8], mask),
            lan("Wi-Fi", [10, 1, 9, 3], mask),
            lan("Wi-Fi", [10, 1, 2, 9], Ipv4Addr::new(255, 255, 0, 0)),
        ];

        assert_eq!(resume_address(&others, saved, chosen), None);
        let mut addresses = others.to_vec();
        addresses.push(renewed.clone());
        assert_eq!(resume_address(&addresses, saved, chosen), Some(renewed.ip));
        addresses.push(current);
        assert_eq!(resume_address(&addresses, saved, chosen), Some(saved));

        // Saved by an older version: no network to compare a new address with.
        assert_eq!(resume_address(&[renewed], saved, None), None);
        assert_eq!(resume_address(&addresses, saved, None), Some(saved));
    }

    #[test]
    fn checks_the_chosen_interface_subnet() {
        let network = LanAddress {
            ip: Ipv4Addr::new(192, 168, 12, 15),
            mask: Ipv4Addr::new(255, 255, 255, 0),
            name: String::new(),
        };
        assert!(network.contains("192.168.12.8".parse().unwrap()));
        assert!(!network.contains("192.168.13.8".parse().unwrap()));
        assert!(!network.contains("127.0.0.1".parse().unwrap()));
        assert!(!network.contains("::ffff:192.168.12.8".parse().unwrap()));
    }

    #[test]
    fn accepts_tailscale_cgnat_interface_and_peers() {
        let network = LanAddress::from_interface(
            Ipv4Addr::new(100, 122, 124, 88),
            Ipv4Addr::new(255, 255, 255, 255),
            "tailscale0".into(),
        )
        .expect("tailscale CGNAT address should be accepted");
        assert!(network.contains("100.64.0.1".parse().unwrap()));
        assert!(network.contains("100.127.255.254".parse().unwrap()));
        assert!(!network.contains("100.63.255.255".parse().unwrap()));
        assert!(!network.contains("100.128.0.1".parse().unwrap()));
        assert!(!network.contains("192.168.50.75".parse().unwrap()));
        assert!(!network.contains("8.8.8.8".parse().unwrap()));
    }
}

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
        playback_service::{PlaybackService, TrackLoad},
    },
    integrations::search::search_repository::{SearchRepository, SearchTab},
    models::{
        player_state::PlayerSnapshot,
        stream_models::{PlayableTrack, RepeatMode},
    },
    storage::{prefs::Prefs, secure_store::SecureStore},
};

pub const BIND_PREF: &str = "lw_companion_bind_address";
pub const DISCOVERY_PREF: &str = "lw_companion_mdns_discovery";
pub const HANDOFF_PROTOCOL_VERSION: u32 = 1;
pub const MDNS_SERVICE_TYPE: &str = "_lastwave-companion._tcp.local.";
/// "mask|adapter name" of the address in [`BIND_PREF`].
pub const BIND_NETWORK_PREF: &str = "lw_companion_bind_network";
const IDENTITY_KEY: &str = "lastwave.companion_identity";
const TOKEN_KEY: &str = "lastwave.companion_token_hash";
pub(crate) const PORT: u16 = 47457;
const PAIRING_TTL: Duration = Duration::from_secs(120);
const SEARCH_RESULT_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_SEARCH_RESULTS: usize = 240;
const HANDOFF_BODY_LIMIT: usize = 2 * 1024 * 1024;
const MAX_HANDOFF_QUEUE_LEN: usize = 5000;
type SecretHash = [u8; 32];

pub const fn current_platform() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "linux"
    }
}

pub fn local_device_name() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(name) = std::str::from_utf8(&buf[..len]) {
                let trimmed = name.trim().trim_end_matches(".local");
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    "LastWave Desktop".to_string()
}

fn sanitize_mdns_label(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    let label = if trimmed.is_empty() { fallback } else { trimmed };
    label.chars().take(60).collect()
}

fn mdns_txt_properties(device_name: &str, port: u16) -> Vec<(&'static str, String)> {
    vec![
        ("deviceName", device_name.to_string()),
        ("platform", current_platform().to_string()),
        ("port", port.to_string()),
        ("protocolVersion", HANDOFF_PROTOCOL_VERSION.to_string()),
    ]
}

struct MdnsAdvertiser {
    daemon: mdns_sd::ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    fn start(address: SocketAddrV4, device_name: &str) -> Result<Self, String> {
        let daemon = mdns_sd::ServiceDaemon::new()
            .map_err(|e| format!("Could not start mDNS daemon: {e}"))?;
        let instance = device_name
            .trim()
            .chars()
            .take(60)
            .collect::<String>();
        let instance = if instance.is_empty() {
            "LastWave Desktop".to_string()
        } else {
            instance
        };
        let host_label = sanitize_mdns_label(device_name, "lastwave-desktop");
        let host_name = format!("{host_label}.local.");
        let props = mdns_txt_properties(&instance, address.port());
        let prop_refs: Vec<(&str, &str)> = props.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let service_info = mdns_sd::ServiceInfo::new(
            MDNS_SERVICE_TYPE,
            &instance,
            &host_name,
            IpAddr::V4(*address.ip()),
            address.port(),
            &prop_refs[..],
        )
        .map_err(|e| format!("Could not create mDNS service info: {e}"))?;
        let fullname = service_info.get_fullname().to_string();
        daemon
            .register(service_info)
            .map_err(|e| format!("Could not register mDNS service: {e}"))?;
        Ok(Self { daemon, fullname })
    }

    fn stop(self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[derive(Clone)]
struct LanAddress {
    ip: Ipv4Addr,
    mask: Ipv4Addr,
    name: String,
}

impl LanAddress {
    fn contains(&self, peer: IpAddr) -> bool {
        let IpAddr::V4(peer) = peer else { return false };
        let mask = u32::from(self.mask);
        peer.is_private() && (u32::from(peer) & mask) == (u32::from(self.ip) & mask)
    }
}

fn lan_addresses() -> Result<Vec<LanAddress>, String> {
    let mut addresses = if_addrs::get_if_addrs()
        .map_err(|e| format!("Could not list network addresses: {e}"))?
        .into_iter()
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(addr) if addr.ip.is_private() && !addr.netmask.is_unspecified() => {
                Some(LanAddress {
                    ip: addr.ip,
                    mask: addr.netmask,
                    name: interface.name,
                })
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
    mdns: Option<MdnsAdvertiser>,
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
    device_name: String,
    platform: &'static str,
    protocol_version: u32,
    handoff_ready: bool,
    discovery_enabled: bool,
    discovery_active: bool,
    discovery_service_type: &'static str,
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
        let discovery_active = running
            .as_ref()
            .filter(|running| running.is_available(&addresses))
            .is_some_and(|running| running.mdns.is_some());
        let paired = if listening.is_some() {
            self.pairing
                .lock()
                .map_err(|_| "Companion state unavailable")?
                .paired
                .is_some()
        } else {
            self.secure.read(TOKEN_KEY).is_some()
        };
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
            paired,
            device_name: local_device_name(),
            platform: current_platform(),
            protocol_version: HANDOFF_PROTOCOL_VERSION,
            handoff_ready: listening.is_some() && paired,
            discovery_enabled: self.prefs.get_bool(DISCOVERY_PREF).unwrap_or(false),
            discovery_active,
            discovery_service_type: MDNS_SERVICE_TYPE,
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
            if let Some(mdns) = previous.mdns {
                mdns.stop();
            }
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
            let mdns = if self.prefs.get_bool(DISCOVERY_PREF).unwrap_or(false) {
                match MdnsAdvertiser::start(address, &local_device_name()) {
                    Ok(advertiser) => Some(advertiser),
                    Err(err) => {
                        crate::storage::diagnostics_log::DiagnosticsLog::info(&format!(
                            "LAN companion mDNS unavailable: {err}"
                        ));
                        None
                    }
                }
            } else {
                None
            };
            *running = Some(Running {
                address,
                pin,
                handle,
                task,
                mdns,
            });
        }
        self.prefs.set_string(BIND_NETWORK_PREF, &saved_network);
        self.prefs.set_string(
            BIND_PREF,
            &address.map(|ip| ip.to_string()).unwrap_or_default(),
        );
        Ok(())
    }

    pub async fn set_discovery(&self, enabled: bool) -> Result<(), String> {
        self.prefs.set_bool(DISCOVERY_PREF, enabled);
        let mut running = self.running.lock().await;
        if let Some(current) = running.as_mut() {
            if enabled {
                if current.mdns.is_none() {
                    match MdnsAdvertiser::start(current.address, &local_device_name()) {
                        Ok(advertiser) => current.mdns = Some(advertiser),
                        Err(err) => {
                            crate::storage::diagnostics_log::DiagnosticsLog::info(&format!(
                                "LAN companion mDNS unavailable: {err}"
                            ));
                        }
                    }
                }
            } else if let Some(mdns) = current.mdns.take() {
                mdns.stop();
            }
        }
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
        .route("/v1/handoff/export", get(export_handoff))
        .route(
            "/v1/handoff/import",
            post(import_handoff).layer(DefaultBodyLimit::max(HANDOFF_BODY_LIMIT)),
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
    library_sync_enabled: bool,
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
        volume,
        ..
    } = state.playback.companion_snapshot();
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
            state.output.set_volume(volume).await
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
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPayload {
    pub protocol_version: u32,
    pub device_name: String,
    pub platform: String,
    pub current_track: Option<PlayableTrack>,
    pub queue: Vec<PlayableTrack>,
    pub current_index: i32,
    pub position_ms: u64,
    pub is_playing: bool,
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
}

fn window_queue(
    queue: &[PlayableTrack],
    current_index: i32,
    max_len: usize,
) -> (Vec<PlayableTrack>, i32) {
    if queue.len() <= max_len {
        return (queue.to_vec(), current_index);
    }
    if max_len == 0 {
        return (Vec::new(), -1);
    }
    if current_index >= 0 && (current_index as usize) < queue.len() {
        let anchor = current_index as usize;
        let half_before = max_len / 2;
        let start = anchor.saturating_sub(half_before).min(queue.len() - max_len);
        let end = start + max_len;
        (queue[start..end].to_vec(), (anchor - start) as i32)
    } else {
        (queue[..max_len].to_vec(), current_index)
    }
}

impl HandoffPayload {
    fn from_snapshot_bounded(
        snapshot: &PlayerSnapshot,
        device_name: String,
        platform: &'static str,
    ) -> Result<Self, StatusCode> {
        let mut limit = snapshot.queue.len().min(MAX_HANDOFF_QUEUE_LEN);
        loop {
            let (queue, current_index) =
                window_queue(snapshot.queue.as_ref(), snapshot.current_index, limit);
            let payload = Self {
                protocol_version: HANDOFF_PROTOCOL_VERSION,
                device_name: device_name.clone(),
                platform: platform.to_string(),
                current_track: snapshot.current.clone(),
                queue,
                current_index,
                position_ms: snapshot.position_ms,
                is_playing: snapshot.is_playing,
                shuffle: snapshot.shuffle_enabled,
                repeat_mode: snapshot.repeat_mode,
            };
            let encoded_len = serde_json::to_vec(&payload)
                .map(|b| b.len())
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            if encoded_len <= HANDOFF_BODY_LIMIT {
                return Ok(payload);
            }
            if limit <= 1 {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            limit = (limit / 2).max(1);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HandoffExportQuery {
    #[serde(default)]
    pause_source: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffImportResponse {
    pub ok: bool,
    pub applied_position_ms: u64,
}

fn track_is_valid(track: &PlayableTrack) -> bool {
    !track.title.trim().is_empty()
        && (!track.video_id.trim().is_empty() || !track.playback_url.trim().is_empty())
}

fn validate_handoff_payload(
    payload: &HandoffPayload,
) -> Result<(Vec<PlayableTrack>, usize, u64), &'static str> {
    if payload.protocol_version != HANDOFF_PROTOCOL_VERSION {
        return Err("Unsupported handoff protocol version");
    }
    if payload.queue.len() > MAX_HANDOFF_QUEUE_LEN {
        return Err("Handoff queue exceeds maximum length");
    }

    let (queue, index) = if !payload.queue.is_empty() {
        if payload.current_index < 0 || (payload.current_index as usize) >= payload.queue.len() {
            return Err("Handoff currentIndex is out of bounds");
        }
        (payload.queue.clone(), payload.current_index as usize)
    } else if let Some(track) = &payload.current_track {
        if payload.current_index != 0 && payload.current_index != -1 {
            return Err("Handoff currentIndex is out of bounds");
        }
        (vec![track.clone()], 0)
    } else {
        return Err("Handoff payload has no tracks");
    };

    if !queue.iter().all(track_is_valid) {
        return Err("Handoff queue contains an invalid track");
    }

    let track_duration_ms = queue[index].duration_ms.max(0) as u64;
    let clamped_position_ms = if track_duration_ms > 0 {
        payload.position_ms.min(track_duration_ms)
    } else {
        payload.position_ms
    };

    Ok((queue, index, clamped_position_ms))
}

async fn export_handoff(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<HandoffExportQuery>,
) -> Result<Json<HandoffPayload>, StatusCode> {
    let _guard = state.command_lock.lock().await;
    if !authorized(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let snapshot = state.playback.companion_snapshot();
    let payload = HandoffPayload::from_snapshot_bounded(
        &snapshot,
        local_device_name(),
        current_platform(),
    )?;
    if !payload.queue.is_empty() || payload.current_track.is_some() {
        validate_handoff_payload(&payload).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    }
    if query.pause_source && snapshot.is_playing {
        state.playback.pause().await;
    }
    Ok(Json(payload))
}

async fn import_handoff(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<HandoffPayload>,
) -> Result<Json<HandoffImportResponse>, StatusCode> {
    let _guard = state.command_lock.lock().await;
    if !authorized(&state, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let (queue, index, clamped_position_ms) =
        validate_handoff_payload(&payload).map_err(|_| StatusCode::BAD_REQUEST)?;
    let source_label = if payload.device_name.trim().is_empty() {
        "LAN handoff".to_string()
    } else {
        format!("Handoff from {}", payload.device_name.trim())
    };
    let applied_position_ms = state
        .playback
        .apply_handoff(
            queue,
            index,
            clamped_position_ms,
            payload.is_playing,
            payload.shuffle,
            payload.repeat_mode,
            source_label,
        )
        .await;
    Ok(Json(HandoffImportResponse {
        ok: true,
        applied_position_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
            mdns: None,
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

    fn sample_track(title: &str, video_id: &str, duration_ms: i64) -> PlayableTrack {
        PlayableTrack {
            title: title.to_string(),
            artist: "Sample Artist".to_string(),
            album: "Sample Album".to_string(),
            artwork_url: "https://example.com/art.jpg".to_string(),
            video_id: video_id.to_string(),
            duration_ms,
            ..Default::default()
        }
    }

    #[test]
    fn handoff_payload_round_trips_through_json_and_validates() {
        let first = sample_track("Track One", "vid-1", 180_000);
        let second = sample_track("Track Two", "vid-2", 240_000);
        let snapshot = PlayerSnapshot {
            current: Some(second.clone()),
            queue: Arc::new(vec![first.clone(), second.clone()]),
            current_index: 1,
            position_ms: 42_500,
            is_playing: true,
            shuffle_enabled: true,
            repeat_mode: RepeatMode::All,
            ..Default::default()
        };

        let payload =
            HandoffPayload::from_snapshot_bounded(&snapshot, "Desk".into(), "macos").unwrap();
        let encoded = serde_json::to_string(&payload).unwrap();
        let decoded: HandoffPayload = serde_json::from_str(&encoded).unwrap();

        assert_eq!(decoded, payload);
        assert_eq!(decoded.protocol_version, HANDOFF_PROTOCOL_VERSION);
        assert_eq!(decoded.device_name, "Desk");
        assert_eq!(decoded.platform, "macos");
        assert_eq!(decoded.current_index, 1);
        assert_eq!(decoded.position_ms, 42_500);
        assert!(decoded.is_playing);
        assert!(decoded.shuffle);
        assert_eq!(decoded.repeat_mode, RepeatMode::All);

        let (queue, index, pos) = validate_handoff_payload(&decoded).unwrap();
        assert_eq!(queue, vec![first, second]);
        assert_eq!(index, 1);
        assert_eq!(pos, 42_500);
    }

    #[test]
    fn handoff_validation_rejects_bad_version_empty_and_out_of_bounds() {
        let track = sample_track("Track One", "vid-1", 100_000);
        let base = HandoffPayload {
            protocol_version: HANDOFF_PROTOCOL_VERSION,
            device_name: "Phone".into(),
            platform: "linux".into(),
            current_track: Some(track.clone()),
            queue: vec![track],
            current_index: 0,
            position_ms: 15_000,
            is_playing: false,
            shuffle: false,
            repeat_mode: RepeatMode::Off,
        };

        let mut bad_version = base.clone();
        bad_version.protocol_version = 99;
        assert!(validate_handoff_payload(&bad_version).is_err());

        let mut zero_version = base.clone();
        zero_version.protocol_version = 0;
        assert!(validate_handoff_payload(&zero_version).is_err());

        let mut empty = base.clone();
        empty.queue.clear();
        empty.current_track = None;
        assert!(validate_handoff_payload(&empty).is_err());

        let mut negative_index = base.clone();
        negative_index.current_index = -1;
        assert!(validate_handoff_payload(&negative_index).is_err());

        let mut oob_index = base.clone();
        oob_index.current_index = 2;
        assert!(validate_handoff_payload(&oob_index).is_err());

        let mut missing_id = base.clone();
        missing_id.queue[0].video_id.clear();
        missing_id.queue[0].playback_url.clear();
        assert!(validate_handoff_payload(&missing_id).is_err());

        let mut empty_title = base.clone();
        empty_title.queue[0].title = "   ".into();
        assert!(validate_handoff_payload(&empty_title).is_err());
    }

    #[test]
    fn handoff_validation_handles_current_track_fallback_and_clamps_position() {
        let track = sample_track("Solo Track", "vid-solo", 60_000);
        let payload = HandoffPayload {
            protocol_version: HANDOFF_PROTOCOL_VERSION,
            device_name: "Laptop".into(),
            platform: "windows".into(),
            current_track: Some(track.clone()),
            queue: Vec::new(),
            current_index: 0,
            position_ms: 99_000,
            is_playing: true,
            shuffle: false,
            repeat_mode: RepeatMode::One,
        };

        let (queue, index, clamped) = validate_handoff_payload(&payload).unwrap();
        assert_eq!(queue, vec![track]);
        assert_eq!(index, 0);
        assert_eq!(clamped, 60_000);
    }

    #[test]
    fn mdns_helpers_sanitize_host_label_and_include_required_txt_fields() {
        assert_eq!(
            sanitize_mdns_label("My MacBook Pro (2026)!", "fallback"),
            "My-MacBook-Pro--2026"
        );
        assert_eq!(sanitize_mdns_label("!!!", "fallback"), "fallback");

        let props = mdns_txt_properties("Studio Mac", PORT);
        assert!(props.iter().any(|(k, v)| *k == "deviceName" && v == "Studio Mac"));
        assert!(props
            .iter()
            .any(|(k, v)| *k == "platform" && v == current_platform()));
        assert!(props
            .iter()
            .any(|(k, v)| *k == "port" && *v == PORT.to_string()));
        assert!(props
            .iter()
            .any(|(k, v)| *k == "protocolVersion" && *v == HANDOFF_PROTOCOL_VERSION.to_string()));
    }

    #[test]
    fn handoff_export_windows_large_queues_around_current_index() {
        let total = MAX_HANDOFF_QUEUE_LEN + 1000;
        let queue: Vec<PlayableTrack> = (0..total)
            .map(|i| sample_track(&format!("Track {i}"), &format!("vid-{i}"), 180_000))
            .collect();
        let current_idx = 4200usize;
        let snapshot = PlayerSnapshot {
            current: Some(queue[current_idx].clone()),
            queue: Arc::new(queue.clone()),
            current_index: current_idx as i32,
            position_ms: 33_000,
            is_playing: true,
            ..Default::default()
        };

        let payload =
            HandoffPayload::from_snapshot_bounded(&snapshot, "Desk".into(), "macos").unwrap();
        assert!(payload.queue.len() <= MAX_HANDOFF_QUEUE_LEN);
        let encoded = serde_json::to_vec(&payload).unwrap();
        assert!(encoded.len() <= HANDOFF_BODY_LIMIT);
        let idx = payload.current_index as usize;
        assert_eq!(payload.queue[idx], queue[current_idx]);
        assert_eq!(payload.current_track.as_ref(), Some(&queue[current_idx]));
        let (_, validated_idx, validated_pos) = validate_handoff_payload(&payload).unwrap();
        assert_eq!(validated_idx, idx);
        assert_eq!(validated_pos, 33_000);
    }

    #[test]
    fn handoff_export_shrinks_window_to_fit_body_limit() {
        let big_url = "https://example.com/".to_string() + &"a".repeat(8 * 1024);
        let queue: Vec<PlayableTrack> = (0..400)
            .map(|i| {
                let mut t = sample_track(&format!("Big {i}"), &format!("big-{i}"), 200_000);
                t.artwork_url = big_url.clone();
                t
            })
            .collect();
        let current_idx = 250usize;
        let snapshot = PlayerSnapshot {
            current: Some(queue[current_idx].clone()),
            queue: Arc::new(queue.clone()),
            current_index: current_idx as i32,
            position_ms: 10_000,
            is_playing: false,
            ..Default::default()
        };

        let payload =
            HandoffPayload::from_snapshot_bounded(&snapshot, "Desk".into(), "macos").unwrap();
        assert!(payload.queue.len() < queue.len());
        let encoded = serde_json::to_vec(&payload).unwrap();
        assert!(encoded.len() <= HANDOFF_BODY_LIMIT);
        let idx = payload.current_index as usize;
        assert_eq!(payload.queue[idx], queue[current_idx]);
        assert!(validate_handoff_payload(&payload).is_ok());
    }
}

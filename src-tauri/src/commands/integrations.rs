//! Tauri IPC command handlers for all `integrations/` services.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::commands::state::AppState;
use crate::extractor::innertube_api::{
    InnerTubeMusicApi, YouTubeMusicEntity, YouTubeMusicTrack,
};
use crate::integrations::artwork::animated_artwork_service::AnimatedArtworkQuery;
use crate::integrations::artwork::official_artwork_service::OfficialArtworkResult;
use crate::integrations::artwork::AnimatedArtwork;
use crate::integrations::feed::feed_repository::{FeedData, GeneratedTrack};
use crate::integrations::feed::genre_browse::fetch_genre_tracks;
use crate::integrations::home::home_providers::{
    load_home_feed, load_new_albums, load_personal_mix,
};
use crate::integrations::importers::playlist_file::{
    export_playlist_csv, export_playlist_m3u, PlaylistFileRow,
};
use crate::integrations::importers::playlist_import::{
    import_preview_with, preview_playlist_file_with, preview_playlist_link_with, BoxFuture,
    PlaylistImportPreview, PlaylistTrackSource, ResolvedPlaylist, ResolvedTrack,
};
use crate::integrations::importers::playlist_link::{detect_playlist_link, PlaylistLinkSource};
use crate::integrations::jam::jam_client::{JamController, JamSnapshot, JamTrack};
use crate::integrations::lastfm::auth_repository::{AuthState, WebAuthHandshake};
use crate::integrations::lastfm::profile_providers::fetch_user_profile_stats;
use crate::integrations::podcasts::podcast_repository::{
    PodcastApiError, PodcastRepository, PodcastTubeClient,
};
use crate::integrations::scrobblers::extra_scrobblers::Listen;
use crate::integrations::scrobblers::scrobbler_session::{
    resolve_active_scrobbler_session, ScrobblerBackendsState, ScrobblerSession,
};
use crate::integrations::search::search_repository::{
    SearchResultItem, SearchSuggestion, SearchTab,
};
use crate::integrations::spotify::spotify_api::{
    SpotifyCanvasResult, SpotifyHomeSection, SpotifyPlaylistContent, SpotifyPlaylistSummary,
    SpotifyTrackRow,
};
use crate::integrations::spotify::spotify_auth::SpotifySessionCheck;
use crate::integrations::stats::stats_providers::{
    compute_listening_stats, ListeningStatsData, StatsPeriod,
};
use crate::integrations::updates::update_service::AppUpdateInfo;
use crate::models::lastfm_home_models::{HomeStats, HomeTrack, TopAlbumItem, TopArtistItem};
use crate::models::lyrics_models::LyricsResult;
use crate::models::player_state::PlayerSnapshot;
use crate::models::podcast_models::{
    PodcastEpisode, PodcastEpisodePage, PodcastShelf, PodcastShowPage,
};
use crate::storage::home_snapshot::{PersonalMixData, SnapshotCodec, SwrState};
use crate::storage::lastfm_snapshot::{
    last_fm_cache_key, HomeTracksSnapshotCodec, CACHE_GROUP_LASTFM,
};
use crate::storage::playlists::SavedPlaylist;

// Adapters for trait-object repositories

struct TubePlaylistSource(Arc<InnerTubeMusicApi>);

impl PlaylistTrackSource for TubePlaylistSource {
    fn fetch_playlist<'a>(&'a self, id_or_url: &'a str) -> BoxFuture<'a, Option<ResolvedPlaylist>> {
        Box::pin(async move {
            let res = self.0.fetch_playlist(id_or_url, None).await?;
            Some(ResolvedPlaylist {
                title: res.title,
                tracks: res
                    .tracks
                    .into_iter()
                    .map(|t| ResolvedTrack {
                        title: t.title,
                        artist: t.artist,
                        artwork_url: t.artwork_url,
                        video_id: t.video_id,
                        album: t.album,
                        duration_seconds: t.duration_seconds,
                    })
                    .collect(),
            })
        })
    }

    fn find_match<'a>(
        &'a self,
        title: &'a str,
        artist: &'a str,
    ) -> BoxFuture<'a, Option<ResolvedTrack>> {
        Box::pin(async move {
            let empty = HashSet::new();
            let t = self.0.find_best_match_or_null(title, artist, &empty).await?;
            Some(ResolvedTrack {
                title: t.title,
                artist: t.artist,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                album: t.album,
                duration_seconds: t.duration_seconds,
            })
        })
    }

    fn fetch_song<'a>(&'a self, video_id: &'a str) -> BoxFuture<'a, Option<ResolvedTrack>> {
        Box::pin(async move {
            let t = self.0.fetch_song_details(video_id).await?;
            Some(ResolvedTrack {
                title: t.title,
                artist: t.artist,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                album: t.album,
                duration_seconds: t.duration_seconds,
            })
        })
    }
}

struct TubePodcastClient(Arc<InnerTubeMusicApi>);

impl PodcastTubeClient for TubePodcastClient {
    fn fetch_podcast_home(
        &self,
    ) -> crate::integrations::podcasts::podcast_repository::BoxFuture<
        '_,
        Result<Vec<PodcastShelf>, PodcastApiError>,
    > {
        Box::pin(async move {
            self.0
                .fetch_podcast_home()
                .await
                .map_err(|e| {
                    let code = match e {
                        crate::extractor::innertube_api::InnerTubeError::Http(c) => Some(c),
                        _ => None,
                    };
                    PodcastApiError::new(code, e.to_string())
                })
        })
    }

    fn search_podcast_episodes<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> crate::integrations::podcasts::podcast_repository::BoxFuture<
        'a,
        Result<Vec<PodcastEpisode>, PodcastApiError>,
    > {
        Box::pin(async move { Ok(self.0.search_podcast_episodes(query, limit).await) })
    }

    fn fetch_podcast_show<'a>(
        &'a self,
        show_id: &'a str,
    ) -> crate::integrations::podcasts::podcast_repository::BoxFuture<
        'a,
        Result<Option<PodcastShowPage>, PodcastApiError>,
    > {
        Box::pin(async move {
            self.0
                .fetch_podcast_show(show_id)
                .await
                .map_err(|e| {
                    let code = match e {
                        crate::extractor::innertube_api::InnerTubeError::Http(c) => Some(c),
                        _ => None,
                    };
                    PodcastApiError::new(code, e.to_string())
                })
        })
    }

    fn fetch_podcast_show_continuation<'a>(
        &'a self,
        show_id: &'a str,
        continuation: &'a str,
        show_title: Option<&'a str>,
    ) -> crate::integrations::podcasts::podcast_repository::BoxFuture<
        'a,
        Result<PodcastEpisodePage, PodcastApiError>,
    > {
        Box::pin(async move {
            self.0
                .fetch_podcast_show_continuation(show_id, continuation, show_title)
                .await
                .map_err(|e| {
                    let code = match e {
                        crate::extractor::innertube_api::InnerTubeError::Http(c) => Some(c),
                        _ => None,
                    };
                    PodcastApiError::new(code, e.to_string())
                })
        })
    }
}

fn podcast_repo(state: &AppState) -> PodcastRepository {
    PodcastRepository::new(
        Arc::new(TubePodcastClient(Arc::clone(&state.tube))),
        Arc::clone(&state.db),
        Arc::clone(&state.prefs),
    )
}

// Lyrics commands

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsPartialEvent {
    pub track_id: String,
    pub request_id: String,
    pub result: LyricsResult,
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn lyrics_fetch(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    title: String,
    artist: String,
    album: String,
    duration_seconds: Option<i64>,
    force_refresh: bool,
    word_by_word: bool,
    video_id: Option<String>,
    preferred_provider_id: String,
    exclude_provider_ids: Vec<String>,
    track_id: Option<String>,
    request_id: Option<String>,
) -> Result<LyricsResult, String> {
    use tauri::Emitter;
    let tid = track_id.unwrap_or_default();
    // Local and downloaded songs: online lyrics first (better timing, word sync); lyrics beside or
    // inside the file are the offline fallback. A local track's id is its path; a download is
    // found by title/artist.
    let local_path = if std::path::Path::new(&tid).is_file() {
        Some(tid.clone())
    } else {
        state.downloads.local_path_for(&title, &artist)
    };
    let excludes: HashSet<String> = exclude_provider_ids.into_iter().collect();
    let rid = request_id.unwrap_or_default();
    let emit_app = app.clone();
    let online = state
        .lyrics_repo
        .get_lyrics_with_partials(
            &title,
            &artist,
            &album,
            duration_seconds,
            force_refresh,
            word_by_word,
            video_id.as_deref(),
            &preferred_provider_id,
            &excludes,
            move |partial| {
                if !tid.is_empty() && !partial.is_empty() {
                    let _ = emit_app.emit(
                        "lyrics-partial",
                        LyricsPartialEvent {
                            track_id: tid.clone(),
                            request_id: rid.clone(),
                            result: partial,
                        },
                    );
                }
            },
        )
        .await;
    if local_path.is_none() && state.prefs.contribute_lyrics() {
        crate::integrations::lyrics::lyrics_collector::offer(&title, &artist, &album, duration_seconds, &online);
    }
    if online.is_empty() {
        if let Some(res) = local_path
            .as_deref()
            .and_then(crate::integrations::lyrics::local_lyrics::read_local_lyrics)
        {
            return Ok(res);
        }
    }
    Ok(online)
}

#[tauri::command]
pub async fn lyrics_fetch_provider(
    state: State<'_, AppState>,
    provider_id: String,
    title: String,
    artist: String,
    album: String,
    duration_seconds: Option<i64>,
    video_id: Option<String>,
) -> Result<Option<LyricsResult>, String> {
    Ok(state
        .lyrics_repo
        .fetch_from_provider(
            &provider_id,
            &title,
            &artist,
            &album,
            duration_seconds,
            video_id.as_deref(),
        )
        .await)
}

#[tauri::command]
pub async fn lyrics_translate(
    state: State<'_, AppState>,
    track_key: String,
    target: String,
    lines: Vec<String>,
) -> Result<Vec<Option<String>>, String> {
    Ok(state.lyrics_translator.translate(&track_key, &target, &lines).await)
}

#[tauri::command]
pub async fn lyrics_romanize(
    state: State<'_, AppState>,
    track_key: String,
    lines: Vec<String>,
) -> Result<Vec<Option<String>>, String> {
    Ok(state.lyrics_translator.romanize(&track_key, &lines).await)
}

#[tauri::command]
pub fn lyrics_get_offset(state: State<'_, AppState>, track_key: String) -> i64 {
    state.prefs.get_lyrics_offset(&track_key)
}

#[tauri::command]
pub fn lyrics_set_offset(state: State<'_, AppState>, track_key: String, offset_ms: i64) {
    state.prefs.set_lyrics_offset(&track_key, offset_ms);
}

#[tauri::command]
pub fn lyrics_reset_offset(state: State<'_, AppState>, track_key: String) {
    state.prefs.reset_lyrics_offset(&track_key);
}

// Last.fm & Extra Scrobblers commands

#[tauri::command]
pub async fn lastfm_auth_state(state: State<'_, AppState>) -> Result<AuthState, String> {
    Ok(state.auth_repo.state().await)
}

#[tauri::command]
pub async fn lastfm_enter_guest_mode(state: State<'_, AppState>) -> Result<(), String> {
    state.auth_repo.enter_guest_mode().await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_begin_web_auth(
    state: State<'_, AppState>,
) -> Result<WebAuthHandshake, String> {
    state
        .auth_repo
        .begin_web_auth()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn lastfm_complete_web_auth(
    state: State<'_, AppState>,
    token: String,
) -> Result<(), String> {
    state
        .auth_repo
        .complete_web_auth(&token)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn lastfm_save_custom_keys(
    state: State<'_, AppState>,
    api_key: String,
    api_secret: String,
) -> Result<(), String> {
    state
        .auth_repo
        .save_custom_keys(&api_key, &api_secret)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn lastfm_clear_custom_keys(state: State<'_, AppState>) -> Result<(), String> {
    state.auth_repo.clear_custom_keys().await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_sign_out(state: State<'_, AppState>) -> Result<(), String> {
    state.auth_repo.sign_out().await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_clear_error(state: State<'_, AppState>) -> Result<(), String> {
    state.auth_repo.clear_error().await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_scrobble_now_playing(
    state: State<'_, AppState>,
    artist: String,
    track: String,
    album: Option<String>,
) -> Result<(), String> {
    state
        .scrobbler
        .update_now_playing(&artist, &track, album.as_deref().unwrap_or(""))
        .await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_scrobble_track(
    state: State<'_, AppState>,
    artist: String,
    track: String,
    timestamp: i64,
    album: Option<String>,
) -> Result<(), String> {
    state
        .scrobbler
        .scrobble(&artist, &track, album.as_deref().unwrap_or(""), timestamp)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn lastfm_set_loved(
    state: State<'_, AppState>,
    artist: String,
    track: String,
    loved: bool,
) -> Result<bool, String> {
    Ok(state.scrobbler.set_loved(&artist, &track, loved).await)
}

#[tauri::command]
pub async fn lastfm_queued_count(state: State<'_, AppState>) -> Result<usize, String> {
    Ok(state.scrobbler.queued_count().await)
}

#[tauri::command]
pub async fn lastfm_recent_tracks(
    state: State<'_, AppState>,
    username: Option<String>,
    limit: usize,
    page: usize,
) -> Result<Vec<HomeTrack>, String> {
    state
        .lastfm_home
        .fetch_recent_tracks(username.as_deref(), limit, page)
        .await
        .map_err(|e| e.to_string())
}

const SCROBBLER_RECENT_TTL_MS: i64 = 5 * 60 * 1000;

#[tauri::command]
pub async fn scrobbler_swr_recent_tracks(
    state: State<'_, AppState>,
    limit: Option<usize>,
    force_fresh: Option<bool>,
) -> Result<Vec<HomeTrack>, String> {
    let auth = state.auth_repo.state().await;
    let lb_user = state.prefs.listen_brainz_user();
    let lf_user = state.prefs.libre_fm_user();
    let backends = ScrobblerBackendsState {
        lastfm_signed_in: auth.status
            == crate::integrations::lastfm::auth_repository::AuthStatus::SignedIn
            && !auth.username.trim().is_empty(),
        lastfm_username: auth.username.clone(),
        listenbrainz_connected: !state.prefs.listen_brainz_token().trim().is_empty()
            && !lb_user.trim().is_empty(),
        listenbrainz_username: lb_user,
        listenbrainz_profile_url: None,
        librefm_connected: !state.prefs.libre_fm_session().trim().is_empty()
            && !lf_user.trim().is_empty(),
        librefm_username: lf_user,
        librefm_profile_url: None,
    };
    let session = resolve_active_scrobbler_session(&backends, &state.prefs);
    let Some(kind) = session.kind else {
        return Ok(Vec::new());
    };

    let limit = limit.unwrap_or(100).clamp(1, 200);
    let force = force_fresh.unwrap_or(false);
    let scope = session.cache_scope();
    let cache_key = last_fm_cache_key("recent", &scope, None, &limit.to_string());
    let codec = HomeTracksSnapshotCodec;

    let cached_entry = cache_key
        .as_deref()
        .and_then(|k| state.db.cache_get(k, None));
    if !force {
        if let Some(ref entry) = cached_entry {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if now_ms.saturating_sub(entry.saved_at_ms) <= SCROBBLER_RECENT_TTL_MS {
                if let Some(tracks) = codec.decode(&entry.value) {
                    return Ok(tracks);
                }
            }
        }
    }

    match state
        .lastfm_home
        .fetch_recent_tracks_for(kind, None, limit, 1)
        .await
    {
        Ok(tracks) => {
            if let Some(k) = cache_key.as_deref() {
                if !tracks.is_empty() {
                    state
                        .db
                        .cache_put(k, CACHE_GROUP_LASTFM, &codec.encode(&tracks), None);
                }
            }
            Ok(tracks)
        }
        Err(err) => {
            if let Some(entry) = cached_entry {
                if let Some(tracks) = codec.decode(&entry.value) {
                    return Ok(tracks);
                }
            }
            Err(err.to_string())
        }
    }
}

#[tauri::command]
pub async fn lastfm_stats(
    state: State<'_, AppState>,
    username: Option<String>,
) -> Result<HomeStats, String> {
    state
        .lastfm_home
        .fetch_stats(username.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn lastfm_top_tracks(
    state: State<'_, AppState>,
    username: Option<String>,
    period: String,
    limit: usize,
) -> Result<Vec<HomeTrack>, String> {
    state
        .lastfm_home
        .fetch_top_tracks(username.as_deref(), &period, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn lastfm_top_artists(
    state: State<'_, AppState>,
    username: Option<String>,
    period: String,
    limit: usize,
) -> Result<Vec<TopArtistItem>, String> {
    Ok(state
        .lastfm_home
        .fetch_top_artists(username.as_deref(), &period, limit)
        .await)
}

#[tauri::command]
pub async fn lastfm_top_albums(
    state: State<'_, AppState>,
    username: Option<String>,
    period: String,
    limit: usize,
) -> Result<Vec<TopAlbumItem>, String> {
    Ok(state
        .lastfm_home
        .fetch_top_albums(username.as_deref(), &period, limit)
        .await)
}

#[tauri::command]
pub async fn lastfm_profile_stats(
    state: State<'_, AppState>,
    username: Option<String>,
) -> Result<HomeStats, String> {
    fetch_user_profile_stats(&state.lastfm_home, &ScrobblerSession::none(), username.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn extra_scrobblers_connect_listenbrainz(
    state: State<'_, AppState>,
    token: String,
    server: String,
) -> Result<Option<String>, String> {
    Ok(state.listen_brainz.connect(&token, &server).await)
}

#[tauri::command]
pub fn extra_scrobblers_disconnect_listenbrainz(state: State<'_, AppState>) {
    state.listen_brainz.disconnect();
}

#[tauri::command]
pub async fn extra_scrobblers_connect_librefm(
    state: State<'_, AppState>,
    username: String,
    password: String,
    server: String,
) -> Result<Option<String>, String> {
    Ok(state.libre_fm.connect(&username, &password, &server).await)
}

#[tauri::command]
pub fn extra_scrobblers_disconnect_librefm(state: State<'_, AppState>) {
    state.libre_fm.disconnect();
}

#[tauri::command]
pub async fn extra_scrobblers_submit(
    state: State<'_, AppState>,
    artist: String,
    track: String,
    album: Option<String>,
    timestamp: i64,
) -> Result<(), String> {
    let listen = Listen::new(artist, track, album.unwrap_or_default(), timestamp);
    state.extra_scrobblers.submit_and_wait(listen).await;
    Ok(())
}

// Discord Presence commands

#[tauri::command]
pub async fn discord_presence_update(
    state: State<'_, AppState>,
    snapshot: PlayerSnapshot,
) -> Result<(), String> {
    state.discord_presence.on_snapshot(snapshot).await;
    Ok(())
}

#[tauri::command]
pub async fn discord_presence_shutdown(state: State<'_, AppState>) -> Result<(), String> {
    state.discord_presence.shutdown().await;
    Ok(())
}

// Jam commands

#[tauri::command]
pub async fn jam_snapshot(state: State<'_, AppState>) -> Result<JamSnapshot, String> {
    Ok(state.jam.snapshot().await)
}

#[tauri::command]
pub async fn jam_create_room(
    state: State<'_, AppState>,
    display_name: String,
    collaborative: bool,
    browser_guests: bool,
) -> Result<(), String> {
    state
        .jam
        .create_room(&display_name, collaborative, browser_guests)
        .await;
    Ok(())
}

#[tauri::command]
pub async fn jam_join_room(
    state: State<'_, AppState>,
    room_code: String,
    display_name: String,
) -> Result<(), String> {
    state.jam.join_room(&room_code, &display_name).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_leave(state: State<'_, AppState>) -> Result<(), String> {
    state.jam.leave().await;
    Ok(())
}

#[tauri::command]
pub async fn jam_send_chat(
    state: State<'_, AppState>,
    text: String,
    reply_to_id: Option<String>,
) -> Result<(), String> {
    state.jam.send_chat(&text, reply_to_id.as_deref()).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_grant_host(
    state: State<'_, AppState>,
    user_id: String,
) -> Result<(), String> {
    state.jam.grant_host(&user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_revoke_host(
    state: State<'_, AppState>,
    user_id: String,
) -> Result<(), String> {
    state.jam.revoke_host(&user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_transfer_admin(
    state: State<'_, AppState>,
    user_id: String,
) -> Result<(), String> {
    state.jam.transfer_admin(&user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_broadcast_queue(
    state: State<'_, AppState>,
    queue: Vec<JamTrack>,
) -> Result<(), String> {
    state.jam.broadcast_queue(queue).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_set_web_guests(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    state.jam.set_web_guests(enabled).await;
    Ok(())
}

#[tauri::command]
pub async fn jam_room_counts(
    state: State<'_, AppState>,
) -> Result<HashMap<String, i64>, String> {
    Ok(state.jam.fetch_room_counts().await)
}

#[tauri::command]
pub fn jam_parse_code(raw: String) -> String {
    JamController::parse_code(&raw)
}

#[tauri::command]
pub fn jam_invite_link(state: State<'_, AppState>, code: String) -> String {
    state.jam.invite_link(&code)
}

#[tauri::command]
pub async fn jam_clear_notice(state: State<'_, AppState>) -> Result<(), String> {
    state.jam.clear_notice().await;
    Ok(())
}

#[tauri::command]
pub async fn jam_on_player_snapshot(
    state: State<'_, AppState>,
    previous: Option<PlayerSnapshot>,
    next: PlayerSnapshot,
) -> Result<(), String> {
    state
        .jam_sync
        .on_player_snapshot(previous.as_ref(), &next)
        .await;
    Ok(())
}

// Spotify commands

#[tauri::command]
pub async fn spotify_connected(state: State<'_, AppState>) -> Result<bool, String> {
    Ok(state.spotify_auth.connected().await)
}

#[tauri::command]
pub async fn spotify_connect_sp_dc(
    state: State<'_, AppState>,
    raw: String,
) -> Result<SpotifySessionCheck, String> {
    Ok(state.spotify_auth.connect_with_sp_dc(&raw).await)
}

#[tauri::command]
pub async fn spotify_disconnect(state: State<'_, AppState>) -> Result<(), String> {
    state.spotify_auth.disconnect().await;
    Ok(())
}

#[tauri::command]
pub async fn spotify_verify(state: State<'_, AppState>) -> Result<SpotifySessionCheck, String> {
    Ok(state.spotify_auth.verify().await)
}

#[tauri::command]
pub async fn spotify_user_playlists(
    state: State<'_, AppState>,
) -> Result<Vec<SpotifyPlaylistSummary>, String> {
    Ok(state.spotify_api.user_playlists().await)
}

#[tauri::command]
pub async fn spotify_playlist(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<SpotifyPlaylistContent>, String> {
    Ok(state.spotify_api.playlist(&id).await)
}

#[tauri::command]
pub async fn spotify_home(
    state: State<'_, AppState>,
) -> Result<Vec<SpotifyHomeSection>, String> {
    Ok(state.spotify_api.home().await)
}

#[tauri::command]
pub async fn spotify_song_radio(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    duration_ms: i64,
) -> Result<Vec<SpotifyTrackRow>, String> {
    Ok(state
        .spotify_api
        .song_radio(&title, &artist, duration_ms)
        .await)
}

#[tauri::command]
pub async fn spotify_canvas(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    duration_ms: i64,
    album: Option<String>,
) -> Result<SpotifyCanvasResult, String> {
    Ok(state
        .spotify_api
        .canvas(&title, &artist, duration_ms, album.as_deref())
        .await)
}

// Podcasts commands

#[tauri::command]
pub async fn podcasts_home(
    state: State<'_, AppState>,
    force: bool,
) -> Result<Vec<PodcastShelf>, String> {
    podcast_repo(&state)
        .home(force)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn podcasts_show(
    state: State<'_, AppState>,
    show_id: String,
    force: bool,
) -> Result<Option<PodcastShowPage>, String> {
    podcast_repo(&state)
        .show(&show_id, force)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn podcasts_more(
    state: State<'_, AppState>,
    show_id: String,
    continuation: Option<String>,
) -> Result<PodcastEpisodePage, String> {
    podcast_repo(&state)
        .more(&show_id, continuation.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn podcasts_search(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<PodcastEpisode>, String> {
    podcast_repo(&state)
        .search(&query)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn podcasts_remember(state: State<'_, AppState>, episode: PodcastEpisode) {
    podcast_repo(&state).remember(&episode);
}

#[tauri::command]
pub fn podcasts_resume_ms(state: State<'_, AppState>, video_id: String) -> i64 {
    podcast_repo(&state).resume_ms(&video_id)
}

// Playlist Importer commands

#[tauri::command]
pub async fn playlist_preview_link(
    state: State<'_, AppState>,
    raw_link: String,
) -> Result<PlaylistImportPreview, String> {
    let source = TubePlaylistSource(Arc::clone(&state.tube));
    preview_playlist_link_with(&source, &state.http, &raw_link, Duration::from_secs(15))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn playlist_preview_file(
    state: State<'_, AppState>,
    bytes: Vec<u8>,
    filename: String,
) -> Result<PlaylistImportPreview, String> {
    let source = TubePlaylistSource(Arc::clone(&state.tube));
    preview_playlist_file_with(&source, &bytes, &filename)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn playlist_import_preview(
    state: State<'_, AppState>,
    preview: PlaylistImportPreview,
) -> Result<SavedPlaylist, String> {
    import_preview_with(state.playlists.as_ref(), &preview).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn playlist_export_csv(rows: Vec<PlaylistFileRow>) -> String {
    export_playlist_csv(&rows)
}

#[tauri::command]
pub fn playlist_export_m3u(title: String, rows: Vec<PlaylistFileRow>) -> String {
    export_playlist_m3u(&title, &rows)
}

#[tauri::command]
pub fn playlist_detect_link(raw: String) -> Option<PlaylistLinkSource> {
    detect_playlist_link(&raw)
}

// Artwork commands

#[tauri::command]
pub async fn artwork_resolve_track(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    album: Option<String>,
    verified: Option<bool>,
) -> Result<Option<OfficialArtworkResult>, String> {
    if verified.unwrap_or(false) {
        return Ok(state.official_artwork
            .resolve_verified_cover(&title, &artist, album.as_deref().unwrap_or(""))
            .await);
    }
    // A cover found before (official or YouTube Music) is reused without any network request.
    if let Some(known) = state.official_artwork.peek_display_track(&title, &artist).await {
        return Ok(Some(known));
    }
    if let Some(hit) = state
        .official_artwork
        .resolve_official_artwork(&title, &artist, album.as_deref().unwrap_or(""))
        .await
    {
        return Ok(Some(hit));
    }
    // No catalog has it (e.g. lossless tracks of Indian indie releases): use YouTube Music's cover.
    let found = state
        .tube
        .search_songs(&format!("{artist} {title}"), 10)
        .await
        .unwrap_or_default();
    Ok(state
        .official_artwork
        .remember_youtube_cover(&title, &artist, found.into_iter().map(|t| (t.title, t.artist, t.artwork_url)))
        .await)
}

#[tauri::command]
pub async fn artwork_resolve_album(
    state: State<'_, AppState>,
    album: String,
    artist: String,
) -> Result<Option<OfficialArtworkResult>, String> {
    Ok(state
        .official_artwork
        .resolve_album_artwork(&album, &artist)
        .await)
}

#[tauri::command]
pub async fn artwork_resolve_artist(
    state: State<'_, AppState>,
    artist: String,
) -> Result<Option<OfficialArtworkResult>, String> {
    Ok(state.official_artwork.resolve_artist_artwork(&artist).await)
}

#[tauri::command]
pub async fn artwork_lookup_animated(
    state: State<'_, AppState>,
    artist: String,
    album: String,
    title: String,
) -> Result<Option<AnimatedArtwork>, String> {
    let query = AnimatedArtworkQuery::new(artist, album, title);
    let Some(mut artwork) = state.animated_artwork.lookup(&query).await else {
        crate::storage::diagnostics_log::DiagnosticsLog::info(&format!(
            "animated-artwork: no matching clip artist={:?} album={:?} title={:?}",
            query.artist, query.album, query.title,
        ));
        return Ok(None);
    };
    crate::storage::diagnostics_log::DiagnosticsLog::info(&format!(
        "animated-artwork: resolved via {:?} artist={:?} album={:?} title={:?}",
        artwork.source, query.artist, query.album, query.title,
    ));
    artwork.url = prepare_animated_artwork_video(&state, &artwork.url).await;
    if let Some(fallback) = artwork.fallback_url.as_mut() {
        *fallback = prepare_animated_artwork_video(&state, fallback).await;
    }
    Ok(Some(artwork))
}

// Use the same range-capable local delivery as music videos. A browser <video>
// cannot send the provider's required Origin/Referer/User-Agent headers.
async fn prepare_animated_artwork_video(state: &AppState, url: &str) -> String {
    // Disk cache entries may still hold HLS URLs from earlier lookups. Resolve
    // them on delivery too, rather than handing a playlist to Chromium's video.
    let playable = state.animated_artwork.resolve_playable_if_needed(url).await;
    if !crate::integrations::artwork::animated_artwork_service::CanvasDiskCache::is_cacheable_mp4(&playable) {
        return playable;
    }
    crate::integrations::addons::local_media_server::LocalMediaServer::global()
        .url_for_video(
            state.http.clone(),
            &playable,
            "video/mp4",
            crate::integrations::artwork::animated_artwork_service::headers_for_animated_artwork_url(&playable),
        )
        .await
        .unwrap_or(playable)
}

#[tauri::command]
pub async fn artwork_lookup_artist_banner(
    state: State<'_, AppState>,
    artist: String,
    track_titles: Vec<String>,
) -> Result<Option<String>, String> {
    let Some(url) = state.animated_artwork.lookup_artist_banner(&artist, &track_titles).await else {
        return Ok(None);
    };
    Ok(Some(prepare_animated_artwork_video(&state, &url).await))
}

// Home, Feed, Search, Stats, Updates commands

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalMixResponse {
    pub seed: GeneratedTrack,
    pub tracks: Vec<GeneratedTrack>,
}

impl From<PersonalMixData> for PersonalMixResponse {
    fn from(m: PersonalMixData) -> Self {
        Self {
            seed: m.seed,
            tracks: m.tracks,
        }
    }
}

#[tauri::command]
pub async fn home_load_feed(
    state: State<'_, AppState>,
    charts_only: bool,
) -> Result<FeedData, String> {
    let swr = Arc::new(SwrState::new());
    Ok(load_home_feed(
        Arc::clone(&state.feed_repo),
        Arc::clone(&state.db),
        &state.prefs,
        swr,
        charts_only,
    )
    .await)
}

#[tauri::command]
pub async fn home_load_new_albums(
    state: State<'_, AppState>,
    connected: bool,
    profile_email: String,
    active_page_id: String,
) -> Result<Vec<YouTubeMusicEntity>, String> {
    let swr = Arc::new(SwrState::new());
    Ok(load_new_albums(
        Arc::clone(&state.feed_repo),
        Arc::clone(&state.db),
        swr,
        connected,
        &profile_email,
        &active_page_id,
    )
    .await)
}

#[tauri::command]
pub async fn home_load_personal_mix(
    state: State<'_, AppState>,
    connected: bool,
    profile_email: String,
    active_page_id: String,
) -> Result<Option<PersonalMixResponse>, String> {
    let swr = Arc::new(SwrState::new());
    Ok(load_personal_mix(
        Arc::clone(&state.feed_repo),
        Arc::clone(&state.db),
        swr,
        connected,
        &profile_email,
        &active_page_id,
    )
    .await
    .map(PersonalMixResponse::from))
}

#[tauri::command]
pub async fn feed_fetch_mix(
    state: State<'_, AppState>,
    total: usize,
) -> Result<Vec<GeneratedTrack>, String> {
    Ok(state.feed_repo.fetch_mix(total).await)
}

#[tauri::command]
pub async fn feed_generate_for_tag(
    state: State<'_, AppState>,
    tag: String,
    total: usize,
) -> Result<Vec<GeneratedTrack>, String> {
    Ok(state.feed_repo.generate_for_tag(&tag, total).await)
}

#[tauri::command]
pub async fn feed_fetch_genre_tracks(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<GeneratedTrack>, String> {
    Ok(fetch_genre_tracks(&state.tube, &query).await)
}

#[tauri::command]
pub async fn search_suggestions(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<SearchSuggestion>, String> {
    Ok(state.search_repo.get_suggestions(&query).await)
}

#[tauri::command]
pub async fn search_query(
    state: State<'_, AppState>,
    tab: SearchTab,
    query: String,
) -> Result<Vec<SearchResultItem>, String> {
    Ok(state.search_repo.search(tab, &query).await)
}

#[tauri::command]
pub async fn search_songs_for(
    state: State<'_, AppState>,
    item: SearchResultItem,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    Ok(state.search_repo.songs_for(&item).await)
}

#[tauri::command]
pub fn search_history(state: State<'_, AppState>) -> Vec<String> {
    state.search_repo.history()
}

#[tauri::command]
pub fn search_push_history(state: State<'_, AppState>, query: String) {
    state.search_repo.push_history(&query);
}

#[tauri::command]
pub fn search_clear_history(state: State<'_, AppState>) {
    state.search_repo.clear_history();
}

#[tauri::command]
pub fn search_remove_history(state: State<'_, AppState>, query: String) {
    state.search_repo.remove_history(&query);
}

#[tauri::command]
pub async fn stats_compute_listening(
    state: State<'_, AppState>,
    period: StatsPeriod,
) -> Result<ListeningStatsData, String> {
    Ok(compute_listening_stats(&state.db, Some(&state.official_artwork), period).await)
}

/// Entire on-device play log for the Statistics page; it never leaves the machine.
#[tauri::command]
pub fn stats_play_log(state: State<'_, AppState>) -> crate::storage::app_database::PlayLog {
    let mut log = state.db.load_play_log();
    log.artists = log
        .tracks
        .iter()
        .map(|[_, artist, _]| crate::models::artist_parser::split_artist_credits(artist))
        .collect();
    log
}

/// Apple Music genre of one song for its Properties: `""` when Apple has none (Other),
/// `None` when Apple couldn't be reached.
#[tauri::command]
pub async fn track_genre(state: State<'_, AppState>, title: String, artist: String) -> Result<Option<String>, String> {
    Ok(state.official_artwork.resolve_genre(&title, &artist).await)
}

static GENRE_BACKFILL_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Genres for Statistics, aligned with `tracks` ([title, artist]): cached ones now (`""` = Other,
/// `None` = not looked up yet). Unknown ones are looked up in the background, in the order given
/// (send most-played first), one Apple request every 3s to stay under its rate limit; the page is
/// told with `stats:genres` as results land.
#[tauri::command]
pub async fn stats_track_genres(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    tracks: Vec<(String, String)>,
) -> Result<Vec<Option<String>>, String> {
    use std::sync::atomic::Ordering;
    let mut out = Vec::with_capacity(tracks.len());
    let mut missing = Vec::new();
    for (title, artist) in &tracks {
        let hit = state.official_artwork.peek_genre(title, artist).await;
        if hit.is_none() {
            missing.push((title.clone(), artist.clone()));
        }
        out.push(hit);
    }
    if !missing.is_empty() && !GENRE_BACKFILL_RUNNING.swap(true, Ordering::AcqRel) {
        let service = Arc::clone(&state.official_artwork);
        tauri::async_runtime::spawn(async move {
            use tauri::Emitter;
            let mut since_emit = 0;
            let mut failures = 0;
            'songs: for (title, artist) in missing {
                // Apple rate-limits often (cover lookups use it too): wait it out and carry on
                // instead of giving up. Only repeated failures with no rate limit (offline) stop us.
                while service.resolve_genre(&title, &artist).await.is_none() {
                    let backoff = service.apple_backoff_ms().await;
                    if backoff > 0 {
                        tokio::time::sleep(Duration::from_millis(backoff as u64 + 3_000)).await;
                        continue;
                    }
                    failures += 1;
                    if failures >= 4 {
                        break 'songs;
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                failures = 0;
                since_emit += 1;
                if since_emit >= 5 {
                    since_emit = 0;
                    let _ = app.emit("stats:genres", ());
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let _ = app.emit("stats:genres", ());
            GENRE_BACKFILL_RUNNING.store(false, Ordering::Release);
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn updates_check(state: State<'_, AppState>) -> Result<Option<AppUpdateInfo>, String> {
    Ok(state.update_service.check_for_update().await)
}

static UPDATE_CANCEL: std::sync::OnceLock<Arc<std::sync::atomic::AtomicBool>> = std::sync::OnceLock::new();

fn update_cancel_flag() -> &'static Arc<std::sync::atomic::AtomicBool> {
    UPDATE_CANCEL.get_or_init(|| Arc::new(std::sync::atomic::AtomicBool::new(false)))
}

/// Download the chosen release package (or the best one for this install type), report progress
/// Download the chosen release asset, emit progress events
/// as `updates:progress` `{ received, total }`, launch or stage it, then quit when the
/// installer or in-place updater needs the running app to exit. Packages that are only revealed
/// or opened (deb, rpm, portable zip) leave the app running.
#[tauri::command]
pub async fn updates_install(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    asset_name: Option<String>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    use tauri::Emitter;
    let update = state
        .update_service
        .check_for_update()
        .await
        .ok_or_else(|| "No newer release is available.".to_string())?;
    let asset = asset_name
        .as_deref()
        .and_then(|n| update.assets.iter().find(|a| a.name == n))
        .or_else(|| update.find_best_asset(None))
        .cloned()
        .ok_or_else(|| "No download for this platform in the release.".to_string())?;
    let cancel = update_cancel_flag();
    cancel.store(false, Ordering::Release);
    let mut last_emit = std::time::Instant::now() - Duration::from_secs(1);
    let installed = state
        .update_service
        .download_and_install(&update, Some(&asset), Some(cancel), |received, total| {
            if last_emit.elapsed() >= Duration::from_millis(120) || received >= total {
                last_emit = std::time::Instant::now();
                let _ = app.emit("updates:progress", serde_json::json!({ "received": received, "total": total }));
            }
        })
        .await
        .map_err(|e| e.to_string())?;
    if installed.should_quit {
        crate::quit_application(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn updates_cancel() {
    update_cancel_flag().store(true, std::sync::atomic::Ordering::Release);
}

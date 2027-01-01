use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{ipc::JavaScriptChannelId, Manager, State, Webview};

use crate::extractor::album_match::resolve_album_browse_id;
use crate::extractor::innertube_api::{
    TranscriptCue, YouTubeAlbumResult, YouTubeMusicEntity, YouTubeMusicTrack,
    YouTubePlaylistResult, YouTubePlaylistSummary, YtAccount, YtArtistPage, YtArtistPageUpdate,
    YtChannel, YtConnection, YtHomeShelf, YtMoodChip, YtProfile,
};
use crate::extractor::yt_auth_store::YtSessionBundle;
use crate::extractor::yt_library_providers::YtLibraryProviders;
use crate::extractor::yt_web_login::{YtSignInFailure, YtWebLogin};
use crate::extractor::yt_webview_guard::YtWebviewGuard;
use crate::models::podcast_models::{
    PodcastEpisode, PodcastEpisodePage, PodcastShelf, PodcastShowPage,
};
use crate::models::stream_models::{MusicVideoStream, ResolvedStream};

use super::state::AppState;

pub(crate) static YT_PROFILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn yt_profile_cookie_key(account_id: &str) -> String {
    let safe_id: String = account_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    format!("lastwave.yt_profile_cookie.{safe_id}")
}

pub(crate) fn load_yt_profiles(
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

pub(crate) fn save_yt_profiles(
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

fn library_error(error: crate::extractor::innertube_api::InnerTubeError) -> String {
    use crate::extractor::innertube_api::InnerTubeError;
    match error {
        InnerTubeError::SignedOut | InnerTubeError::Http(401) | InnerTubeError::Http(403) => {
            "signedOut: Sign in to YouTube Music again".to_string()
        }
        InnerTubeError::Http(429) => {
            "throttled: YouTube is limiting requests. Wait a moment, then retry".to_string()
        }
        InnerTubeError::Transport(_) => {
            "transport: Could not reach YouTube. Check your connection and retry".to_string()
        }
        _ => "unexpectedResponse: Could not load your YouTube library. Retry later".to_string(),
    }
}

static WEB_LOGIN: OnceLock<Arc<YtWebLogin>> = OnceLock::new();
static LIBRARY_PROVIDERS: OnceLock<Arc<YtLibraryProviders>> = OnceLock::new();

fn web_login_for(state: &AppState) -> Result<Arc<YtWebLogin>, String> {
    if let Some(existing) = WEB_LOGIN.get() {
        return Ok(Arc::clone(existing));
    }
    let handle = state
        .app_handle()
        .ok_or_else(|| "Tauri AppHandle is not initialized".to_string())?;
    let instance = Arc::new(YtWebLogin::for_app(handle));
    Ok(Arc::clone(WEB_LOGIN.get_or_init(|| instance)))
}

fn library_providers_for(state: &AppState) -> Arc<YtLibraryProviders> {
    Arc::clone(LIBRARY_PROVIDERS.get_or_init(|| {
        Arc::new(YtLibraryProviders::new(
            Arc::clone(&state.tube),
            Arc::clone(&state.db),
        ))
    }))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoTokenDto {
    pub player_token: String,
    pub session_token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistRemovalItem {
    pub set_video_id: String,
    pub video_id: String,
}

#[tauri::command]
pub async fn yt_search_songs(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .search_songs(&query, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_song_moments(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<crate::extractor::innertube_api::SongMoments, String> {
    state
        .tube
        .song_moments(&video_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_mixed(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .search_mixed(&query, limit.unwrap_or(20))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_top_result(
    state: State<'_, AppState>,
    query: String,
) -> Result<Option<crate::extractor::innertube_api::YouTubeTopResult>, String> {
    state
        .tube
        .search_top_result(&query)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_artists(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicEntity>, String> {
    state
        .tube
        .search_artists(&query, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_albums(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicEntity>, String> {
    state
        .tube
        .search_albums(&query, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_playlists(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubePlaylistSummary>, String> {
    state
        .tube
        .search_playlists(&query, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_get_suggestions(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<String>, String> {
    Ok(state.tube.get_suggestions(&query).await)
}

#[tauri::command]
pub async fn yt_fetch_home_shelves(
    state: State<'_, AppState>,
    max_shelves: Option<usize>,
    max_items_per_shelf: Option<usize>,
    max_pages: Option<usize>,
    authenticated: Option<bool>,
) -> Result<Vec<YtHomeShelf>, String> {
    Ok(state
        .tube
        .fetch_home_shelves(
            max_shelves.unwrap_or(20),
            max_items_per_shelf.unwrap_or(20),
            max_pages.unwrap_or(4),
            authenticated.unwrap_or(true),
        )
        .await)
}

#[tauri::command]
pub async fn yt_fetch_artist_page(
    state: State<'_, AppState>,
    webview: Webview,
    browse_id: String,
    updates: Option<JavaScriptChannelId>,
) -> Result<Option<YtArtistPage>, String> {
    let updates = updates.map(|id| id.channel_on::<_, YtArtistPageUpdate>(webview));
    Ok(state
        .tube
        .fetch_artist_page(&browse_id, |update| {
            if let Some(channel) = &updates {
                let _ = channel.send(update);
            }
        })
        .await)
}

#[tauri::command]
pub async fn yt_mood_chips(state: State<'_, AppState>) -> Result<Vec<YtMoodChip>, String> {
    state
        .tube
        .fetch_mood_chips()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_browse_shelves(
    state: State<'_, AppState>,
    browse_id: String,
    params: Option<String>,
    max_shelves: Option<usize>,
    max_items_per_shelf: Option<usize>,
) -> Result<Vec<YtHomeShelf>, String> {
    state
        .tube
        .browse_shelves(
            &browse_id,
            params.as_deref(),
            max_shelves.unwrap_or(20),
            max_items_per_shelf.unwrap_or(24),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_browse_songs(
    state: State<'_, AppState>,
    browse_id: String,
    params: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .browse_songs(&browse_id, params.as_deref(), limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_browse_album(
    state: State<'_, AppState>,
    browse_id: String,
    limit: Option<usize>,
) -> Result<Option<YouTubeAlbumResult>, String> {
    Ok(state.tube.browse_album(&browse_id, limit).await)
}

#[tauri::command]
pub async fn yt_browse_albums(
    state: State<'_, AppState>,
    browse_id: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicEntity>, String> {
    state
        .tube
        .browse_albums(&browse_id, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_fetch_playlist(
    state: State<'_, AppState>,
    playlist_id_or_url: String,
    max_tracks: Option<usize>,
) -> Result<Option<YouTubePlaylistResult>, String> {
    Ok(state
        .tube
        .fetch_playlist(&playlist_id_or_url, max_tracks)
        .await)
}

#[tauri::command]
pub async fn yt_fetch_related_songs(
    state: State<'_, AppState>,
    video_id: String,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .fetch_related_songs(&video_id, limit.unwrap_or(30))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_fetch_song_details(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<Option<YouTubeMusicTrack>, String> {
    Ok(state.tube.fetch_song_details(&video_id).await)
}

#[tauri::command]
pub async fn yt_resolve_album_browse_id(
    state: State<'_, AppState>,
    title: String,
    artist: String,
) -> Result<String, String> {
    Ok(resolve_album_browse_id(&*state.tube, &title, &artist).await)
}

#[tauri::command]
pub async fn yt_resolve_audio_stream(
    state: State<'_, AppState>,
    video_id: String,
    force_refresh: Option<bool>,
    prefer_smallest: Option<bool>,
) -> Result<Option<ResolvedStream>, String> {
    Ok(state
        .tube
        .resolve_audio_stream(
            &video_id,
            force_refresh.unwrap_or(false),
            prefer_smallest.unwrap_or(false),
        )
        .await)
}

#[tauri::command]
pub async fn yt_resolve_music_video(
    state: State<'_, AppState>,
    video_id: String,
    title: Option<String>,
    artist: Option<String>,
    duration_sec: Option<i64>,
) -> Result<Vec<MusicVideoStream>, String> {
    let mut streams = state
        .tube
        .resolve_music_video_for_track(&video_id, title.as_deref(), artist.as_deref(), duration_sec)
        .await;
    let server = crate::integrations::addons::local_media_server::LocalMediaServer::global();
    for s in &mut streams {
        if let Some(proxied) = server
            .url_for_video(
                state.http.clone(),
                &s.url,
                &s.mime_type,
                s.request_headers.clone(),
            )
            .await
        {
            s.url = proxied;
        }
    }
    Ok(streams)
}

#[tauri::command]
pub async fn yt_fetch_lyrics_tab(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<Option<String>, String> {
    Ok(state.tube.fetch_lyrics_tab_text(&video_id).await)
}

#[tauri::command]
pub async fn yt_fetch_transcript_cues(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<Option<Vec<TranscriptCue>>, String> {
    Ok(state.tube.fetch_transcript_cues(&video_id).await)
}

#[tauri::command]
pub async fn yt_fetch_podcast_home(
    state: State<'_, AppState>,
) -> Result<Vec<PodcastShelf>, String> {
    state
        .tube
        .fetch_podcast_home()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_fetch_podcast_show(
    state: State<'_, AppState>,
    show_id: String,
) -> Result<Option<PodcastShowPage>, String> {
    state
        .tube
        .fetch_podcast_show(&show_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_fetch_podcast_show_continuation(
    state: State<'_, AppState>,
    show_id: String,
    continuation: String,
    show_title: Option<String>,
) -> Result<PodcastEpisodePage, String> {
    state
        .tube
        .fetch_podcast_show_continuation(&show_id, &continuation, show_title.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_search_podcast_episodes(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<PodcastEpisode>, String> {
    Ok(state
        .tube
        .search_podcast_episodes(&query, limit.unwrap_or(30))
        .await)
}

#[tauri::command]
pub fn yt_get_connection(state: State<'_, AppState>) -> YtConnection {
    state.tube.connection()
}

#[tauri::command]
pub fn yt_is_auth_stale(state: State<'_, AppState>) -> bool {
    state.tube.auth_stale()
}

#[tauri::command]
pub async fn yt_check_auth(state: State<'_, AppState>) -> Result<bool, String> {
    let ok = state.tube.check_auth().await;
    state.emit_event("yt-auth-stale", state.tube.auth_stale());
    Ok(ok)
}

fn enrich_yt_identity(conn: &mut YtConnection, acc: YtAccount) {
    if conn.account_name.is_empty() && !acc.name.is_empty() {
        conn.account_name = acc.name;
    }
    if conn.channel_handle.is_empty() && !acc.handle.is_empty() {
        conn.channel_handle = acc.handle;
    }
    if conn.photo_url.is_empty() && !acc.photo_url.is_empty() {
        conn.photo_url = acc.photo_url;
    }
    if !acc.email.is_empty() {
        conn.profile_email = acc.email;
    }
}

async fn enrich_and_persist_yt_profile(state: &AppState, pid: &str) -> YtConnection {
    let mut conn = state.tube.connection();
    if let Some(acc) = state.tube.fetch_account_info(true, pid).await {
        enrich_yt_identity(&mut conn, acc);
    }
    persist_enriched_yt_profile(state, conn)
}

fn merge_yt_profile(profiles: &mut Vec<YtProfile>, conn: &YtConnection) -> Vec<String> {
    let mut merged = YtProfile {
        account_id: conn.account_id.clone(),
        account_name: conn.account_name.clone(),
        photo_url: conn.photo_url.clone(),
        email: conn.profile_email.clone(),
        session_metadata: conn.session_metadata.clone(),
        webview_profile: conn.webview_profile.clone(),
        cookies: conn.cookies.clone(),
        active_page_id: conn.active_page_id.clone(),
        last_used_millis: chrono::Utc::now().timestamp_millis(),
        ..Default::default()
    };
    let mut obsolete_ids = Vec::new();
    profiles.retain(|profile| {
        let same = profile.account_id == conn.account_id
            || (!profile.session_metadata.datasync_id.is_empty()
                && profile.session_metadata.account_id() == conn.account_id)
            || (profile.session_metadata.datasync_id.is_empty()
                && ((!conn.legacy_account_id.is_empty()
                    && profile.account_id == conn.legacy_account_id)
                    || (!conn.webview_profile.is_empty()
                        && profile.webview_profile == conn.webview_profile)
                    || (!conn.profile_email.is_empty() && profile.email == conn.profile_email)
                    || (!conn.cookies.is_empty() && profile.cookies == conn.cookies)));
        if !same {
            return true;
        }
        if profile.account_id != conn.account_id {
            obsolete_ids.push(profile.account_id.clone());
        }
        if merged.email.is_empty() {
            merged.email = profile.email.clone();
        }
        for channel in &profile.channels {
            if !merged
                .channels
                .iter()
                .any(|existing| existing.page_id == channel.page_id)
            {
                merged.channels.push(channel.clone());
            }
        }
        false
    });
    profiles.push(merged);
    obsolete_ids
}

fn persist_enriched_yt_profile(state: &AppState, mut conn: YtConnection) -> YtConnection {
    let _profiles = YT_PROFILE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !state.tube.is_current_session(&conn) {
        return state.tube.connection();
    }
    conn.cookies = state.tube.connection().cookies;
    if !conn.account_id.is_empty() {
        let mut profiles = load_yt_profiles(&state.secure);
        let obsolete_ids = merge_yt_profile(&mut profiles, &conn);
        conn.credentials_persisted = save_yt_profiles(&state.secure, &mut profiles);
        if conn.credentials_persisted {
            for account_id in obsolete_ids {
                state.secure.delete(&yt_profile_cookie_key(&account_id));
            }
        }
        if conn.credentials_persisted {
            state.secure.write_yt_cookies(None);
            state.tube.auth_store.update_cookies(conn.cookies.clone());
        }
    }
    state.tube.update_enriched_connection(conn.clone());
    state.tube.connection()
}

#[tauri::command]
pub async fn yt_connect_cookies(
    state: State<'_, AppState>,
    cookies: String,
    profile_email: Option<String>,
    page_id: Option<String>,
) -> Result<YtConnection, String> {
    let pid = page_id.as_deref().unwrap_or("");
    let initial_email = profile_email.as_deref().unwrap_or("");
    state
        .tube
        .connect_as(&cookies, initial_email, pid)
        .await
        .map_err(|e| e.to_string())?;
    let conn = enrich_and_persist_yt_profile(&state, pid).await;
    library_providers_for(&state).invalidate_account_surfaces();
    state.emit_event("yt-connection-changed", conn.clone());
    state.yt_library_sync.kick();
    Ok(conn)
}

#[tauri::command]
pub async fn yt_sign_out(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(login) = web_login_for(&state) {
        login.hide_window().await;
    }
    state.tube.sign_out().await;
    library_providers_for(&state).invalidate_account_surfaces();
    state.emit_event("yt-connection-changed", state.tube.connection());
    Ok(())
}

#[tauri::command]
pub async fn yt_remove_account(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<YtConnection, String> {
    let replacement = state
        .tube
        .remove_account(&account_id)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(profile) = replacement {
        let _ = state.tube.activate_saved_account(&profile).await;
    }
    library_providers_for(&state).invalidate_account_surfaces();
    let connection = state.tube.connection();
    state.emit_event("yt-connection-changed", connection.clone());
    if connection.connected {
        state.yt_library_sync.kick();
    }
    Ok(connection)
}

#[tauri::command]
pub async fn yt_fetch_account_info(
    state: State<'_, AppState>,
    force_refresh: Option<bool>,
    page_id: Option<String>,
) -> Result<Option<YtAccount>, String> {
    let mut conn = state.tube.connection();
    let pid = page_id.unwrap_or_else(|| conn.active_page_id.clone());
    let account = state
        .tube
        .fetch_account_info(force_refresh.unwrap_or(false), &pid)
        .await;
    if let Some(acc) = account.as_ref().filter(|_| pid == conn.active_page_id) {
        enrich_yt_identity(&mut conn, acc.clone());
        persist_enriched_yt_profile(&state, conn);
    }
    Ok(account)
}

#[tauri::command]
pub async fn yt_fetch_available_channels(
    state: State<'_, AppState>,
) -> Result<Vec<YtChannel>, String> {
    Ok(state.tube.fetch_available_channels().await)
}

#[tauri::command]
pub fn yt_list_profiles(state: State<'_, AppState>) -> Vec<YtProfile> {
    load_yt_profiles(&state.secure)
}

#[tauri::command]
pub async fn yt_switch_identity(
    state: State<'_, AppState>,
    account_id: String,
    page_id: String,
) -> Result<YtConnection, String> {
    let profiles = yt_list_profiles(state.clone());
    let (cookies, email, webview_profile) =
        if let Some(target) = profiles.into_iter().find(|p| p.account_id == account_id) {
            (target.cookies, target.email, target.webview_profile)
        } else {
            let active = state.tube.connection();
            if !active.connected || active.cookies.is_empty() || active.account_id != account_id {
                return Err("Profile not found".to_string());
            }
            (active.cookies, active.profile_email, active.webview_profile)
        };
    let active = state.tube.connection();
    if active.connected && active.account_id == account_id && active.cookies == cookies {
        state
            .tube
            .switch_channel(&page_id)
            .map_err(|e| e.to_string())?;
    } else {
        state
            .tube
            .connect_as_with_webview_profile(&cookies, &email, &page_id, &webview_profile)
            .await
            .map_err(|e| e.to_string())?;
    }
    if let Ok(login) = web_login_for(&state) {
        login.select_profile_key(&webview_profile);
    }
    let conn = enrich_and_persist_yt_profile(&state, &page_id).await;
    library_providers_for(&state).invalidate_account_surfaces();
    state.emit_event("yt-connection-changed", conn.clone());
    state.yt_library_sync.kick();
    Ok(conn)
}

#[tauri::command]
pub async fn yt_fetch_liked_songs(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .fetch_liked_songs(limit.unwrap_or(usize::MAX))
        .await
        .map_err(library_error)
}

#[tauri::command]
pub async fn yt_like_video(state: State<'_, AppState>, video_id: String) -> Result<bool, String> {
    Ok(state.tube.like_video(&video_id).await)
}

#[tauri::command]
pub async fn yt_set_artist_subscribed(
    state: State<'_, AppState>,
    channel_id: String,
    subscribed: bool,
) -> Result<bool, String> {
    Ok(state
        .tube
        .set_channel_subscribed(&channel_id, subscribed)
        .await)
}

#[tauri::command]
pub async fn yt_remove_video_like(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<bool, String> {
    Ok(state.tube.remove_video_like(&video_id).await)
}

#[tauri::command]
pub async fn yt_fetch_history(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    state
        .tube
        .fetch_yt_history(limit.unwrap_or(100))
        .await
        .map_err(library_error)
}

#[tauri::command]
pub async fn yt_fetch_account_playlists(
    state: State<'_, AppState>,
) -> Result<Vec<YouTubePlaylistSummary>, String> {
    Ok(state.tube.fetch_account_playlists().await)
}

#[tauri::command]
pub async fn yt_create_remote_playlist(
    state: State<'_, AppState>,
    title: String,
) -> Result<Option<String>, String> {
    Ok(state.tube.create_remote_playlist(&title).await)
}

#[tauri::command]
pub async fn yt_rename_remote_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    title: String,
) -> Result<bool, String> {
    Ok(state
        .tube
        .rename_remote_playlist(&playlist_id, &title)
        .await)
}

#[tauri::command]
pub async fn yt_delete_remote_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<bool, String> {
    Ok(state.tube.delete_remote_playlist(&playlist_id).await)
}

#[tauri::command]
pub async fn yt_add_videos_to_remote_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    video_ids: Vec<String>,
) -> Result<bool, String> {
    Ok(state
        .tube
        .add_videos_to_remote_playlist(&playlist_id, &video_ids)
        .await)
}

#[tauri::command]
pub async fn yt_remove_videos_from_remote_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    removals: Vec<PlaylistRemovalItem>,
) -> Result<bool, String> {
    let pairs: Vec<(String, String)> = removals
        .into_iter()
        .map(|r| (r.set_video_id, r.video_id))
        .collect();
    Ok(state
        .tube
        .remove_videos_from_remote_playlist(&playlist_id, &pairs)
        .await)
}

#[tauri::command]
pub async fn yt_web_sign_in(
    state: State<'_, AppState>,
    fresh: Option<bool>,
) -> Result<YtConnection, String> {
    let login = web_login_for(&state)?;
    let cookies_opt = if fresh.unwrap_or(false) {
        login.sign_in_fresh().await
    } else {
        login.sign_in().await
    };
    let Some(cookies) = cookies_opt else {
        let failure = login.last_failure();
        let reason = match failure {
            YtSignInFailure::None | YtSignInFailure::NoSession => "noSession",
            YtSignInFailure::Unavailable => "unavailable",
            YtSignInFailure::StartFailed => "startFailed",
            YtSignInFailure::WindowClosed => "windowClosed",
            YtSignInFailure::Timeout => "timeout",
            YtSignInFailure::BlankPage => "blankPage",
            YtSignInFailure::BrowserBlocked => "browserBlocked",
        };
        return Err(reason.to_string());
    };
    let page_id = login.last_captured_page_id().unwrap_or_default();
    let webview_profile = login.last_profile_key();
    state
        .tube
        .connect_with_metadata(&cookies, "", &page_id, &webview_profile, login.last_session_metadata())
        .await
        .map_err(|e| e.to_string())?;
    let conn = enrich_and_persist_yt_profile(&state, &page_id).await;
    library_providers_for(&state).invalidate_account_surfaces();
    state.emit_event("yt-connection-changed", conn.clone());
    state.yt_library_sync.kick();
    Ok(conn)
}

#[tauri::command]
pub async fn yt_web_sign_in_cancel(state: State<'_, AppState>) -> Result<(), String> {
    if let Ok(login) = web_login_for(&state) {
        login.hide_window().await;
    } else {
        let _ = YtWebviewGuard::hide();
    }
    Ok(())
}

#[tauri::command]
pub async fn yt_session_refresh(
    state: State<'_, AppState>,
    allow_create_window: Option<bool>,
) -> Result<bool, String> {
    let login = web_login_for(&state)?;
    let ok = state
        .session_keeper
        .refresh(
            &state.tube,
            &login,
            None,
            None,
            allow_create_window.unwrap_or(false),
        )
        .await;
    if ok {
        let pid = state.tube.connection().active_page_id;
        let conn = enrich_and_persist_yt_profile(&state, &pid).await;
        state.emit_event("yt-connection-changed", conn);
        state.yt_library_sync.kick();
    }
    state.emit_event("yt-auth-stale", state.tube.auth_stale());
    Ok(ok)
}

/// Runs once-per-session automatic YouTube Music cookie rotation / silent WebView
/// recovery in the background without popping UI.
pub fn spawn_yt_auto_recovery(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        if !state.tube.connection().connected || state.session_keeper.is_running() {
            return;
        }
        let Ok(login) = web_login_for(&state) else {
            return;
        };
        let providers = library_providers_for(&state);
        let ok = state
            .session_keeper
            .auto_recover(&state.tube, &login, Some(&providers), None)
            .await;
        if ok {
            let pid = state.tube.connection().active_page_id;
            let conn = enrich_and_persist_yt_profile(&state, &pid).await;
            state.emit_event("yt-connection-changed", conn);
            state.yt_library_sync.kick();
        }
        state.emit_event("yt-auth-stale", state.tube.auth_stale());
    });
}

pub fn spawn_yt_rotation_loop(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval =
            tokio::time::interval(crate::extractor::yt_session_keeper::ROTATION_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            tokio::time::sleep(std::time::Duration::from_secs(rand::random::<u64>() % 30)).await;
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            if !state.tube.connection().connected {
                continue;
            }
            let Ok(login) = web_login_for(&state) else {
                continue;
            };
            let providers = library_providers_for(&state);
            let ok = if state.tube.auth_stale() {
                state.session_keeper.auto_recover(&state.tube, &login, Some(&providers), None).await
            } else {
                state.session_keeper.refresh(&state.tube, &login, Some(&providers), None, false).await
            };
            if ok {
                let pid = state.tube.connection().active_page_id;
                let conn = enrich_and_persist_yt_profile(&state, &pid).await;
                state.emit_event("yt-connection-changed", conn);
                state.yt_library_sync.kick();
            }
            state.emit_event("yt-auth-stale", state.tube.auth_stale());
        }
    });
}

#[tauri::command]
pub fn yt_library_sync_kick(state: State<'_, AppState>) {
    state.yt_library_sync.kick();
}

#[tauri::command]
pub fn yt_library_sync_apply_held_removals(state: State<'_, AppState>) {
    state.yt_library_sync.apply_held_removals();
}

#[tauri::command]
pub fn yt_po_token_set_enabled(state: State<'_, AppState>, enabled: bool) {
    state.tube.set_po_token_enabled(enabled);
}

#[tauri::command]
pub fn yt_po_token_is_enabled(state: State<'_, AppState>) -> bool {
    state.tube.po_token_enabled()
}

#[tauri::command]
pub fn yt_po_token_pre_warm(state: State<'_, AppState>) {
    state.tube.pre_warm_botguard();
}

#[tauri::command]
pub async fn yt_po_token_mint(
    state: State<'_, AppState>,
    video_id: String,
    force_refresh: Option<bool>,
) -> Result<Option<PoTokenDto>, String> {
    let minted = state
        .po_tokens
        .mint_token(
            &video_id,
            "lastwave_session",
            force_refresh.unwrap_or(false),
        )
        .await;
    Ok(minted.map(|p| PoTokenDto {
        player_token: p.player_token,
        session_token: p.session_token,
    }))
}

#[tauri::command]
pub async fn yt_find_best_match(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    excluded_video_ids: Option<Vec<String>>,
) -> Result<YouTubeMusicTrack, String> {
    let excluded: HashSet<String> = excluded_video_ids.unwrap_or_default().into_iter().collect();
    state
        .tube
        .find_best_match(&title, &artist, &excluded)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn yt_find_best_effort_match(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    excluded_video_ids: Option<Vec<String>>,
) -> Result<Option<YouTubeMusicTrack>, String> {
    let excluded: HashSet<String> = excluded_video_ids.unwrap_or_default().into_iter().collect();
    Ok(state
        .tube
        .find_best_effort_match_or_null(&title, &artist, &excluded)
        .await)
}

#[tauri::command]
pub async fn yt_fetch_playlist_artwork(
    state: State<'_, AppState>,
    playlist_id_or_url: String,
) -> Result<Option<String>, String> {
    Ok(state.tube.fetch_playlist_artwork(&playlist_id_or_url).await)
}

#[tauri::command]
pub fn yt_report_playback_failure(state: State<'_, AppState>, video_id: String) {
    state.tube.report_playback_failure(&video_id);
}

#[tauri::command]
pub fn yt_invalidate_cache(state: State<'_, AppState>, video_id: String) {
    state.tube.invalidate_cache(&video_id);
}

#[tauri::command]
pub fn yt_auth_bundle(state: State<'_, AppState>) -> YtSessionBundle {
    state.tube.auth_store.current()
}

#[tauri::command]
pub async fn yt_resolve_identity_for(
    state: State<'_, AppState>,
    cookies: String,
    page_id: Option<String>,
) -> Result<Option<YtAccount>, String> {
    Ok(state
        .tube
        .resolve_identity_for(&cookies, page_id.as_deref().unwrap_or(""))
        .await)
}

#[tauri::command]
pub async fn yt_fetch_channels_for(
    state: State<'_, AppState>,
    cookies: String,
) -> Result<Vec<YtChannel>, String> {
    Ok(state.tube.fetch_channels_for(&cookies).await)
}

#[tauri::command]
pub fn yt_save_profiles(state: State<'_, AppState>, profiles: Vec<YtProfile>) {
    let mut profiles = profiles;
    save_yt_profiles(&state.secure, &mut profiles);
}

#[cfg(test)]
mod yt_profile_store_tests {
    use super::*;
    use crate::storage::secure_store::SecureStore;

    #[test]
    fn account_refresh_replaces_stale_saved_email() {
        let mut conn = YtConnection {
            profile_email: "stale@example.test".to_string(),
            ..Default::default()
        };
        enrich_yt_identity(&mut conn, YtAccount {
            email: "current@example.test".to_string(),
            ..Default::default()
        });
        assert_eq!(conn.profile_email, "current@example.test");

        enrich_yt_identity(&mut conn, YtAccount::default());
        assert_eq!(conn.profile_email, "current@example.test");
    }

    #[test]
    fn verified_identity_merges_legacy_duplicates_and_preserves_unresolved_accounts() {
        let mut profiles = vec![
            YtProfile {
                email: "old@example.test".to_string(),
                account_id: "legacy-one".to_string(),
                cookies: "synthetic-old".to_string(),
                channels: vec![YtChannel {
                    page_id: "brand-one".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            YtProfile {
                email: "old@example.test".to_string(),
                account_id: "legacy-two".to_string(),
                ..Default::default()
            },
            YtProfile {
                account_id: "unresolved".to_string(),
                cookies: "synthetic-unresolved".to_string(),
                ..Default::default()
            },
        ];
        let mut connection = YtConnection {
            connected: true,
            account_id: "verified-one".to_string(),
            profile_email: "old@example.test".to_string(),
            cookies: "synthetic-new".to_string(),
            active_page_id: "brand-one".to_string(),
            ..Default::default()
        };
        let obsolete = merge_yt_profile(&mut profiles, &connection);
        assert_eq!(obsolete, vec!["legacy-one", "legacy-two"]);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[1].channels[0].page_id, "brand-one");
        assert_eq!(profiles[1].active_page_id, "brand-one");
        connection.profile_email.clear();
        merge_yt_profile(&mut profiles, &connection);
        connection.profile_email = "changed@example.test".to_string();
        merge_yt_profile(&mut profiles, &connection);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[1].email, "changed@example.test");
        assert_eq!(profiles[0].cookies, "synthetic-unresolved");
    }

    #[test]
    fn library_failures_have_distinct_actionable_codes() {
        use crate::extractor::innertube_api::InnerTubeError;
        for (error, prefix) in [
            (InnerTubeError::SignedOut, "signedOut:"),
            (InnerTubeError::Http(429), "throttled:"),
            (
                InnerTubeError::Transport("offline".to_string()),
                "transport:",
            ),
            (InnerTubeError::UnexpectedResponse, "unexpectedResponse:"),
        ] {
            assert!(library_error(error).starts_with(prefix));
        }
    }

    #[test]
    fn profile_roster_references_cookie_secret_without_serializing_it() {
        let secure = SecureStore::in_memory();
        let mut profiles = vec![YtProfile {
            email: "one@example.test".to_string(),
            account_id: "account-one".to_string(),
            webview_profile: "account-window-one".to_string(),
            cookies: "SID=private-cookie-value".to_string(),
            ..Default::default()
        }];

        save_yt_profiles(&secure, &mut profiles);
        let roster = secure.read_yt_profiles().expect("saved roster");
        assert!(roster.contains("account-one"));
        assert!(!roster.contains("private-cookie-value"));
        assert_eq!(
            secure
                .read(&yt_profile_cookie_key("account-one"))
                .as_deref(),
            Some("SID=private-cookie-value")
        );
        assert_eq!(
            load_yt_profiles(&secure)[0].cookies,
            "SID=private-cookie-value"
        );
    }
}

#[tauri::command]
pub async fn yt_swr_liked_songs(
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    let providers = library_providers_for(&state);
    providers
        .yt_liked_songs(force_fresh.unwrap_or(false))
        .await
        .map_err(library_error)
}

#[tauri::command]
pub async fn yt_swr_history(
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<Vec<YouTubeMusicTrack>, String> {
    let providers = library_providers_for(&state);
    providers
        .yt_history(force_fresh.unwrap_or(false))
        .await
        .map_err(library_error)
}

#[tauri::command]
pub async fn yt_swr_account_playlists(
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<Vec<YouTubePlaylistSummary>, String> {
    let providers = library_providers_for(&state);
    Ok(providers
        .yt_account_playlists(force_fresh.unwrap_or(false))
        .await)
}

fn rerank_yt_tracks_with_hybrid(
    tracks: Vec<YouTubeMusicTrack>,
    mode: crate::integrations::feed::hybrid_ranker::RecommendationMode,
    signals: &std::collections::HashMap<
        String,
        crate::integrations::feed::hybrid_ranker::TrackBehaviorSignal,
    >,
    now_ms: i64,
) -> Vec<YouTubeMusicTrack> {
    use crate::integrations::feed::feed_repository::GeneratedTrack;
    use crate::integrations::feed::hybrid_ranker::{
        CandidateTrack, HybridRanker, HybridRankerConfig, RecommendationSource,
    };

    if tracks.len() <= 1 {
        return tracks;
    }

    let limit = tracks.len();
    let mut by_key: std::collections::HashMap<String, YouTubeMusicTrack> =
        std::collections::HashMap::with_capacity(limit);
    let mut candidates = Vec::with_capacity(limit);

    for (idx, t) in tracks.into_iter().enumerate() {
        let key = crate::integrations::feed::hybrid_ranker::normalized_track_key(&t.title, &t.artist);
        by_key.entry(key).or_insert_with(|| t.clone());
        candidates.push(CandidateTrack::new(
            GeneratedTrack {
                name: t.title,
                artist: t.artist,
                album: t.album,
                artwork_url: t.artwork_url,
                video_id: t.video_id,
                ..Default::default()
            },
            RecommendationSource::YouTubeMusic,
            idx,
        ));
    }

    let ranker = HybridRanker::new(HybridRankerConfig {
        mode,
        spotify_connected: false,
        lastfm_connected: false,
        now_ms,
        ..Default::default()
    });
    let ranked = ranker.rank(&candidates, signals, limit);
    ranked
        .into_iter()
        .filter_map(|r| by_key.remove(&r.normalized_key))
        .collect()
}

pub(crate) fn rerank_home_shelves_for_mode(
    shelves: Vec<YtHomeShelf>,
    mode: crate::integrations::feed::hybrid_ranker::RecommendationMode,
    signals: &std::collections::HashMap<
        String,
        crate::integrations::feed::hybrid_ranker::TrackBehaviorSignal,
    >,
    now_ms: i64,
) -> Vec<YtHomeShelf> {
    use crate::integrations::feed::hybrid_ranker::RecommendationMode;
    if !matches!(mode, RecommendationMode::Hybrid | RecommendationMode::Lastfm) {
        return shelves;
    }
    shelves
        .into_iter()
        .map(|mut shelf| {
            if !shelf.tracks.is_empty() {
                shelf.tracks = rerank_yt_tracks_with_hybrid(shelf.tracks, mode, signals, now_ms);
            }
            if !shelf.track_cards.is_empty() {
                shelf.track_cards =
                    rerank_yt_tracks_with_hybrid(shelf.track_cards, mode, signals, now_ms);
            }
            shelf
        })
        .collect()
}

#[tauri::command]
pub async fn yt_swr_home_shelves(
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<Vec<YtHomeShelf>, String> {
    let providers = library_providers_for(&state);
    let shelves = providers
        .yt_home_shelves(force_fresh.unwrap_or(false))
        .await;
    let mode = crate::integrations::feed::hybrid_ranker::RecommendationMode::from_pref(
        &state.prefs.recommendation_mode(),
    );
    let signals = state.db.load_track_behavior_signals(500);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Ok(rerank_home_shelves_for_mode(shelves, mode, &signals, now_ms))
}

#[tauri::command]
pub async fn yt_swr_playlist_detail(
    state: State<'_, AppState>,
    id: String,
    force_fresh: Option<bool>,
) -> Result<Option<YouTubePlaylistResult>, String> {
    let providers = library_providers_for(&state);
    Ok(providers
        .yt_playlist_detail(&id, force_fresh.unwrap_or(false))
        .await)
}

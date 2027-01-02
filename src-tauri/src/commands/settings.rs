//! Tauri IPC command handlers for Prefs, SecureStore, AppLanguage,
//! and DiagnosticsLog / LogBundle.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine;
use serde_json::{Map, Value};
use tauri::{LogicalSize, PhysicalPosition, PhysicalSize, Position, Size, State, WebviewWindow};

use crate::audio::play_diag::PlayDiag;
use crate::audio::playback_service::LosslessSourceBackend;
use crate::commands::state::AppState;
use crate::integrations::addons::addon_api::{AddonApi, AddonManifest, AddonQuota};
use crate::integrations::addons::dash_assembler::{
    audio_cache_max_bytes, audio_cache_used_bytes, prune_cache, set_audio_cache_max_bytes,
};
use crate::integrations::addons::local_media_server::LocalMediaServer;
use crate::integrations::scrobblers::extra_scrobblers::ExtraScrobbler;
use crate::models::app_env::AppEnv;
use crate::models::app_info::APP_VERSION;
use crate::models::app_language::AppLanguage;
use crate::storage::diagnostics_log::DiagnosticsLog;
use crate::storage::log_bundle::LogBundle;

// Preferences

#[tauri::command]
pub fn prefs_get(state: State<'_, AppState>, key: String) -> Option<Value> {
    state.prefs.get(&key)
}

#[tauri::command]
pub fn prefs_set_bool(
    state: State<'_, AppState>,
    smtc: State<'_, Arc<crate::audio::smtc_service::SmtcService>>,
    key: String,
    value: bool,
) {
    state.prefs.set_bool(&key, value);
    if key == "lw_macos_now_playing" {
        smtc.set_macos_now_playing(value);
        smtc.refresh(&state.playback.snapshot());
    }
    if key == "lw_addons_enabled" || key == "lw_prefer_lossless" || key == "lw_jiosaavn_enabled" {
        state.addons.clear_stream_cache();
    }
    if key == "lw_discord_rich_presence" {
        let discord = Arc::clone(&state.discord_presence);
        let snap = state.playback.snapshot();
        tauri::async_runtime::spawn(async move {
            if value {
                discord.on_snapshot(snap).await;
            } else {
                discord.shutdown().await;
            }
        });
    }
}

#[tauri::command]
pub fn prefs_set_int(state: State<'_, AppState>, key: String, value: i64) {
    state.prefs.set_int(&key, value);
    if key == "lw_lossless_quality" {
        state.addons.clear_stream_cache();
    }
    if key == "lw_audio_cache_limit_mb" {
        let clamped_mb = value.clamp(256, 32768) as u64;
        set_audio_cache_max_bytes(clamped_mb * 1024 * 1024);
        tauri::async_runtime::spawn(async {
            prune_cache(std::collections::HashSet::new()).await;
        });
    }
}

#[tauri::command]
pub fn prefs_set_double(state: State<'_, AppState>, key: String, value: f64) {
    state.prefs.set_double(&key, value);
}

#[tauri::command]
pub fn prefs_set_string(state: State<'_, AppState>, key: String, value: String) {
    state.prefs.set_string(&key, &value);
    if key == "lw_addon_urls" || key == "lw_disabled_addon_urls" {
        state.addons.clear_stream_cache();
    }
}

#[tauri::command]
pub fn prefs_set_string_list(state: State<'_, AppState>, key: String, value: Vec<String>) {
    state.prefs.set_string_list(&key, &value);
    if key == "lw_addon_urls" || key == "lw_disabled_addon_urls" {
        state.addons.clear_stream_cache();
    }
}

#[tauri::command]
pub fn prefs_remove(state: State<'_, AppState>, key: String) {
    state.prefs.remove(&key);
}

fn read_profile_picture_data_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("data:image/") {
        return trimmed.to_string();
    }
    let path = std::path::Path::new(trimmed);
    let Ok(meta) = std::fs::metadata(path) else {
        return String::new();
    };
    if !meta.is_file() || meta.len() > 5 * 1024 * 1024 {
        return String::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/jpeg",
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{encoded}")
}

#[tauri::command]
pub fn prefs_get_all_settings(state: State<'_, AppState>) -> Value {
    let p = &state.prefs;
    let mut m = Map::new();
    let profile_picture_path = p.profile_picture_path();
    m.insert("displayName".into(), Value::String(p.display_name()));
    m.insert("jamDisplayName".into(), Value::String(p.jam_display_name()));
    m.insert(
        "profilePicturePath".into(),
        Value::String(profile_picture_path.clone()),
    );
    m.insert(
        "profilePictureDataUrl".into(),
        Value::String(read_profile_picture_data_url(&profile_picture_path)),
    );
    m.insert("languageTag".into(), Value::String(p.app_language_tag()));
    m.insert("themeMode".into(), Value::String(p.theme_mode()));
    m.insert("amoled".into(), Value::Bool(p.amoled()));
    m.insert("customThemeBase".into(), Value::from(p.custom_theme_base()));
    m.insert("accentMode".into(), Value::String(p.accent_mode()));
    m.insert("accentSource".into(), Value::String(p.accent_source()));
    m.insert("accentColor".into(), Value::from(p.accent_color()));
    m.insert("glassmorphism".into(), Value::Bool(p.glassmorphism()));
    m.insert("appFont".into(), Value::String(p.app_font()));
    m.insert("uiScale".into(), Value::from(p.ui_scale()));
    for (name, key) in [
        ("swipeRight", "lw_swipe_right"),
        ("swipeLeft", "lw_swipe_left"),
        ("keyBindings", "lw_key_bindings"),
    ] {
        m.insert(name.into(), Value::String(p.get_string(key).unwrap_or_default()));
    }
    m.insert("nowPlayingStyle".into(), Value::String(p.now_playing_style()));
    m.insert("nowPlayingLyricsVisible".into(), Value::Bool(p.now_playing_lyrics_visible()));
    m.insert(
        "nowPlayingAutoHideSec".into(),
        Value::from(p.now_playing_auto_hide_seconds()),
    );
    m.insert("dynamicNowPlaying".into(), Value::Bool(p.dynamic_now_playing()));
    m.insert("closeToTray".into(), Value::Bool(p.close_to_tray()));
    m.insert("miniPlayerStyle".into(), Value::String(p.mini_player_style()));
    m.insert("miniPlayerThemed".into(), Value::Bool(p.mini_player_themed()));
    m.insert(
        "tilingWindowManager".into(),
        Value::Bool(
            cfg!(target_os = "linux")
                && is_tiling_desktop(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref()),
        ),
    );
    m.insert("preferLossless".into(), Value::Bool(p.prefer_lossless()));
    m.insert("jiosaavnEnabled".into(), Value::Bool(p.jiosaavn_enabled()));
    m.insert("losslessQuality".into(), Value::from(p.lossless_quality()));
    m.insert("audioCacheLimitMb".into(), Value::from(p.audio_cache_limit_mb()));
    m.insert("downloadQuality".into(), Value::from(p.download_quality()));
    m.insert("downloadDir".into(), Value::String(p.download_dir()));
    m.insert("downloadLyrics".into(), Value::Bool(p.download_lyrics()));
    m.insert("downloadStructure".into(), Value::String(p.download_structure()));
    m.insert("autoplaySimilar".into(), Value::Bool(p.autoplay_similar()));
    m.insert("crossfadeEnabled".into(), Value::Bool(p.crossfade_enabled()));
    m.insert("crossfadeSeconds".into(), Value::from(p.crossfade_seconds()));
    m.insert("wasapiExclusive".into(), Value::Bool(p.wasapi_exclusive()));
    m.insert("bitPerfect".into(), Value::Bool(p.bit_perfect()));
    m.insert("audioDeviceId".into(), Value::String(p.audio_device_id()));
    m.insert("loudnessMode".into(), Value::String(p.loudness_mode()));
    m.insert("autoMixEnabled".into(), Value::Bool(p.auto_mix_enabled()));
    m.insert("autoMixBars".into(), Value::from(p.auto_mix_bars()));
    m.insert("autoMixSpectral".into(), Value::Bool(p.auto_mix_spectral()));
    m.insert("scrobblerEnabled".into(), Value::Bool(p.scrobbler_enabled()));
    m.insert("primaryScrobbler".into(), Value::String(p.primary_scrobbler()));
    m.insert("scrobbleNowPlaying".into(), Value::Bool(p.scrobble_now_playing()));
    m.insert("scrobblePercent".into(), Value::from(p.scrobble_percent()));
    m.insert("listenBrainzConnected".into(), Value::Bool(state.listen_brainz.connected()));
    m.insert("listenBrainzUser".into(), Value::String(state.listen_brainz.username()));
    m.insert("libreFmConnected".into(), Value::Bool(state.libre_fm.connected()));
    m.insert("libreFmUser".into(), Value::String(state.libre_fm.username()));
    m.insert("discordRichPresence".into(), Value::Bool(p.discord_rich_presence()));
    m.insert("macosNowPlaying".into(), Value::Bool(p.macos_now_playing()));
    m.insert("wordByWord".into(), Value::Bool(p.word_by_word()));
    m.insert("lyricsProviderId".into(), Value::String(p.lyrics_provider_id()));
    m.insert("lyricsAnimation".into(), Value::String(p.lyrics_animation()));
    m.insert("lyricsTextScale".into(), Value::from(p.lyrics_text_scale()));
    m.insert("contributeLyrics".into(), Value::Bool(p.contribute_lyrics()));
    m.insert("lyricsTransliteration".into(), Value::Bool(p.lyrics_transliteration()));
    m.insert("lyricsTranslationLang".into(), Value::String(p.lyrics_translation_lang()));
    m.insert("lyricsAutoHideSeconds".into(), Value::from(p.lyrics_auto_hide_seconds()));
    m.insert("podcastsEnabled".into(), Value::Bool(p.podcasts_enabled()));
    m.insert("canvasEnabled".into(), Value::Bool(p.canvas_enabled()));
    m.insert("musicVideoEnabled".into(), Value::Bool(p.music_video_enabled()));
    m.insert("videoQuality".into(), Value::from(p.video_quality()));
    m.insert(
        "videoSyncOffsetMs".into(),
        Value::from(p.get_int("lw_video_sync_offset_ms").unwrap_or_default()),
    );
    m.insert("videoLyricsScrim".into(), Value::String(p.video_lyrics_scrim()));
    m.insert("spotifyCanvasEnabled".into(), Value::Bool(p.spotify_canvas_enabled()));
    m.insert("preferSpotifyCanvas".into(), Value::Bool(p.prefer_spotify_canvas()));
    m.insert("recommendationSource".into(), Value::String(p.recommendation_source()));
    m.insert("syncYtLibrary".into(), Value::Bool(p.sync_yt_library()));
    m.insert("syncYtHistory".into(), Value::Bool(p.get_bool("lw_sync_yt_history").unwrap_or(true)));
    m.insert("ignoredUpdateVersion".into(), Value::String(p.ignored_update_version()));
    m.insert("hazeMaterial".into(), Value::String(p.haze_material()));
    m.insert("hazeIntensity".into(), Value::String(p.haze_intensity()));
    m.insert("ambientStyle".into(), Value::String(p.ambient_style()));
    m.insert("addonsEnabled".into(), Value::Bool(p.addons_enabled()));
    m.insert(
        "addonUrls".into(),
        Value::Array(p.addon_urls().into_iter().map(Value::String).collect()),
    );
    m.insert(
        "disabledAddonUrls".into(),
        Value::Array(p.disabled_addon_urls().into_iter().map(Value::String).collect()),
    );
    m.insert("lastFmConfigured".into(), Value::Bool(p.is_last_fm_configured()));
    m.insert("listenBrainzServer".into(), Value::String(p.listen_brainz_server()));
    m.insert("libreFmServer".into(), Value::String(p.libre_fm_server()));
    m.insert("verboseLogs".into(), Value::Bool(p.verbose_logs()));
    Value::Object(m)
}

// SecureStore

#[tauri::command]
pub fn secure_read(state: State<'_, AppState>, key: String) -> Option<String> {
    state.secure.read(&key)
}

#[tauri::command]
pub fn secure_write(state: State<'_, AppState>, key: String, value: Option<String>) {
    state.secure.write(&key, value.as_deref());
}

#[tauri::command]
pub fn secure_delete(state: State<'_, AppState>, key: String) {
    state.secure.delete(&key);
}

#[tauri::command]
pub fn secure_clear_all(state: State<'_, AppState>) {
    state.secure.clear_all();
}

// AppLanguage

#[tauri::command]
pub fn language_get(state: State<'_, AppState>) -> AppLanguage {
    let tag = state.prefs.app_language_tag();
    AppLanguage::from_tag(if tag.is_empty() { None } else { Some(tag.as_str()) })
}

#[tauri::command]
pub fn language_set(
    state: State<'_, AppState>,
    tag: String,
    system_locale: Option<String>,
) -> AppLanguage {
    state.prefs.set_app_language_tag(&tag);
    let lang = AppLanguage::from_tag(if tag.is_empty() { None } else { Some(tag.as_str()) });
    let env_locale = system_locale
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("LC_ALL").ok().filter(|v| !v.is_empty()))
        .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()));
    state
        .tube
        .set_hl(lang.innertube_hl_for_locale(env_locale.as_deref()));
    state
        .tube
        .set_gl(&lang.innertube_gl_for_locale(env_locale.as_deref()));
    let repo = std::sync::Arc::clone(&state.search_repo);
    tauri::async_runtime::spawn(async move {
        repo.clear_memo().await;
    });
    lang
}

#[tauri::command]
pub fn language_effective(state: State<'_, AppState>) -> AppLanguage {
    let tag = state.prefs.app_language_tag();
    AppLanguage::from_tag(if tag.is_empty() { None } else { Some(tag.as_str()) })
        .effective_language()
}

// DiagnosticsLog & LogBundle

#[tauri::command]
pub fn diagnostics_is_verbose() -> bool {
    DiagnosticsLog::is_verbose()
}

#[tauri::command]
pub fn diagnostics_set_verbose(state: State<'_, AppState>, verbose: bool) {
    let _ = state;
    DiagnosticsLog::set_verbose(verbose);
}

#[tauri::command]
pub fn diagnostics_previous_exit_clean() -> bool {
    DiagnosticsLog::previous_exit_clean()
}

#[tauri::command]
pub fn diagnostics_log_info(line: String) {
    DiagnosticsLog::info(&line);
}

#[tauri::command]
pub fn diagnostics_session_files() -> Vec<String> {
    DiagnosticsLog::session_files()
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

#[tauri::command]
pub fn diagnostics_suggested_bundle_name() -> String {
    LogBundle::suggested_name(None)
}

#[tauri::command]
pub fn diagnostics_export_bundle(report: String, dest_path: String) -> Result<String, String> {
    LogBundle::export_to_path(&report, &PathBuf::from(dest_path))
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn diagnostics_build_bundle_bytes(report: String) -> Result<Vec<u8>, String> {
    LogBundle::build(&report).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn diagnostics_play_diag() -> String {
    PlayDiag::dump()
}

#[tauri::command]
pub fn diagnostics_export_logs(state: State<'_, AppState>) -> Result<String, String> {
    let snap = state.playback.snapshot();
    let audio = state.audio_output.state();
    let stats = state.db.get_local_stats_summary(None, None);
    let recent_plays_count = stats.map(|s| s.total_plays).unwrap_or(0);
    let cache_stats = state.db.cache_stats();
    let cache_entries: i64 = cache_stats.values().map(|s| s.entries).sum();

    let crash_files: Vec<String> = crate::storage::diagnostics_log::DiagnosticsLog::crash_files()
        .into_iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
        .collect();
    let report = format!(
        "LastWave Desktop Diagnostics\n\
         Version: {APP_VERSION}\n\
         OS: {} ({})\n\
         App Support Dir: {}\n\
         Previous Exit Clean: {}\n\
         Crash Reports: {}\n\
         Quality: lossless_quality={} prefer_lossless={}\n\
         Audio Output: selected={} exclusive={} bit_perfect={} devices={}\n\
         Stats & Cache: local_plays={recent_plays_count} cache_entries={}\n\
         Player State: playing={} buffering={} pos_ms={} dur_ms={} error={:?} queue_len={}\n\
         Current Track: {}\n\n\
         --- PlayDiag ---\n{}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        state.app_support_dir.display(),
        crate::storage::diagnostics_log::DiagnosticsLog::previous_exit_clean(),
        if crash_files.is_empty() {
            "<none>".to_string()
        } else {
            crash_files.join(", ")
        },
        state.prefs.lossless_quality(),
        state.prefs.prefer_lossless(),
        audio.selected_id,
        audio.exclusive_requested,
        audio.bit_perfect_requested,
        audio.devices.len(),
        cache_entries,
        snap.is_playing,
        snap.is_buffering,
        snap.position_ms,
        snap.duration_ms,
        snap.error,
        snap.queue.len(),
        snap.current
            .as_ref()
            .map(|t| format!("{} - {} (videoId={})", t.title, t.artist, t.video_id))
            .unwrap_or_else(|| "<none>".to_string()),
        PlayDiag::dump(),
    );

    let dest_dir = dirs::download_dir()
        .or_else(dirs::desktop_dir)
        .unwrap_or_else(|| state.app_support_dir.clone());
    let dest = dest_dir.join(LogBundle::suggested_name(None));
    let saved = LogBundle::export_to_path(&report, &dest).map_err(|e| e.to_string())?;
    LogBundle::reveal_file(&saved);
    Ok(saved.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn diagnostics_open_log_folder(state: State<'_, AppState>) {
    if let Some(first) = DiagnosticsLog::session_files().into_iter().next() {
        if let Some(parent) = first.parent() {
            LogBundle::open_folder(parent);
            return;
        }
    }
    let logs_dir = state.app_support_dir.join("logs");
    let _ = std::fs::create_dir_all(&logs_dir);
    LogBundle::open_folder(&logs_dir);
}

#[tauri::command]
pub async fn dialog_pick_folder(title: Option<String>) -> Result<Option<String>, String> {
    let dialog_title = title.unwrap_or_else(|| "Select folder".to_string());
    tokio::task::spawn_blocking(move || pick_folder_blocking(&dialog_title))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn pick_folder_blocking(title: &str) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();
        let result = (|| -> Option<String> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                .ok()?;
            let htitle = HSTRING::from(title);
            let _ = dialog.SetTitle(&htitle);
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(target_os = "macos")]
fn pick_folder_blocking(title: &str) -> Option<String> {
    let escaped = title.replace('"', "\\\"");
    let script = format!("POSIX path of (choose folder with prompt \"{escaped}\")");
    let out = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() { None } else { Some(p) }
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxFolderPicker {
    Kdialog,
    Zenity,
    Qarma,
    Yad,
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum PickerAttempt {
    Selected(String),
    Cancelled,
    TryNext,
}

/// Tiling compositors (Niri, Sway, Hyprland…) place and close windows themselves and ask apps
/// not to draw window controls, so the title bar hides minimize/maximize/close there (#261).
fn is_tiling_desktop(xdg_current_desktop: Option<&str>) -> bool {
    const TILING: [&str; 7] = ["niri", "sway", "hyprland", "river", "i3", "qtile", "dwl"];
    xdg_current_desktop.is_some_and(|value| {
        value
            .split(':')
            .any(|desktop| TILING.contains(&desktop.trim().to_ascii_lowercase().as_str()))
    })
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn linux_folder_picker_order(
    xdg_current_desktop: Option<&str>,
    desktop_session: Option<&str>,
) -> [LinuxFolderPicker; 4] {
    let is_kde = [xdg_current_desktop, desktop_session]
        .into_iter()
        .flatten()
        .any(|val| {
            let lower = val.to_ascii_lowercase();
            lower.contains("kde") || lower.contains("plasma")
        });
    if is_kde {
        [
            LinuxFolderPicker::Kdialog,
            LinuxFolderPicker::Zenity,
            LinuxFolderPicker::Qarma,
            LinuxFolderPicker::Yad,
        ]
    } else {
        [
            LinuxFolderPicker::Zenity,
            LinuxFolderPicker::Kdialog,
            LinuxFolderPicker::Qarma,
            LinuxFolderPicker::Yad,
        ]
    }
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn is_linux_picker_launch_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    [
        "cannot open display",
        "could not connect to display",
        "could not connect to any x display",
        "failed to open display",
        "no protocol specified",
        "error while loading shared libraries",
        "cannot open shared object file",
        "undefined symbol",
        "could not load the qt platform plugin",
        "could not find the qt platform plugin",
        "command not found",
        "no such file or directory",
        "permission denied",
        "exec format error",
        "cannot execute binary file",
        "unknown option",
        "unrecognized option",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn interpret_linux_picker_output(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> PickerAttempt {
    if exit_code == Some(0) {
        let picked = stdout.trim();
        if !picked.is_empty() {
            return PickerAttempt::Selected(picked.to_string());
        }
        return PickerAttempt::Cancelled;
    }
    // Standard user-cancel exit code for zenity, kdialog, qarma, and yad is 1
    // (yad also uses 252 on Escape/window close). Only fall back to another
    // picker when stderr matches a recognized launch/display/library/exec error.
    if matches!(exit_code, Some(1) | Some(252)) && stdout.trim().is_empty() {
        if is_linux_picker_launch_error(stderr) {
            return PickerAttempt::TryNext;
        }
        return PickerAttempt::Cancelled;
    }
    PickerAttempt::TryNext
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run_linux_picker(picker: LinuxFolderPicker, title: &str, start_dir: &str) -> PickerAttempt {
    let (program, args): (&str, Vec<&str>) = match picker {
        LinuxFolderPicker::Kdialog => ("kdialog", vec!["--getexistingdirectory", start_dir, "--title", title]),
        LinuxFolderPicker::Zenity => ("zenity", vec!["--file-selection", "--directory", "--title", title]),
        LinuxFolderPicker::Qarma => ("qarma", vec!["--file-selection", "--directory", "--title", title]),
        LinuxFolderPicker::Yad => ("yad", vec!["--file", "--directory", "--title", title]),
    };

    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    // AppImage runtime env vars can break host Qt/GTK dialog binaries (e.g. kdialog/zenity).
    if std::env::var_os("APPDIR").is_some() || std::env::var_os("APPIMAGE").is_some() {
        for var in [
            "LD_LIBRARY_PATH",
            "LD_PRELOAD",
            "QT_PLUGIN_PATH",
            "QML2_IMPORT_PATH",
            "GIO_EXTRA_MODULES",
            "GTK_PATH",
        ] {
            cmd.env_remove(var);
        }
    }

    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            interpret_linux_picker_output(out.status.code(), &stdout, &stderr)
        }
        Err(_) => PickerAttempt::TryNext,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn pick_folder_blocking(title: &str) -> Option<String> {
    let xdg_desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let desktop_session = std::env::var("DESKTOP_SESSION").ok();
    let start_dir = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".to_string());

    for picker in linux_folder_picker_order(xdg_desktop.as_deref(), desktop_session.as_deref()) {
        match run_linux_picker(picker, title, &start_dir) {
            PickerAttempt::Selected(path) => return Some(path),
            PickerAttempt::Cancelled => return None,
            PickerAttempt::TryNext => continue,
        }
    }
    None
}

#[cfg(test)]
mod folder_picker_tests {
    #[test]
    fn tiling_desktops_are_detected() {
        assert!(super::is_tiling_desktop(Some("niri")));
        assert!(super::is_tiling_desktop(Some("Hyprland")));
        assert!(super::is_tiling_desktop(Some("sway:wlroots")));
        assert!(!super::is_tiling_desktop(Some("KDE")));
        assert!(!super::is_tiling_desktop(Some("ubuntu:GNOME")));
        assert!(!super::is_tiling_desktop(Some("swaybar")));
        assert!(!super::is_tiling_desktop(None));
    }

    use super::*;

    #[test]
    fn prefers_kdialog_on_kde_plasma() {
        assert_eq!(
            linux_folder_picker_order(Some("KDE"), None)[0],
            LinuxFolderPicker::Kdialog
        );
        assert_eq!(
            linux_folder_picker_order(None, Some("plasmawayland"))[0],
            LinuxFolderPicker::Kdialog
        );
    }

    #[test]
    fn prefers_zenity_on_non_kde_desktops() {
        assert_eq!(
            linux_folder_picker_order(Some("GNOME"), Some("gnome"))[0],
            LinuxFolderPicker::Zenity
        );
        assert_eq!(
            linux_folder_picker_order(None, None)[0],
            LinuxFolderPicker::Zenity
        );
    }

    #[test]
    fn distinguishes_selection_cancel_and_fallback() {
        assert_eq!(
            interpret_linux_picker_output(Some(0), "/home/user/Music\n", ""),
            PickerAttempt::Selected("/home/user/Music".to_string())
        );
        assert_eq!(
            interpret_linux_picker_output(Some(1), "", ""),
            PickerAttempt::Cancelled
        );
        assert_eq!(
            interpret_linux_picker_output(Some(1), "", "Gtk-WARNING **: cannot open display"),
            PickerAttempt::TryNext
        );
        assert_eq!(
            interpret_linux_picker_output(
                Some(1),
                "",
                "kdialog: error while loading shared libraries: libKF5KIOWidgets.so.5: cannot open shared object file"
            ),
            PickerAttempt::TryNext
        );
        assert_eq!(
            interpret_linux_picker_output(Some(127), "", ""),
            PickerAttempt::TryNext
        );
    }

    #[test]
    fn treats_cancel_with_harmless_gtk_stderr_warning_as_cancelled() {
        assert_eq!(
            interpret_linux_picker_output(
                Some(1),
                "",
                "Gtk-Message: 12:00:00.000: GtkDialog mapped without a transient parent. This is discouraged."
            ),
            PickerAttempt::Cancelled
        );
        assert_eq!(
            interpret_linux_picker_output(
                Some(252),
                "",
                "Gtk-WARNING **: 12:00:00.000: Theme parsing error: gtk.css:1:0: Expected a valid selector"
            ),
            PickerAttempt::Cancelled
        );
    }
}

#[derive(Clone, Copy)]
struct SavedWindowBounds {
    was_maximized: bool,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    mini_layout: MiniWindowLayout,
}

#[derive(Clone, Copy, PartialEq)]
struct MiniWindowLayout {
    width: f64,
    height: f64,
    min_width: f64,
    min_height: f64,
}

static SAVED_WINDOW_BOUNDS: OnceLock<Mutex<Option<SavedWindowBounds>>> = OnceLock::new();

/// Hands memory the UI just let go of (e.g. a music video it unmounted) back to the OS now
/// instead of whenever WebView2 gets round to it.
#[tauri::command]
pub async fn app_release_memory(window: WebviewWindow) {
    crate::audio::windows_memory::set_webview_memory_usage_low(&window, true);
    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    if window.is_focused().unwrap_or(false) {
        crate::audio::windows_memory::set_webview_memory_usage_low(&window, false);
    }
    crate::audio::windows_memory::trim_windows_working_set();
    crate::audio::allocator_tuning::trim_linux_heap();
}

#[tauri::command]
pub fn window_set_mini_mode(
    state: State<'_, AppState>,
    window: WebviewWindow,
    enabled: bool,
    width: Option<f64>,
    height: Option<f64>,
    min_width: Option<f64>,
    min_height: Option<f64>,
) -> Result<(), String> {
    let store = SAVED_WINDOW_BOUNDS.get_or_init(|| Mutex::new(None));
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);

    if enabled {
        let layout = MiniWindowLayout {
            width: width.unwrap_or(380.0),
            height: height.unwrap_or(78.0),
            min_width: min_width.unwrap_or(260.0),
            min_height: min_height.unwrap_or(48.0),
        };
        let mut guard = store.lock().map_err(|e| e.to_string())?;
        if guard.as_ref().is_some_and(|saved| saved.mini_layout == layout) {
            return Ok(());
        }
        if guard.is_none() {
            let was_maximized = window.is_maximized().unwrap_or(false);
            let inner = window.inner_size().unwrap_or(PhysicalSize::new(1280, 800));
            let pos = window.outer_position().unwrap_or(PhysicalPosition::new(100, 100));
            *guard = Some(SavedWindowBounds {
                was_maximized,
                width: inner.width,
                height: inner.height,
                x: pos.x,
                y: pos.y,
                mini_layout: layout,
            });
            if was_maximized {
                let _ = window.unmaximize();
            }
            // The full shell just unmounted; hand its freed pages back to the OS.
            tauri::async_runtime::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                crate::audio::windows_memory::trim_windows_working_set();
                crate::audio::allocator_tuning::trim_linux_heap();
            });
        } else {
            if let Some(saved) = guard.as_mut() {
                saved.mini_layout = layout;
            }
            if let Ok(pos) = window.outer_position() {
                // Keep right edge anchored when resizing live (e.g. lyrics line appearing).
                let prev_size = window.inner_size().unwrap_or(PhysicalSize::new(380, 78));
                let next_phys_w = (layout.width * scale).round() as i32;
                let _ = window.set_min_size(Some(Size::Logical(LogicalSize::new(
                    layout.min_width,
                    layout.min_height,
                ))));
                let _ = window.set_size(Size::Logical(LogicalSize::new(layout.width, layout.height)));
                let new_x = pos.x + prev_size.width as i32 - next_phys_w;
                let _ = window.set_position(Position::Physical(PhysicalPosition::new(new_x.max(0), pos.y.max(0))));
                return Ok(());
            }
        }

        let _ = window.set_min_size(Some(Size::Logical(LogicalSize::new(
            layout.min_width,
            layout.min_height,
        ))));
        let _ = window.set_size(Size::Logical(LogicalSize::new(layout.width, layout.height)));

        let phys_w = (layout.width * scale).round() as i32;
        let phys_h = (layout.height * scale).round() as i32;
        if let Ok(Some(mon)) = window.current_monitor() {
            let work = mon.work_area();
            let min_x = work.position.x;
            let min_y = work.position.y;
            let max_x = (min_x + work.size.width as i32 - phys_w).max(min_x);
            let max_y = (min_y + work.size.height as i32 - phys_h).max(min_y);

            let saved_x = state.prefs.get_double("lw_mini_pos_x");
            let saved_y = state.prefs.get_double("lw_mini_pos_y");
            let (tx, ty) = match (saved_x, saved_y) {
                (Some(lx), Some(ly)) if lx.is_finite() && ly.is_finite() => (
                    ((lx * scale).round() as i32).clamp(min_x, max_x),
                    ((ly * scale).round() as i32).clamp(min_y, max_y),
                ),
                _ => ((max_x - (20.0 * scale) as i32).max(min_x), (max_y - (20.0 * scale) as i32).max(min_y)),
            };
            let _ = window.set_position(Position::Physical(PhysicalPosition::new(tx, ty)));
        }

        let _ = window.set_always_on_top(true);
        let _ = window.set_focus();
    } else {
        if let Ok(pos) = window.outer_position() {
            state.prefs.set_double("lw_mini_pos_x", pos.x as f64 / scale);
            state.prefs.set_double("lw_mini_pos_y", pos.y as f64 / scale);
        }
        let _ = window.set_always_on_top(false);
        // Same floor as tauri.conf.json: 900x600 kept Windows from snapping the window into
        // half/quarter layouts at 125-150% scaling (a 150% half screen is 640 logical wide).
        let _ = window.set_min_size(Some(Size::Logical(LogicalSize::new(600.0, 330.0))));

        let prev = store.lock().map_err(|e| e.to_string())?.take();
        if let Some(prev) = prev {
            let _ = window.set_size(Size::Physical(PhysicalSize::new(
                prev.width.max(600),
                prev.height.max(330),
            )));
            let _ = window.set_position(Position::Physical(PhysicalPosition::new(prev.x, prev.y)));
            if prev.was_maximized {
                let _ = window.maximize();
            }
        } else {
            let _ = window.maximize();
        }
        let _ = window.set_focus();
    }

    Ok(())
}

// Addons

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonCheckResult {
    pub root: String,
    pub token: String,
    pub manifest: AddonManifest,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonStatusItem {
    pub url: String,
    pub root: String,
    pub has_token: bool,
    pub reachable: bool,
    pub manifest: Option<AddonManifest>,
    pub quota: Option<AddonQuota>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonsStatusResponse {
    pub has_client_secret: bool,
    pub items: Vec<AddonStatusItem>,
}

#[tauri::command]
pub async fn addons_check_manifest(
    state: State<'_, AppState>,
    url: String,
) -> Result<AddonCheckResult, String> {
    let parsed = AddonApi::parse_addon_url(&url)
        .ok_or_else(|| "Expected something like https://host/a/<token>/ or https://host/.".to_string())?;
    let manifest = state
        .addons
        .manifest_for(&parsed.root)
        .await
        .map_err(|_| "No usable addon answered there — revoked, offline, or wrong URL. Nothing was saved.".to_string())?;
    Ok(AddonCheckResult {
        root: parsed.root,
        token: parsed.token,
        manifest,
    })
}

#[tauri::command]
pub async fn addons_status(state: State<'_, AppState>) -> Result<AddonsStatusResponse, String> {
    let urls = state.prefs.addon_urls();
    let quotas = state.addons.quota_snapshot();
    let has_client_secret = !AppEnv::addon_client_secret().is_empty();

    let mut items = Vec::with_capacity(urls.len());
    for raw in urls {
        let parsed = AddonApi::parse_addon_url(&raw);
        let root = parsed
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_else(|| raw.clone());
        let has_token = !AddonApi::token_of_root(&root).is_empty();
        let manifest = if parsed.is_some() {
            state.addons.manifest_for(&root).await.ok()
        } else {
            None
        };
        let quota = quotas.get(&root).copied();
        items.push(AddonStatusItem {
            url: raw,
            root,
            has_token,
            reachable: manifest.is_some(),
            manifest,
            quota,
        });
    }

    Ok(AddonsStatusResponse {
        has_client_secret,
        items,
    })
}

/// Flutter `applyWindowMaterial`: Mica tinted to the theme's brightness. Only visible where the
/// page is not painted (resize edges, before first paint); Windows 10 has no Mica, so errors are
/// ignored and the opaque page is the fallback.
/// Windows 11 Snap Layouts for the custom maximize button. Native apps get the flyout by answering
/// HTMAXBUTTON hit tests, but the WebView's windows belong to the Edge process, so the app never
/// sees them (LastWave Desktop's Flutter view could). Win+Z is the shell's own shortcut for the
/// same flyout, anchored to the window's caption buttons.
#[tauri::command]
pub fn window_show_snap_layouts(window: WebviewWindow) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
            VIRTUAL_KEY, VK_LWIN, VK_Z,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        let Ok(hwnd) = window.hwnd() else { return };
        // Win+Z acts on whichever window is in front: never on another app's.
        if unsafe { GetForegroundWindow() }.0 as isize != hwnd.0 as isize {
            return;
        }
        let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [key(VK_LWIN, false), key(VK_Z, false), key(VK_Z, true), key(VK_LWIN, true)];
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[tauri::command]
pub fn set_window_material(window: WebviewWindow, dark: bool) {
    #[cfg(windows)]
    let _ = window_vibrancy::apply_mica(&window, Some(dark));
    #[cfg(not(windows))]
    let _ = (window, dark);
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCacheStats {
    pub used_bytes: u64,
    pub limit_bytes: u64,
}

#[tauri::command]
pub async fn audio_cache_stats() -> AudioCacheStats {
    AudioCacheStats {
        used_bytes: audio_cache_used_bytes().await,
        limit_bytes: audio_cache_max_bytes(),
    }
}

#[tauri::command]
pub async fn audio_cache_clear() {
    LocalMediaServer::global().clear_all().await;
}

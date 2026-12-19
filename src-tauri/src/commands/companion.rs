use std::{net::Ipv4Addr, sync::Arc};

use tauri::State;

use crate::commands::state::AppState;
use crate::companion::{HostStatus, PairingCode};

#[tauri::command]
pub async fn companion_status(state: State<'_, AppState>) -> Result<HostStatus, String> {
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_allow_library_sync(state: State<'_, AppState>, allowed: bool) -> Result<HostStatus, String> {
    state.prefs.set_bool(crate::companion_library::LIBRARY_SYNC_PREF, allowed);
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_set_discovery(state: State<'_, AppState>, enabled: bool) -> Result<HostStatus, String> {
    state.companion.set_discovery(enabled).await?;
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_configure(
    state: State<'_, AppState>,
    address: Option<Ipv4Addr>,
) -> Result<HostStatus, String> {
    state
        .companion
        .configure(
            address,
            Arc::clone(&state.playback),
            Arc::clone(&state.audio_output),
            Arc::clone(&state.search_repo),
        )
        .await?;
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_pair_code(state: State<'_, AppState>) -> Result<PairingCode, String> {
    state.companion.pair_code().await
}

#[tauri::command]
pub async fn companion_revoke(state: State<'_, AppState>) -> Result<HostStatus, String> {
    state.companion.revoke().await?;
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_allow_firewall() -> Result<(), String> {
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(crate::companion_firewall::allow)
        .await
        .map_err(|error| error.to_string())?;
    #[cfg(not(windows))]
    Err("Only Windows needs this".into())
}

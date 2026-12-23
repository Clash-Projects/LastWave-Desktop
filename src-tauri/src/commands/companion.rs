use std::{net::Ipv4Addr, sync::Arc};

use tauri::State;

use crate::audio::system_volume;
use crate::commands::state::AppState;
use crate::companion::{HostStatus, PairingCode, VOLUME_OUTPUT_PREF};

#[tauri::command]
pub async fn companion_status(state: State<'_, AppState>) -> Result<HostStatus, String> {
    state.companion.status().await
}

#[tauri::command]
pub async fn companion_allow_library_sync(state: State<'_, AppState>, allowed: bool) -> Result<HostStatus, String> {
    state.prefs.set_bool(crate::companion_library::LIBRARY_SYNC_PREF, allowed);
    state.companion.status().await
}

#[derive(serde::Serialize)]
pub struct VolumeOutputs {
    selected: String,
    /// Output id and name.
    outputs: Vec<(String, String)>,
}

#[tauri::command]
pub async fn companion_volume_outputs(state: State<'_, AppState>) -> Result<VolumeOutputs, String> {
    Ok(VolumeOutputs {
        selected: state.prefs.get_string(VOLUME_OUTPUT_PREF).unwrap_or_default(),
        outputs: system_volume::outputs()
            .await
            .into_iter()
            .map(|output| (output.id, output.name))
            .collect(),
    })
}

#[tauri::command]
pub async fn companion_set_volume_output(state: State<'_, AppState>, output: String) -> Result<(), String> {
    state.prefs.set_string(VOLUME_OUTPUT_PREF, &output);
    Ok(())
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

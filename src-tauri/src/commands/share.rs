//! Tauri IPC command handlers for lyric cards and karaoke clips.

use tauri::ipc::{InvokeBody, Request, Response};
use tauri::State;

use crate::commands::state::AppState;
use crate::integrations::artwork::animated_artwork_service::CanvasDiskCache;
use crate::models::stream_models::PlayableTrack;
use crate::storage::folder_layout::sanitize_download_segment;

const MAX_CLIP_MS: f64 = 60_000.0;

/// `start_ms`..`end_ms` of a song as raw 48 kHz stereo s16le samples.
#[tauri::command]
pub async fn share_clip_audio(
    state: State<'_, AppState>,
    track: PlayableTrack,
    start_ms: f64,
    end_ms: f64,
) -> Result<Response, String> {
    if !(start_ms >= 0.0 && end_ms > start_ms && end_ms - start_ms <= MAX_CLIP_MS + 1.0) {
        return Err("A clip can be up to 60 seconds long".into());
    }
    let pcm = state
        .playback
        .clip_pcm(&track, start_ms / 1000.0, end_ms / 1000.0)
        .await
        .ok_or("Could not read this song's audio")?;
    Ok(Response::new(
        pcm.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>(),
    ))
}

/// The mp4 behind a Canvas URL. The page can't draw the CDN's copy to a canvas it later exports.
#[tauri::command]
pub async fn share_canvas_bytes(
    state: State<'_, AppState>,
    url: String,
) -> Result<Response, String> {
    let path = CanvasDiskCache::instance()
        .warm(&state.http, &url)
        .await
        .ok_or("Could not load the Canvas")?;
    let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
    Ok(Response::new(bytes))
}

fn card_file_name(raw: &str) -> Option<(String, String)> {
    let (stem, ext) = raw.rsplit_once('.')?;
    if !matches!(ext, "png" | "gif" | "mp4") {
        return None;
    }
    let stem = sanitize_download_segment(&stem.replace(['/', '\\'], "_"));
    let stem = if stem.is_empty() { "Lyrics".to_string() } else { stem };
    Some((stem, ext.to_string()))
}

/// Saves a finished card (the raw request body) to Downloads and returns its path. The file name
/// comes URL-encoded in `x-file-name`, because header values are ASCII only.
#[tauri::command]
pub async fn share_save_file(request: Request<'_>) -> Result<String, String> {
    use std::io::Write;

    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Expected the file's bytes".into());
    };
    let encoded = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let name = url::form_urlencoded::parse(format!("n={encoded}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    let (stem, ext) = card_file_name(&name).ok_or("Unsupported file type")?;
    let dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .ok_or("No Downloads folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for n in 1..1000 {
        let path = dir.join(if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem} ({n}).{ext}")
        });
        // create_new: an earlier card is never overwritten.
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e.to_string());
                }
                return Ok(path.to_string_lossy().into_owned());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Too many files with this name in Downloads".into())
}

#[cfg(test)]
mod tests {
    use super::card_file_name;

    #[test]
    fn card_names_stay_inside_downloads() {
        let name = |s| card_file_name(s).map(|(stem, ext)| format!("{stem}.{ext}"));
        assert_eq!(name("AC/DC - T.N.T.mp4").as_deref(), Some("AC_DC - T.N.T.mp4"));
        assert_eq!(name("../../evil.png").as_deref(), Some("evil.png"));
        assert_eq!(name("???.gif").as_deref(), Some("Lyrics.gif"));
        assert_eq!(name("run.exe"), None);
        assert_eq!(name("noext"), None);
    }
}

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use uuid::Uuid;

use crate::storage::{
    app_database::AppDatabase,
    playlists::{PlaylistRepository, StoredTrack},
};

pub(crate) const LIBRARY_SYNC_PREF: &str = "lw_companion_library_sync";
pub(crate) const LIBRARY_BODY_LIMIT: usize = 16 * 1024 * 1024;
const LIBRARY_PAGE_LIMIT: usize = 4 * 1024 * 1024;
const ENVELOPE_OVERHEAD: usize = 256;
const HISTORY_EXPORT_BATCH: i64 = 2048;

pub(crate) struct LibrarySync {
    pub(crate) db: Arc<AppDatabase>,
    pub(crate) playlists: Arc<PlaylistRepository>,
    pub(crate) app_handle: Arc<Mutex<Option<AppHandle>>>,
}

impl LibrarySync {
    pub(crate) fn sync(
        &self,
        incoming: &LibrarySnapshot,
        cursor: Option<&str>,
        export: bool,
    ) -> Result<Vec<u8>, SyncError> {
        let wire = exchange_with_limit(&self.db, incoming, cursor, export, LIBRARY_PAGE_LIMIT)?;
        self.playlists.refresh();
        let handle = self.app_handle.lock().ok().and_then(|h| h.clone());
        if let Some(handle) = handle {
            let _ = handle.emit("companion-library-synced", ());
        }
        Ok(wire)
    }

    pub(crate) fn export_page(&self, cursor: Option<&str>) -> Result<Vec<u8>, SyncError> {
        let parsed = cursor.filter(|s| !s.is_empty()).map(decode_cursor).transpose()?;
        self.db
            .with_conn(|conn| export_page_checked(conn, parsed.as_ref(), LIBRARY_PAGE_LIMIT))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibrarySnapshot {
    #[serde(default)]
    playlists: Vec<SyncPlaylist>,
    #[serde(default)]
    likes: Vec<SyncTrack>,
    #[serde(default)]
    history: Vec<SyncListen>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SyncPlaylist {
    id: Uuid,
    title: String,
    #[serde(default)]
    tracks: Vec<SyncTrack>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncTrack {
    video_id: String,
    name: String,
    artist: String,
    album: String,
    duration_seconds: i64,
}

impl SyncTrack {
    fn from_stored(track: StoredTrack) -> Option<Self> {
        valid_video_id(&track.video_id).then_some(Self {
            video_id: track.video_id,
            name: track.name,
            artist: track.artist,
            album: track.album,
            duration_seconds: track.duration_seconds.max(0),
        })
    }

    fn to_stored(&self) -> StoredTrack {
        StoredTrack {
            name: self.name.trim().to_owned(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            video_id: self.video_id.clone(),
            artwork_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", self.video_id),
            duration_seconds: self.duration_seconds.clamp(0, i64::MAX / 1000),
            ..StoredTrack::default()
        }
    }
}

fn valid_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncListen {
    title: String,
    artist: String,
    album: String,
    duration_ms: i64,
    played_at_millis: i64,
}

fn listen_key(title: &str, artist: &str, played_at_millis: i64) -> (String, String, i64) {
    (
        title.trim().to_lowercase(),
        artist.trim().to_lowercase(),
        played_at_millis / 1000,
    )
}

impl SyncListen {
    fn key(&self) -> (String, String, i64) {
        listen_key(&self.title, &self.artist, self.played_at_millis)
    }
}

struct PlaylistRow {
    id: i64,
    companion_id: Option<Uuid>,
    title: String,
    mode: String,
    tracks: Vec<StoredTrack>,
}

fn read_playlists(db: &Connection) -> rusqlite::Result<Vec<PlaylistRow>> {
    let mut stmt = db.prepare(
        "SELECT id, companion_id, title, mode, tracks_json FROM saved_playlists
         WHERE mode <> 'local' ORDER BY created_at_millis ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: Option<String> = r.get(1)?;
        let tracks: String = r.get(4)?;
        Ok(PlaylistRow {
            id: r.get(0)?,
            companion_id: id.as_deref().and_then(|id| Uuid::parse_str(id).ok()),
            title: r.get(2)?,
            mode: r.get(3)?,
            tracks: serde_json::from_str(&tracks).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?,
        })
    })?;
    rows.collect()
}

fn read_history_keys(db: &Connection) -> rusqlite::Result<HashSet<(String, String, i64)>> {
    let mut stmt = db.prepare(
        "SELECT title, artist, played_at_millis FROM local_plays
         WHERE title <> '' AND played_at_millis > 0",
    )?;
    let mut rows = stmt.query([])?;
    let mut seen = HashSet::new();
    while let Some(r) = rows.next()? {
        let title: String = r.get(0)?;
        let artist: String = r.get(1)?;
        let played_at_millis: i64 = r.get(2)?;
        seen.insert(listen_key(&title, &artist, played_at_millis));
    }
    Ok(seen)
}

fn add_tracks(existing: &mut Vec<StoredTrack>, incoming: &[SyncTrack]) -> bool {
    let mut seen: HashSet<String> = existing
        .iter()
        .map(|track| track.video_id.clone())
        .collect();
    let before = existing.len();
    existing.extend(
        incoming
            .iter()
            .filter(|track| {
                valid_video_id(&track.video_id)
                    && !track.name.trim().is_empty()
                    && seen.insert(track.video_id.clone())
            })
            .map(SyncTrack::to_stored),
    );
    existing.len() != before
}

fn merge_playlists(
    db: &Connection,
    rows: Vec<PlaylistRow>,
    incoming: &LibrarySnapshot,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut indexed: HashMap<Uuid, PlaylistRow> = HashMap::new();
    let mut liked = None;
    let mut unlinked = Vec::new();
    for row in rows {
        if row.mode == "liked" {
            if liked.is_none() {
                liked = Some(row);
            }
            continue;
        }
        if let Some(id) = row.companion_id {
            indexed.insert(id, row);
        } else {
            unlinked.push(row);
        }
    }
    for remote in &incoming.playlists {
        if !indexed.contains_key(&remote.id) && !remote.tracks.is_empty() {
            // An exact portable copy may already exist from a manual import.
            if let Some(index) = unlinked.iter().position(|row| {
                row.title.trim() == remote.title.trim()
                    && row
                        .tracks
                        .iter()
                        .filter(|track| valid_video_id(&track.video_id))
                        .map(|track| &track.video_id)
                        .eq(remote.tracks.iter().map(|track| &track.video_id))
            }) {
                let row = unlinked.remove(index);
                db.execute(
                    "UPDATE saved_playlists SET companion_id = ? WHERE id = ?",
                    params![remote.id.to_string(), row.id],
                )?;
                indexed.insert(remote.id, row);
            }
        }
        if let Some(row) = indexed.get_mut(&remote.id) {
            if add_tracks(&mut row.tracks, &remote.tracks) {
                db.execute(
                    "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?",
                    params![serde_json::to_string(&row.tracks)?, row.id],
                )?;
            }
        } else {
            let mut tracks = Vec::new();
            add_tracks(&mut tracks, &remote.tracks);
            let now = chrono::Utc::now().timestamp_millis();
            db.execute("INSERT INTO saved_playlists (title, mode, tracks_json, created_at_millis, companion_id)
                        VALUES (?, 'library', ?, ?, ?)", params![remote.title.trim(), serde_json::to_string(&tracks)?, now, remote.id.to_string()])?;
        }
    }
    for row in unlinked {
        db.execute(
            "UPDATE saved_playlists SET companion_id = ? WHERE id = ?",
            params![Uuid::new_v4().to_string(), row.id],
        )?;
    }
    if !incoming.likes.is_empty() {
        if let Some(mut row) = liked {
            if add_tracks(&mut row.tracks, &incoming.likes) {
                db.execute(
                    "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?",
                    params![serde_json::to_string(&row.tracks)?, row.id],
                )?;
            }
        } else {
            let mut tracks = Vec::new();
            if add_tracks(&mut tracks, &incoming.likes) {
                db.execute("INSERT INTO saved_playlists (title, subtitle, mode, tracks_json, created_at_millis, is_pinned)
                            VALUES ('Liked Songs', 'Your loved tracks', 'liked', ?, ?, 1)",
                           params![serde_json::to_string(&tracks)?, chrono::Utc::now().timestamp_millis()])?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum ExportStage {
    #[default]
    Likes,
    Playlists,
    History,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ExportCursor {
    stage: ExportStage,
    #[serde(default)]
    like_index: usize,
    #[serde(default)]
    playlist_index: usize,
    #[serde(default)]
    track_index: usize,
    #[serde(default)]
    history_played_at: i64,
    #[serde(default)]
    history_id: i64,
}

fn encode_cursor(cursor: &ExportCursor) -> Result<String, serde_json::Error> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?))
}

fn decode_cursor(raw: &str) -> Result<ExportCursor, SyncError> {
    let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| SyncError::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| SyncError::Invalid)
}

fn snapshot_has_items(snapshot: &LibrarySnapshot) -> bool {
    !snapshot.playlists.is_empty() || !snapshot.likes.is_empty() || !snapshot.history.is_empty()
}

fn export_page_inner(
    db: &Connection,
    cursor: Option<&ExportCursor>,
    page_limit: usize,
) -> Result<LibrarySnapshot, Box<dyn std::error::Error>> {
    let mut snapshot = LibrarySnapshot::default();
    let mut used_bytes = ENVELOPE_OVERHEAD;
    let mut cursor = cursor.cloned().unwrap_or_default();

    if cursor.stage != ExportStage::History {
        let mut liked_tracks = Vec::new();
        let mut found_liked = false;
        let mut playlists = Vec::new();
        for row in read_playlists(db)? {
            let tracks: Vec<SyncTrack> = row
                .tracks
                .into_iter()
                .filter_map(SyncTrack::from_stored)
                .collect();
            if row.mode == "liked" {
                if !found_liked {
                    liked_tracks = tracks;
                    found_liked = true;
                }
            } else if let Some(id) = row.companion_id.filter(|_| !row.title.trim().is_empty()) {
                playlists.push((id, row.title, tracks));
            }
        }

        if cursor.stage == ExportStage::Likes {
            for (idx, track) in liked_tracks.into_iter().enumerate().skip(cursor.like_index) {
                let item_bytes = serde_json::to_vec(&track)?.len() + 1;
                if snapshot_has_items(&snapshot) && used_bytes + item_bytes > page_limit {
                    snapshot.next_cursor = Some(encode_cursor(&ExportCursor {
                        stage: ExportStage::Likes,
                        like_index: idx,
                        ..Default::default()
                    })?);
                    return Ok(snapshot);
                }
                snapshot.likes.push(track);
                used_bytes += item_bytes;
            }
            cursor = ExportCursor {
                stage: ExportStage::Playlists,
                ..Default::default()
            };
        }

        if cursor.stage == ExportStage::Playlists {
            for (p_idx, (id, title, tracks)) in
                playlists.into_iter().enumerate().skip(cursor.playlist_index)
            {
                let start_t = if p_idx == cursor.playlist_index {
                    cursor.track_index
                } else {
                    0
                };
                if start_t == 0 && tracks.is_empty() {
                    let empty = SyncPlaylist {
                        id,
                        title,
                        tracks: Vec::new(),
                    };
                    let item_bytes = serde_json::to_vec(&empty)?.len() + 1;
                    if snapshot_has_items(&snapshot) && used_bytes + item_bytes > page_limit {
                        snapshot.next_cursor = Some(encode_cursor(&ExportCursor {
                            stage: ExportStage::Playlists,
                            playlist_index: p_idx,
                            track_index: 0,
                            ..Default::default()
                        })?);
                        return Ok(snapshot);
                    }
                    snapshot.playlists.push(empty);
                    used_bytes += item_bytes;
                    continue;
                }
                if start_t >= tracks.len() {
                    continue;
                }
                let mut chunk = SyncPlaylist {
                    id,
                    title,
                    tracks: Vec::new(),
                };
                let header_bytes = serde_json::to_vec(&chunk)?.len() + 1;
                if snapshot_has_items(&snapshot) && used_bytes + header_bytes > page_limit {
                    snapshot.next_cursor = Some(encode_cursor(&ExportCursor {
                        stage: ExportStage::Playlists,
                        playlist_index: p_idx,
                        track_index: start_t,
                        ..Default::default()
                    })?);
                    return Ok(snapshot);
                }
                used_bytes += header_bytes;
                for (offset, track) in tracks.into_iter().skip(start_t).enumerate() {
                    let t_idx = start_t + offset;
                    let item_bytes = serde_json::to_vec(&track)?.len() + 1;
                    if (snapshot_has_items(&snapshot) || !chunk.tracks.is_empty())
                        && used_bytes + item_bytes > page_limit
                    {
                        if !chunk.tracks.is_empty() {
                            snapshot.playlists.push(chunk);
                        }
                        snapshot.next_cursor = Some(encode_cursor(&ExportCursor {
                            stage: ExportStage::Playlists,
                            playlist_index: p_idx,
                            track_index: t_idx,
                            ..Default::default()
                        })?);
                        return Ok(snapshot);
                    }
                    chunk.tracks.push(track);
                    used_bytes += item_bytes;
                }
                if !chunk.tracks.is_empty() {
                    snapshot.playlists.push(chunk);
                }
            }
            cursor = ExportCursor {
                stage: ExportStage::History,
                ..Default::default()
            };
        }
    }

    let mut last_played_at = cursor.history_played_at;
    let mut last_id = cursor.history_id;
    let mut stmt = db.prepare(
        "SELECT id, title, artist, album, duration_ms, played_at_millis
         FROM local_plays
         WHERE title <> '' AND played_at_millis > 0
           AND (played_at_millis > ?1 OR (played_at_millis = ?1 AND id > ?2))
         ORDER BY played_at_millis ASC, id ASC
         LIMIT ?3",
    )?;
    loop {
        let mut rows = stmt.query(params![last_played_at, last_id, HISTORY_EXPORT_BATCH])?;
        let mut count = 0i64;
        while let Some(r) = rows.next()? {
            count += 1;
            let row_id: i64 = r.get(0)?;
            let listen = SyncListen {
                title: r.get(1)?,
                artist: r.get(2)?,
                album: r.get(3)?,
                duration_ms: r.get(4)?,
                played_at_millis: r.get(5)?,
            };
            let item_bytes = serde_json::to_vec(&listen)?.len() + 1;
            if snapshot_has_items(&snapshot) && used_bytes + item_bytes > page_limit {
                snapshot.next_cursor = Some(encode_cursor(&ExportCursor {
                    stage: ExportStage::History,
                    history_played_at: last_played_at,
                    history_id: last_id,
                    ..Default::default()
                })?);
                return Ok(snapshot);
            }
            last_played_at = listen.played_at_millis;
            last_id = row_id;
            snapshot.history.push(listen);
            used_bytes += item_bytes;
        }
        if count < HISTORY_EXPORT_BATCH {
            break;
        }
    }

    Ok(snapshot)
}

fn export_page_checked(
    db: &Connection,
    cursor: Option<&ExportCursor>,
    page_limit: usize,
) -> Result<Vec<u8>, SyncError> {
    let snapshot = export_page_inner(db, cursor, page_limit).map_err(|_| SyncError::Storage)?;
    let wire = serde_json::to_vec(&snapshot).map_err(|_| SyncError::Storage)?;
    if wire.len() > LIBRARY_BODY_LIMIT {
        return Err(SyncError::TooLarge);
    }
    Ok(wire)
}

#[derive(Debug)]
pub(crate) enum SyncError {
    Invalid,
    TooLarge,
    Storage,
}

#[cfg(test)]
pub(crate) fn exchange(db: &AppDatabase, incoming: &LibrarySnapshot) -> Result<Vec<u8>, SyncError> {
    exchange_with_limit(db, incoming, None, true, LIBRARY_PAGE_LIMIT)
}

pub(crate) fn exchange_with_limit(
    db: &AppDatabase,
    incoming: &LibrarySnapshot,
    cursor: Option<&str>,
    export: bool,
    page_limit: usize,
) -> Result<Vec<u8>, SyncError> {
    let mut playlist_ids = HashSet::new();
    if incoming
        .playlists
        .iter()
        .any(|p| p.title.trim().is_empty() || p.title.len() > 4096 || !playlist_ids.insert(p.id))
    {
        return Err(SyncError::Invalid);
    }
    let parsed_cursor = if export {
        cursor.filter(|s| !s.is_empty()).map(decode_cursor).transpose()?
    } else {
        None
    };
    db.with_conn(|conn| -> Result<Vec<u8>, SyncError> {
        let tx = conn.unchecked_transaction().map_err(|_| SyncError::Storage)?;
        merge_playlists(&tx, read_playlists(&tx).map_err(|_| SyncError::Storage)?, incoming)
            .map_err(|_| SyncError::Storage)?;
        if !incoming.history.is_empty() {
            let mut seen = read_history_keys(&tx).map_err(|_| SyncError::Storage)?;
            let mut insert = tx
                .prepare_cached("INSERT INTO local_plays (title, artist, album, duration_ms, played_at_millis) VALUES (?, ?, ?, ?, ?)")
                .map_err(|_| SyncError::Storage)?;
            for event in &incoming.history {
                if event.played_at_millis > 0 && !event.title.trim().is_empty() && seen.insert(event.key()) {
                    insert
                        .execute(params![event.title, event.artist, event.album, event.duration_ms.max(0), event.played_at_millis])
                        .map_err(|_| SyncError::Storage)?;
                }
            }
        }
        tx.commit().map_err(|_| SyncError::Storage)?;
        if export {
            export_page_checked(conn, parsed_cursor.as_ref(), page_limit)
        } else {
            serde_json::to_vec(&LibrarySnapshot::default()).map_err(|_| SyncError::Storage)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sync_links_an_identical_existing_playlist() {
        let db = AppDatabase::in_memory();
        let id = Uuid::new_v4();
        let track = SyncTrack {
            video_id: "abcdefghijk".into(),
            name: "Song".into(),
            artist: "Artist".into(),
            album: String::new(),
            duration_seconds: 100,
        };
        db.with_conn(|conn| conn.execute(
            "INSERT INTO saved_playlists (id, title, mode, tracks_json) VALUES (1, 'Same mix', 'custom', ?)",
            [serde_json::to_string(&[track.to_stored()]).unwrap()],
        ).unwrap());
        let reply = exchange(
            &db,
            &LibrarySnapshot {
                playlists: vec![SyncPlaylist {
                    id,
                    title: "Same mix".into(),
                    tracks: vec![track],
                }],
                ..LibrarySnapshot::default()
            },
        )
        .unwrap();
        let merged: LibrarySnapshot = serde_json::from_slice(&reply).unwrap();
        assert_eq!(merged.playlists.len(), 1);
        assert_eq!(merged.playlists[0].id, id);
    }

    #[test]
    fn retries_preserve_local_tracks_and_merge_each_remote_item_once() {
        let db = AppDatabase::in_memory();
        let stored = StoredTrack {
            name: "Offline".into(),
            playback_url: "file:///private/song.flac".into(),
            ..StoredTrack::default()
        };
        db.with_conn(|conn| conn.execute(
            "INSERT INTO saved_playlists (id, title, mode, tracks_json) VALUES (1, 'Local playlist', 'custom', ?)",
            [serde_json::to_string(&[stored]).unwrap()],
        ).unwrap());

        let blank = LibrarySnapshot::default();
        let first: LibrarySnapshot =
            serde_json::from_slice(&exchange(&db, &blank).unwrap()).unwrap();
        assert!(first.playlists[0].tracks.is_empty());
        let id = first.playlists[0].id;
        let payload: LibrarySnapshot = serde_json::from_value(serde_json::json!({
            "playlists": [{"id": id, "title": "Remote rename", "tracks": [{
                "videoId": "abcdefghijk", "name": "Song", "artist": "Artist", "album": "Album", "durationSeconds": 150
            }]}],
            "likes": [{"videoId": "abcdefghijk", "name": "Song", "artist": "Artist", "album": "Album", "durationSeconds": 150}],
            "history": [{"title": "Song", "artist": "Artist", "album": "Album", "durationMs": 150000, "playedAtMillis": 12345321}]
        })).unwrap();
        exchange(&db, &payload).unwrap();
        let reply = exchange(&db, &payload).unwrap();
        let merged: LibrarySnapshot = serde_json::from_slice(&reply).unwrap();
        assert_eq!(merged.playlists.len(), 1);
        assert_eq!(merged.playlists[0].id, id);
        assert_eq!(merged.playlists[0].title, "Local playlist");
        assert_eq!(merged.playlists[0].tracks.len(), 1);
        assert_eq!(merged.likes.len(), 1);
        assert_eq!(merged.history.len(), 1);
        assert!(!String::from_utf8(reply).unwrap().contains("file:///"));
        db.with_conn(|conn| assert_eq!(read_playlists(conn).unwrap()[0].tracks.len(), 2));
    }

    #[test]
    fn paginated_exchange_commits_and_splits_large_libraries_without_loss() {
        let db = AppDatabase::in_memory();
        db.with_conn(|conn| {
            for i in 1..=25 {
                conn.execute(
                    "INSERT INTO local_plays (title, artist, album, duration_ms, played_at_millis) VALUES (?, ?, 'Album', 180000, ?)",
                    params![format!("Song {i}"), format!("Artist {i}"), i as i64 * 1000],
                )
                .unwrap();
            }
        });
        let incoming: LibrarySnapshot = serde_json::from_value(serde_json::json!({
            "playlists": [{
                "id": Uuid::new_v4(),
                "title": "Synced Mix",
                "tracks": [
                    {"videoId": "aaaaaaaaaaa", "name": "One", "artist": "A", "album": "Al", "durationSeconds": 100},
                    {"videoId": "bbbbbbbbbbb", "name": "Two", "artist": "B", "album": "Al", "durationSeconds": 110},
                    {"videoId": "ccccccccccc", "name": "Three", "artist": "C", "album": "Al", "durationSeconds": 120}
                ]
            }],
            "likes": [
                {"videoId": "ddddddddddd", "name": "Liked 1", "artist": "D", "album": "Al", "durationSeconds": 130},
                {"videoId": "eeeeeeeeeee", "name": "Liked 2", "artist": "E", "album": "Al", "durationSeconds": 140}
            ],
            "history": [
                {"title": "Phone Song", "artist": "P", "album": "Al", "durationMs": 150000, "playedAtMillis": 500}
            ]
        }))
        .unwrap();

        let mut pages = 0usize;
        let mut cursor: Option<String> = None;
        let mut all_likes = Vec::new();
        let mut playlist_tracks = Vec::new();
        let mut all_history = Vec::new();
        loop {
            let wire = if pages == 0 {
                exchange_with_limit(&db, &incoming, None, true, 512).unwrap()
            } else {
                exchange_with_limit(
                    &db,
                    &LibrarySnapshot::default(),
                    cursor.as_deref(),
                    true,
                    512,
                )
                .unwrap()
            };
            pages += 1;
            let page: LibrarySnapshot = serde_json::from_slice(&wire).unwrap();
            all_likes.extend(page.likes);
            for p in page.playlists {
                playlist_tracks.extend(p.tracks);
            }
            all_history.extend(page.history);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
            assert!(pages < 100, "pagination did not terminate");
        }

        assert!(pages > 1);
        assert_eq!(all_likes.len(), 2);
        assert_eq!(playlist_tracks.len(), 3);
        assert_eq!(all_history.len(), 26);
        assert_eq!(all_history[0].title, "Phone Song");
        assert_eq!(all_history[25].title, "Song 25");
        assert_eq!(db.local_plays_count(), 26);
    }
}

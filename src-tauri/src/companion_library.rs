use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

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

pub(crate) struct LibrarySync {
    pub(crate) db: Arc<AppDatabase>,
    pub(crate) playlists: Arc<PlaylistRepository>,
    pub(crate) app_handle: Arc<Mutex<Option<AppHandle>>>,
}

impl LibrarySync {
    pub(crate) fn sync(&self, incoming: &LibrarySnapshot) -> Result<Vec<u8>, SyncError> {
        let wire = exchange(&self.db, incoming)?;
        self.playlists.refresh();
        let handle = self.app_handle.lock().ok().and_then(|h| h.clone());
        if let Some(handle) = handle {
            let _ = handle.emit("companion-library-synced", ());
        }
        Ok(wire)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct LibrarySnapshot {
    playlists: Vec<SyncPlaylist>,
    likes: Vec<SyncTrack>,
    history: Vec<SyncListen>,
}

#[derive(Serialize, Deserialize)]
struct SyncPlaylist {
    id: Uuid,
    title: String,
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

impl SyncListen {
    fn key(&self) -> (String, String, i64) {
        (
            self.title.trim().to_lowercase(),
            self.artist.trim().to_lowercase(),
            self.played_at_millis / 1000,
        )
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

fn read_history(db: &Connection) -> rusqlite::Result<Vec<SyncListen>> {
    let mut stmt = db.prepare(
        "SELECT title, artist, album, duration_ms, played_at_millis FROM local_plays
         WHERE title <> '' AND played_at_millis > 0 ORDER BY played_at_millis, id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SyncListen {
            title: r.get(0)?,
            artist: r.get(1)?,
            album: r.get(2)?,
            duration_ms: r.get(3)?,
            played_at_millis: r.get(4)?,
        })
    })?;
    rows.collect()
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

fn export(db: &Connection) -> rusqlite::Result<LibrarySnapshot> {
    let mut snapshot = LibrarySnapshot::default();
    for row in read_playlists(db)? {
        let tracks = row.tracks.into_iter().filter_map(SyncTrack::from_stored);
        if row.mode == "liked" {
            snapshot.likes.extend(tracks);
        } else if let Some(id) = row.companion_id.filter(|_| !row.title.trim().is_empty()) {
            snapshot.playlists.push(SyncPlaylist {
                id,
                title: row.title,
                tracks: tracks.collect(),
            });
        }
    }
    snapshot.history = read_history(db)?;
    Ok(snapshot)
}

#[derive(Debug)]
pub(crate) enum SyncError {
    Invalid,
    TooLarge,
    Storage,
}

pub(crate) fn exchange(db: &AppDatabase, incoming: &LibrarySnapshot) -> Result<Vec<u8>, SyncError> {
    let mut playlist_ids = HashSet::new();
    if incoming
        .playlists
        .iter()
        .any(|p| p.title.trim().is_empty() || p.title.len() > 4096 || !playlist_ids.insert(p.id))
    {
        return Err(SyncError::Invalid);
    }
    db.with_conn(|conn| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let tx = conn.unchecked_transaction()?;
        merge_playlists(&tx, read_playlists(&tx)?, incoming)?;
        if !incoming.history.is_empty() {
            let mut seen: HashSet<_> = read_history(&tx)?.iter().map(SyncListen::key).collect();
            let mut insert = tx.prepare_cached("INSERT INTO local_plays (title, artist, album, duration_ms, played_at_millis) VALUES (?, ?, ?, ?, ?)")?;
            for event in &incoming.history {
                if event.played_at_millis > 0 && !event.title.trim().is_empty() && seen.insert(event.key()) {
                    insert.execute(params![event.title, event.artist, event.album, event.duration_ms.max(0), event.played_at_millis])?;
                }
            }
        }
        let wire = serde_json::to_vec(&export(&tx)?)?;
        if wire.len() <= LIBRARY_BODY_LIMIT { tx.commit()?; }
        Ok(wire)
    }).map_err(|_| SyncError::Storage).and_then(|wire| {
        if wire.len() > LIBRARY_BODY_LIMIT { Err(SyncError::TooLarge) } else { Ok(wire) }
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
}

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, RwLock};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::models::stream_models::PlayableTrack;

use super::app_database::AppDatabase;

pub const LIKED_MODE: &str = "liked";
pub const LIKED_TITLE: &str = "Liked Songs";
pub const LOCAL_MODE: &str = "local";
pub const LOCAL_TITLE: &str = "Local songs";
/// A playlist made in the Library from songs on this PC. Never mirrored
/// to YouTube Music (only `custom` is), and listed only in the Library.
pub const LIBRARY_MODE: &str = "library";

fn de_flexible_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let v = Option::<Value>::deserialize(deserializer)?;
    Ok(match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    })
}

/// Stored playlist track (JSON-serialised inside `saved_playlists`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredTrack {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artwork_url: String,
    #[serde(default, alias = "youtubeVideoId")]
    pub video_id: String,
    #[serde(default)]
    pub album: String,
    #[serde(default, deserialize_with = "de_flexible_i64")]
    pub duration_seconds: i64,
    /// On-disk path for a Local songs row. Empty for streamed tracks.
    #[serde(default)]
    pub playback_url: String,
    /// When the row was added. Zero on playlists saved before this field.
    #[serde(default, deserialize_with = "de_flexible_i64")]
    pub added_at_millis: i64,
}

impl StoredTrack {
    pub fn key(&self) -> String {
        format!("{}|{}", self.name.to_lowercase(), self.artist.to_lowercase())
    }

    pub fn to_playable(&self) -> PlayableTrack {
        PlayableTrack {
            title: self.name.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            artwork_url: self.artwork_url.clone(),
            video_id: self.video_id.clone(),
            playback_url: self.playback_url.clone(),
            playback_mime_type: String::new(),
            duration_ms: self.duration_seconds.max(0) * 1000,
            is_podcast: false,
        }
    }
}

/// Saved playlist entity. Mirrors Android `SavedPlaylist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPlaylist {
    pub id: i64,
    pub title: String,
    pub subtitle: String,
    pub mode: String,
    pub tracks: Vec<StoredTrack>,
    pub created_at_millis: i64,
    pub is_pinned: bool,
    pub custom_cover_uri: String,
}

impl SavedPlaylist {
    pub const LIKED_MODE: &'static str = LIKED_MODE;
    pub const LIKED_TITLE: &'static str = LIKED_TITLE;
    pub const LOCAL_MODE: &'static str = LOCAL_MODE;
    pub const LOCAL_TITLE: &'static str = LOCAL_TITLE;
    pub const LIBRARY_MODE: &'static str = LIBRARY_MODE;

    pub fn is_liked_songs(&self) -> bool {
        self.mode == LIKED_MODE
            || self.title.eq_ignore_ascii_case(LIKED_TITLE)
            || self.title.eq_ignore_ascii_case("liked music")
    }

    pub fn is_local(&self) -> bool {
        self.mode == LOCAL_MODE || self.title.eq_ignore_ascii_case(LOCAL_TITLE)
    }

    pub fn is_library(&self) -> bool {
        self.mode == LIBRARY_MODE
    }
}

/// Playlist + liked-songs repository backed by SQLite.
/// Mirrors Android `PlaylistRepository` + `LikedSongsManager`.
pub struct PlaylistRepository {
    db: Arc<AppDatabase>,
    state: RwLock<Vec<SavedPlaylist>>,
}

impl PlaylistRepository {
    pub fn new(db: Arc<AppDatabase>) -> Self {
        let repo = Self {
            db,
            state: RwLock::new(Vec::new()),
        };
        repo.refresh();
        repo.collapse_duplicate_liked_rows();
        repo
    }

    /// Current rows snapshot.
    pub fn all(&self) -> Vec<SavedPlaylist> {
        self.state.read().map(|g| g.clone()).unwrap_or_default()
    }

    fn load_rows(conn: &Connection) -> Vec<SavedPlaylist> {
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, title, subtitle, mode, tracks_json, created_at_millis, \
             is_pinned, custom_cover_uri FROM saved_playlists \
             ORDER BY is_pinned DESC, created_at_millis DESC;",
        ) else {
            return Vec::new();
        };
        let Ok(mapped) = stmt.query_map([], |r| {
            let tracks_json: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
            let tracks: Vec<StoredTrack> =
                serde_json::from_str::<Vec<StoredTrack>>(&tracks_json).unwrap_or_default();
            Ok(SavedPlaylist {
                id: r.get(0)?,
                title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                subtitle: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                mode: r
                    .get::<_, Option<String>>(3)?
                    .unwrap_or_else(|| "custom".to_string()),
                tracks,
                created_at_millis: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                is_pinned: r.get::<_, Option<i64>>(6)?.unwrap_or(0) == 1,
                custom_cover_uri: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
            })
        }) else {
            return Vec::new();
        };
        mapped.filter_map(Result::ok).collect()
    }

    fn refresh_with_conn(&self, conn: &Connection) {
        let rows = Self::load_rows(conn);
        if let Ok(mut guard) = self.state.write() {
            *guard = rows;
        }
    }

    pub fn refresh(&self) {
        self.db.with_conn(|conn| self.refresh_with_conn(conn));
    }

    /// Collapses pre-existing duplicate Liked Songs rows into the one with the
    /// most tracks, merging distinct tracks and deleting leftovers from SQLite.
    pub fn collapse_duplicate_liked_rows(&self) {
        let mut liked: Vec<SavedPlaylist> = self
            .all()
            .into_iter()
            .filter(SavedPlaylist::is_liked_songs)
            .collect();
        if liked.len() <= 1 {
            return;
        }
        liked.sort_by(|a, b| {
            let cmp = b.tracks.len().cmp(&a.tracks.len());
            if cmp != std::cmp::Ordering::Equal {
                return cmp;
            }
            a.created_at_millis.cmp(&b.created_at_millis)
        });
        let keeper_id = liked[0].id;
        let other_ids: Vec<i64> = liked[1..].iter().map(|p| p.id).collect();

        let mut seen = HashSet::new();
        let mut merged = Vec::new();
        for p in liked {
            for t in p.tracks {
                if seen.insert(t.key()) {
                    merged.push(t);
                }
            }
        }

        let encoded = serde_json::to_string(&merged).unwrap_or_else(|_| "[]".to_string());
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET title = ?, subtitle = ?, mode = ?, tracks_json = ? WHERE id = ?;",
                params![LIKED_TITLE, "Your loved tracks", LIKED_MODE, encoded, keeper_id],
            );
            for other_id in other_ids {
                let _ = conn.execute("DELETE FROM saved_playlists WHERE id = ?;", [other_id]);
            }
        });
        self.refresh();
    }

    fn new_id(&self) -> i64 {
        let now = Utc::now().timestamp_millis();
        let max_id: i64 = self.db.with_conn(|conn| {
            conn.query_row("SELECT MAX(id) FROM saved_playlists;", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()
            .flatten()
            .unwrap_or(0)
        });
        if now > max_id {
            now
        } else {
            max_id + 1
        }
    }

    pub fn ensure_liked_songs(&self) -> SavedPlaylist {
        self.collapse_duplicate_liked_rows();
        if let Some(existing) = self.all().into_iter().find(SavedPlaylist::is_liked_songs) {
            return existing;
        }
        let id = self.new_id();
        let now = Utc::now().timestamp_millis();
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "INSERT INTO saved_playlists(id, title, subtitle, mode, tracks_json, created_at_millis, is_pinned) \
                 VALUES(?, ?, ?, ?, ?, ?, 1);",
                params![id, LIKED_TITLE, "Your loved tracks", LIKED_MODE, "[]", now],
            );
        });
        self.refresh();
        self.all()
            .into_iter()
            .find(SavedPlaylist::is_liked_songs)
            .expect("liked songs row just inserted")
    }

    pub fn liked_keys(&self) -> HashSet<String> {
        let Some(liked) = self.all().into_iter().find(SavedPlaylist::is_liked_songs) else {
            return HashSet::new();
        };
        liked.tracks.iter().map(StoredTrack::key).collect()
    }

    pub fn create_custom(&self, title: &str) -> SavedPlaylist {
        let clean = title.trim();
        if clean.eq_ignore_ascii_case(LIKED_TITLE) || clean.eq_ignore_ascii_case("liked music") {
            return self.ensure_liked_songs();
        }
        if let Some(existing) = self
            .all()
            .into_iter()
            .find(|p| p.mode == "custom" && p.title.eq_ignore_ascii_case(clean))
        {
            return existing;
        }

        let id = self.new_id();
        let now = Utc::now().timestamp_millis();
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "INSERT INTO saved_playlists(id, title, mode, tracks_json, created_at_millis) \
                 VALUES(?, ?, ?, ?, ?);",
                params![id, clean, "custom", "[]", now],
            );
        });
        self.refresh();
        self.all()
            .into_iter()
            .find(|p| p.id == id)
            .expect("custom playlist just inserted")
    }

    pub fn rename(&self, id: i64, title: &str) {
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET title = ? WHERE id = ?;",
                params![title.trim(), id],
            );
            self.refresh_with_conn(conn);
        });
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) {
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET is_pinned = ? WHERE id = ?;",
                params![if pinned { 1 } else { 0 }, id],
            );
            self.refresh_with_conn(conn);
        });
    }

    pub fn delete(&self, id: i64) {
        self.db.with_conn(|conn| {
            let _ = conn.execute("DELETE FROM saved_playlists WHERE id = ?;", [id]);
            self.refresh_with_conn(conn);
        });
    }

    /// Reads and updates `tracks_json` inside one database lock + transaction so
    /// concurrent SQLite merges (e.g. LAN companion sync) are never overwritten.
    fn edit_tracks<F>(&self, id: i64, edit: F) -> bool
    where
        F: FnOnce(&mut Vec<StoredTrack>) -> bool,
    {
        self.db.with_conn(|conn| {
            let Ok(tx) = conn.unchecked_transaction() else {
                return false;
            };
            let Ok(Some(raw)) = tx
                .query_row(
                    "SELECT tracks_json FROM saved_playlists WHERE id = ?;",
                    [id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            else {
                return false;
            };
            let mut tracks: Vec<StoredTrack> = raw
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            if !edit(&mut tracks) {
                return false;
            }
            let encoded = serde_json::to_string(&tracks).unwrap_or_else(|_| "[]".to_string());
            if tx
                .execute(
                    "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?;",
                    params![encoded, id],
                )
                .is_err()
            {
                return false;
            }
            if tx.commit().is_err() {
                return false;
            }
            self.refresh_with_conn(conn);
            true
        })
    }

    pub fn add_track(&self, id: i64, track: StoredTrack) -> bool {
        self.edit_tracks(id, |tracks| {
            let key = track.key();
            if tracks.iter().any(|t| t.key() == key) {
                return false;
            }
            let stamped = if track.added_at_millis == 0 {
                StoredTrack {
                    added_at_millis: Utc::now().timestamp_millis(),
                    ..track
                }
            } else {
                track
            };
            tracks.push(stamped);
            true
        })
    }

    pub fn remove_track(&self, id: i64, track_key: &str) {
        self.edit_tracks(id, |tracks| {
            let before = tracks.len();
            tracks.retain(|t| t.key() != track_key);
            tracks.len() != before
        });
    }

    /// One atomic edit: drop `remove_keys`, then append `add` (deduped by `name|artist`).
    pub fn apply_batch(&self, id: i64, add: &[StoredTrack], remove_keys: &HashSet<String>) {
        if add.is_empty() && remove_keys.is_empty() {
            return;
        }
        self.edit_tracks(id, |tracks| {
            let before = tracks.len();
            tracks.retain(|t| !remove_keys.contains(&t.key()));
            let mut changed = tracks.len() != before;
            let mut seen: HashSet<String> = tracks.iter().map(StoredTrack::key).collect();
            let now = Utc::now().timestamp_millis();
            for t in add {
                if !seen.insert(t.key()) {
                    continue;
                }
                let mut copy = t.clone();
                if copy.added_at_millis == 0 {
                    copy.added_at_millis = now;
                }
                tracks.push(copy);
                changed = true;
            }
            changed
        });
    }

    pub fn replace_tracks(&self, id: i64, tracks: &[StoredTrack]) {
        let encoded = serde_json::to_string(tracks).unwrap_or_else(|_| "[]".to_string());
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?;",
                params![encoded, id],
            );
            self.refresh_with_conn(conn);
        });
    }

    pub fn normalize_track_path(path: &str) -> String {
        let trimmed = path.trim();
        let cleaned = if trimmed.starts_with("file://") {
            url::Url::parse(trimmed)
                .ok()
                .and_then(|u| u.to_file_path().ok())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| trimmed.to_string())
        } else {
            trimmed.to_string()
        };
        let normalized = cleaned.replace('\\', "/");
        #[cfg(windows)]
        {
            return normalized.to_lowercase();
        }
        normalized
    }

    /// Removes any track whose normalized `playback_url` is in `normalized_paths`
    /// across every saved playlist in a single SQLite transaction.
    pub fn remove_tracks_by_paths(&self, normalized_paths: &HashSet<String>) -> usize {
        if normalized_paths.is_empty() {
            return 0;
        }
        self.db.with_conn(|conn| {
            let Ok(tx) = conn.unchecked_transaction() else {
                return 0;
            };
            let rows: Vec<(i64, String)> = {
                let Ok(mut stmt) =
                    tx.prepare("SELECT id, tracks_json FROM saved_playlists;")
                else {
                    return 0;
                };
                let Ok(mapped) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    ))
                }) else {
                    return 0;
                };
                mapped.filter_map(Result::ok).collect()
            };

            let mut removed_total = 0usize;
            for (id, raw) in rows {
                let mut tracks: Vec<StoredTrack> =
                    serde_json::from_str(&raw).unwrap_or_default();
                let before = tracks.len();
                tracks.retain(|t| {
                    if t.playback_url.trim().is_empty() {
                        return true;
                    }
                    !normalized_paths.contains(&Self::normalize_track_path(&t.playback_url))
                });
                let diff = before - tracks.len();
                if diff > 0 {
                    let encoded =
                        serde_json::to_string(&tracks).unwrap_or_else(|_| "[]".to_string());
                    if tx
                        .execute(
                            "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?;",
                            params![encoded, id],
                        )
                        .is_ok()
                    {
                        removed_total += diff;
                    }
                }
            }
            if tx.commit().is_ok() {
                self.refresh_with_conn(conn);
                removed_total
            } else {
                0
            }
        })
    }

    /// New Library playlist (`mode: library`).
    pub fn create_library(&self, title: &str) -> SavedPlaylist {
        let id = self.new_id();
        let now = Utc::now().timestamp_millis();
        let trimmed = title.trim();
        let clean = if trimmed.is_empty() {
            "New playlist"
        } else {
            trimmed
        };
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "INSERT INTO saved_playlists(id, title, subtitle, mode, tracks_json, created_at_millis, is_pinned) \
                 VALUES(?, ?, ?, ?, ?, ?, 0);",
                params![id, clean, "On this PC", LIBRARY_MODE, "[]", now],
            );
        });
        self.refresh();
        self.all()
            .into_iter()
            .find(|p| p.id == id)
            .expect("library playlist just inserted")
    }

    pub fn ensure_local_songs(&self) -> SavedPlaylist {
        if let Some(existing) = self.all().into_iter().find(SavedPlaylist::is_local) {
            return existing;
        }
        let id = self.new_id();
        let now = Utc::now().timestamp_millis();
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "INSERT INTO saved_playlists(id, title, subtitle, mode, tracks_json, created_at_millis, is_pinned) \
                 VALUES(?, ?, ?, ?, ?, ?, 0);",
                params![
                    id,
                    LOCAL_TITLE,
                    "Files from folders you added",
                    LOCAL_MODE,
                    "[]",
                    now
                ],
            );
        });
        self.refresh();
        self.all()
            .into_iter()
            .find(|p| p.id == id)
            .expect("local songs playlist just inserted")
    }

    pub fn save_generated(&self, title: &str, tracks: &[StoredTrack]) -> SavedPlaylist {
        let trimmed = title.trim();
        let clean = if trimmed.is_empty() {
            "Generated mix"
        } else {
            trimmed
        };
        if let Some(existing) = self
            .all()
            .into_iter()
            .find(|p| p.mode == "custom" && p.title.eq_ignore_ascii_case(clean))
        {
            self.replace_tracks(existing.id, tracks);
            return self
                .all()
                .into_iter()
                .find(|p| p.id == existing.id)
                .unwrap_or(existing);
        }
        let created = self.create_custom(clean);
        self.replace_tracks(created.id, tracks);
        self.all()
            .into_iter()
            .find(|p| p.id == created.id)
            .unwrap_or(created)
    }

    pub fn set_custom_cover(
        &self,
        id: i64,
        source_path: &Path,
        app_support_dir: &Path,
    ) -> std::io::Result<String> {
        let covers = app_support_dir.join("playlist_covers");
        fs::create_dir_all(&covers)?;
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .unwrap_or("jpg");
        let dest = covers.join(format!("{id}.{ext}"));
        fs::copy(source_path, &dest)?;
        let dest_str = dest.to_string_lossy().into_owned();
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET custom_cover_uri = ? WHERE id = ?;",
                params![dest_str, id],
            );
        });
        self.refresh();
        Ok(dest_str)
    }

    pub fn set_custom_cover_uri(&self, id: i64, uri: &str) {
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "UPDATE saved_playlists SET custom_cover_uri = ? WHERE id = ?;",
                params![uri.trim(), id],
            );
        });
        self.refresh();
    }

    /// Idempotent like toggle; returns new liked state.
    pub fn toggle_liked(&self, track: StoredTrack) -> bool {
        let liked = self.ensure_liked_songs();
        let key = track.key();
        let is_liked = liked.tracks.iter().any(|t| t.key() == key);
        if is_liked {
            self.remove_track(liked.id, &key);
            false
        } else {
            self.add_track(liked.id, track);
            true
        }
    }

    /// Insert or replace one playlist row from a backup.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_backup_row(
        &self,
        id: i64,
        title: &str,
        subtitle: &str,
        mode: &str,
        tracks_json: &str,
        created_at_millis: i64,
        is_pinned: bool,
        discover_signature: Option<&str>,
        custom_cover_uri: Option<&str>,
    ) {
        self.db.with_conn(|conn| {
            let _ = conn.execute(
                "INSERT INTO saved_playlists(\
                 id, title, subtitle, mode, tracks_json, created_at_millis, \
                 discover_signature, custom_cover_uri, is_pinned) \
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(id) DO UPDATE SET \
                 title = excluded.title, subtitle = excluded.subtitle, \
                 mode = excluded.mode, tracks_json = excluded.tracks_json, \
                 created_at_millis = excluded.created_at_millis, \
                 discover_signature = excluded.discover_signature, \
                 custom_cover_uri = excluded.custom_cover_uri, \
                 is_pinned = excluded.is_pinned;",
                params![
                    id,
                    title,
                    subtitle,
                    mode,
                    tracks_json,
                    created_at_millis,
                    discover_signature,
                    custom_cover_uri,
                    if is_pinned { 1 } else { 0 },
                ],
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_duplicate_liked_rows_and_toggle_liked() {
        let db = Arc::new(AppDatabase::in_memory());
        db.with_conn(|conn| {
            let t1 = serde_json::to_string(&vec![StoredTrack {
                name: "Song A".to_string(),
                artist: "Artist 1".to_string(),
                ..Default::default()
            }])
            .unwrap();
            let t2 = serde_json::to_string(&vec![
                StoredTrack {
                    name: "Song A".to_string(),
                    artist: "Artist 1".to_string(),
                    ..Default::default()
                },
                StoredTrack {
                    name: "Song B".to_string(),
                    artist: "Artist 2".to_string(),
                    ..Default::default()
                },
            ])
            .unwrap();
            conn.execute(
                "INSERT INTO saved_playlists(id, title, mode, tracks_json, created_at_millis) VALUES(1, 'Liked Music', 'liked', ?, 100);",
                [t1],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO saved_playlists(id, title, mode, tracks_json, created_at_millis) VALUES(2, 'Liked Songs', 'liked', ?, 200);",
                [t2],
            )
            .unwrap();
        });

        let repo = PlaylistRepository::new(Arc::clone(&db));
        let all = repo.all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, 2);
        assert_eq!(all[0].tracks.len(), 2);

        let extra = StoredTrack {
            name: "Song C".to_string(),
            artist: "Artist 3".to_string(),
            ..Default::default()
        };
        assert!(repo.toggle_liked(extra.clone()));
        assert!(repo.liked_keys().contains("song c|artist 3"));
        assert!(!repo.toggle_liked(extra));
        assert!(!repo.liked_keys().contains("song c|artist 3"));
    }

    #[test]
    fn stored_track_parses_youtube_video_id_alias_and_string_ints() {
        let raw = r#"{"name":"T","artist":"A","youtubeVideoId":"vid9","durationSeconds":"180","addedAtMillis":"42"}"#;
        let parsed: StoredTrack = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.video_id, "vid9");
        assert_eq!(parsed.duration_seconds, 180);
        assert_eq!(parsed.added_at_millis, 42);
    }

    #[test]
    fn track_edits_preserve_concurrent_database_updates() {
        let db = Arc::new(AppDatabase::in_memory());
        let repo = PlaylistRepository::new(Arc::clone(&db));
        let playlist = repo.create_custom("Mix");
        let existing = StoredTrack {
            name: "Local".to_string(),
            artist: "Artist A".to_string(),
            video_id: "aaaaaaaaaaa".to_string(),
            ..Default::default()
        };
        assert!(repo.add_track(playlist.id, existing.clone()));

        // Simulate companion_library writing a synced track directly to SQLite
        // while PlaylistRepository's in-memory cache still holds only `existing`.
        let synced = StoredTrack {
            name: "Synced".to_string(),
            artist: "Artist B".to_string(),
            video_id: "bbbbbbbbbbb".to_string(),
            ..Default::default()
        };
        db.with_conn(|conn| {
            let json = serde_json::to_string(&vec![existing.clone(), synced.clone()]).unwrap();
            conn.execute(
                "UPDATE saved_playlists SET tracks_json = ? WHERE id = ?;",
                params![json, playlist.id],
            )
            .unwrap();
        });

        let added = StoredTrack {
            name: "Edited".to_string(),
            artist: "Artist C".to_string(),
            video_id: "ccccccccccc".to_string(),
            ..Default::default()
        };
        assert!(repo.add_track(playlist.id, added.clone()));
        let tracks = repo
            .all()
            .into_iter()
            .find(|p| p.id == playlist.id)
            .unwrap()
            .tracks;
        assert_eq!(tracks.len(), 3);
        assert!(tracks.iter().any(|t| t.video_id == "bbbbbbbbbbb"));

        repo.remove_track(playlist.id, &existing.key());
        let batch_track = StoredTrack {
            name: "Batched".to_string(),
            artist: "Artist D".to_string(),
            video_id: "ddddddddddd".to_string(),
            ..Default::default()
        };
        repo.apply_batch(
            playlist.id,
            &[batch_track],
            &HashSet::from([added.key()]),
        );
        let tracks = repo
            .all()
            .into_iter()
            .find(|p| p.id == playlist.id)
            .unwrap()
            .tracks;
        assert_eq!(tracks.len(), 2);
        assert!(tracks.iter().any(|t| t.video_id == "bbbbbbbbbbb"));
        assert!(tracks.iter().any(|t| t.video_id == "ddddddddddd"));
    }

    #[test]
    fn remove_tracks_by_paths_prunes_across_all_playlists() {
        let db = Arc::new(AppDatabase::in_memory());
        let repo = PlaylistRepository::new(Arc::clone(&db));
        let local = repo.ensure_local_songs();
        let liked = repo.ensure_liked_songs();
        let custom = repo.create_custom("Road Trip");

        let target = StoredTrack {
            name: "Delete Me".to_string(),
            artist: "Local Artist".to_string(),
            playback_url: "/music/delete_me.flac".to_string(),
            ..Default::default()
        };
        let keep = StoredTrack {
            name: "Keep Me".to_string(),
            artist: "Local Artist".to_string(),
            playback_url: "/music/keep_me.flac".to_string(),
            ..Default::default()
        };

        repo.replace_tracks(local.id, &[target.clone(), keep.clone()]);
        repo.add_track(liked.id, target.clone());
        repo.add_track(custom.id, target);
        repo.add_track(custom.id, keep);

        let remove_set = HashSet::from([PlaylistRepository::normalize_track_path(
            "/music/delete_me.flac",
        )]);
        let removed = repo.remove_tracks_by_paths(&remove_set);
        assert_eq!(removed, 3);

        for p in repo.all() {
            assert!(p.tracks.iter().all(|t| t.name != "Delete Me"));
        }
        let custom_after = repo.all().into_iter().find(|p| p.id == custom.id).unwrap();
        assert_eq!(custom_after.tracks.len(), 1);
        assert_eq!(custom_after.tracks[0].name, "Keep Me");
    }
}

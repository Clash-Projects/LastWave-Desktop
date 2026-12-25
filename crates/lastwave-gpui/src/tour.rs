//! CI-only screenshot tour (`--features ui-tour`): seeds demo data, then walks
//! every page. After each step it writes `<dir>/<name>.ready` and waits for the
//! capture script to delete it, so shots never race the UI.

use std::{path::PathBuf, time::Duration};

use gpui::{App, Entity};
use lastwave_core::{
    models::stream_models::PlayableTrack,
    state::AppState,
    storage::{app_database::BackupPlayEntry, playlists::StoredTrack},
};

use crate::{
    state::{ContextMenuOrigin, ModalKind, PlaylistSource, RightPanelKind, RouteTarget, TrackSummary},
    theme::AppTheme,
    views::navigation::Route,
    LastWaveApp,
};

/// Real videos, so covers, lyrics and album pages load like a user's would.
const SONGS: [(&str, &str, &str, &str, i64); 12] = [
    ("4NRXx6U8ABQ", "Blinding Lights", "The Weeknd", "After Hours", 200),
    ("fJ9rUzIMcZQ", "Bohemian Rhapsody", "Queen", "A Night at the Opera", 354),
    ("hTWKbfoikeg", "Smells Like Teen Spirit", "Nirvana", "Nevermind", 301),
    ("JGwWNGJdvx8", "Shape of You", "Ed Sheeran", "Divide", 233),
    ("YQHsXMglC9A", "Hello", "Adele", "25", 295),
    ("OPf0YbXqDm0", "Uptown Funk", "Mark Ronson", "Uptown Special", 269),
    ("RgKAFK5djSk", "See You Again", "Wiz Khalifa", "Furious 7", 237),
    ("kJQP7kiw5Fk", "Despacito", "Luis Fonsi", "Vida", 281),
    ("60ItHLz5WEA", "Faded", "Alan Walker", "Different World", 212),
    ("CevxZvSJLk8", "Roar", "Katy Perry", "Prism", 223),
    ("hLQl3WQQoQ0", "Someone Like You", "Adele", "21", 285),
    ("dQw4w9WgXcQ", "Never Gonna Give You Up", "Rick Astley", "Whenever You Need Somebody", 213),
];

fn art(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

fn dir() -> Option<PathBuf> {
    std::env::var_os("LW_TOUR_DIR").map(PathBuf::from)
}

/// Fills an empty profile before the UI reads it.
pub fn seed(state: &AppState) {
    if dir().is_none() {
        return;
    }
    let prefs = &state.prefs;
    prefs.set_string("lw_window_state", "windowed");
    let dim = |key: &str, fallback: f64| {
        std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(fallback)
    };
    for (key, value) in [
        ("lw_window_x", 0.0),
        ("lw_window_y", 0.0),
        ("lw_window_w", dim("LW_TOUR_W", 1360.0)),
        ("lw_window_h", dim("LW_TOUR_H", 800.0)),
    ] {
        prefs.set_double(key, value);
    }

    let stored: Vec<StoredTrack> = SONGS
        .iter()
        .map(|&(id, name, artist, album, secs)| StoredTrack {
            name: name.into(),
            artist: artist.into(),
            artwork_url: art(id),
            video_id: id.into(),
            album: album.into(),
            duration_seconds: secs,
            playback_url: String::new(),
            added_at_millis: 0,
        })
        .collect();
    let queue: Vec<PlayableTrack> = stored.iter().map(StoredTrack::to_playable).collect();
    if let serde_json::Value::Object(session) = serde_json::json!({
        "queue": queue, "currentIndex": 0, "positionMs": 61_000, "sourceLabel": "Night drive",
    }) {
        state.db.save_playback_session(&session);
    }
    for (title, range) in [("Night drive", 0..8), ("Focus", 3..12), ("Throwbacks", 1..6)] {
        state.playlists.save_generated(title, &stored[range]);
    }
    for track in stored.iter().take(7) {
        state.playlists.toggle_liked(track.clone());
    }
    let now = chrono::Utc::now().timestamp_millis();
    let plays: Vec<BackupPlayEntry> = (0..420i64)
        .map(|i| {
            // Skewed towards the first songs, spread over about ten weeks.
            let t = &stored[((i * i) % 37 % 12) as usize];
            BackupPlayEntry {
                title: t.name.clone(),
                artist: t.artist.clone(),
                album: t.album.clone(),
                duration_ms: t.duration_seconds * 1000,
                artwork_url: t.artwork_url.clone(),
                played_at_millis: now - i * 4 * 3_600_000 - (i % 7) * 1_900_000,
            }
        })
        .collect();
    state.db.restore_local_plays(&plays);
}

type Step = (&'static str, u64, fn(&mut LastWaveApp, &mut gpui::Context<LastWaveApp>));

fn track(i: usize) -> TrackSummary {
    let (id, title, artist, album, secs) = SONGS[i];
    TrackSummary {
        id: id.into(),
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        duration_ms: secs as u64 * 1000,
        artwork_url: Some(art(id)),
        video_id: id.into(),
        ..Default::default()
    }
}

const STEPS: &[Step] = &[
    ("01-home", 14_000, |_, _| {}),
    ("02-search", 5_000, |a, cx| a.navigate_to(Route::Search, cx)),
    ("03-search-results", 7_000, |a, cx| a.open_search("daft punk".into(), cx)),
    ("04-collections", 4_000, |a, cx| a.navigate_to(Route::Collections, cx)),
    ("05-playlist", 4_000, |a, cx| {
        let id = a
            .app_state
            .playlists
            .all()
            .iter()
            .find(|p| p.title == "Night drive")
            .map_or(0, |p| p.id);
        a.open_route_target(
            Route::Collections,
            RouteTarget::PlaylistDetail {
                id: id.to_string(),
                title: "Night drive".into(),
                source: PlaylistSource::Local,
            },
            cx,
        )
    }),
    ("06-artist", 8_000, |a, cx| {
        a.open_route_target(
            Route::Collections,
            RouteTarget::ArtistDetail { id: "name:The Weeknd".into(), name: "The Weeknd".into(), artwork_url: None },
            cx,
        )
    }),
    ("07-stats", 6_000, |a, cx| a.navigate_to(Route::Stats, cx)),
    ("08-library", 3_000, |a, cx| a.navigate_to(Route::Library, cx)),
    ("09-podcasts", 6_000, |a, cx| a.navigate_to(Route::Podcasts, cx)),
    ("10-moods", 5_000, |a, cx| a.navigate_to(Route::Moods, cx)),
    ("11-genres", 5_000, |a, cx| a.navigate_to(Route::Genres, cx)),
    ("12-store", 6_000, |a, cx| a.navigate_to(Route::Store, cx)),
    ("13-jam", 3_000, |a, cx| a.navigate_to(Route::Jam, cx)),
    ("14-settings", 3_000, |a, cx| a.navigate_to(Route::Settings, cx)),
    ("15-account", 3_000, |a, cx| a.navigate_to(Route::Auth, cx)),
    ("16-now-playing", 5_000, |a, cx| a.navigate_to(Route::NowPlaying, cx)),
    ("17-lyrics", 5_000, |a, cx| a.navigate_to(Route::Karaoke, cx)),
    ("18-queue", 2_500, |a, cx| {
        a.navigate_to(Route::Home, cx);
        a.toggle_right_panel(RightPanelKind::Queue, cx)
    }),
    ("19-equalizer", 2_500, |a, cx| a.toggle_right_panel(RightPanelKind::Equalizer, cx)),
    ("20-output", 2_500, |a, cx| a.toggle_right_panel(RightPanelKind::OutputPath, cx)),
    ("21-context-menu", 2_000, |a, cx| {
        a.toggle_right_panel(RightPanelKind::OutputPath, cx);
        a.open_context_menu(
            track(1),
            gpui::point(gpui::px(420.0), gpui::px(160.0)),
            ContextMenuOrigin::General,
            cx,
        )
    }),
    ("22-palette", 2_000, |a, cx| {
        a.close_context_menu(cx);
        a.open_command_palette(cx)
    }),
    ("23-modal", 2_000, |a, cx| {
        let _ = a.command_palette.update(cx, |p, cx| p.close(cx));
        a.open_modal(ModalKind::CreatePlaylist { initial_track: None }, cx)
    }),
    ("24-light-home", 3_000, |a, cx| {
        a.close_modal(cx);
        let schema = AppTheme::pearl().into_schema();
        let theme = AppTheme::from_schema_with_prefs(schema, &a.app_state.prefs);
        a.propagate_theme(theme, cx)
    }),
    ("25-light-playlist", 3_000, |a, cx| a.navigate_to(Route::Collections, cx)),
    ("26-light-settings", 3_000, |a, cx| a.navigate_to(Route::Settings, cx)),
];

/// Runs the tour, then quits.
pub fn start(app: Entity<LastWaveApp>, cx: &mut App) {
    let Some(dir) = dir() else { return };
    let only = std::env::var("LW_TOUR_ONLY").unwrap_or_default();
    let app = app.downgrade();
    cx.spawn(async move |cx| {
        let timers = cx.background_executor().clone();
        let pause = |ms| timers.timer(Duration::from_millis(ms));
        for &(name, settle, step) in STEPS {
            if app.update(cx, step).is_err() {
                return;
            }
            let wanted = only.is_empty() || only.split(',').any(|o| name.contains(o));
            pause(if wanted { settle } else { 300 }).await;
            if !wanted {
                continue;
            }
            let flag = dir.join(format!("{name}.ready"));
            let _ = std::fs::write(&flag, b"");
            while flag.exists() {
                pause(100).await;
            }
        }
        let _ = std::fs::write(dir.join("done"), b"");
        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}

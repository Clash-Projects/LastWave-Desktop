# MIGRATION_PLAN.md — LastWave Desktop 1:1 Parity Checklist

## Stage 1: Workspace & Core Bridge
- [x] `Cargo.toml` workspace configured with `lastwave-core`, `firebird-models`, `lastwave-gpui`
- [x] `bridge::spawn_event_bridge` connected to `EventBus`
- [x] All `CoreEvent` variants (`PlayerStateChanged`, `QueueUpdated`, `LyricsResolved`, `AuthStateChanged`, `DownloadProgress`, `Toast`, `PluginEvent`) update relevant UI entities cleanly

## Stage 2: JSON Customization Engine
- [x] `UiThemeLayout` schema & `spawn_preset_watcher` in `lastwave-core`
- [x] `AppTheme::from_schema`, `AppTheme::dark()`, `AppTheme::oled()`
- [x] Propagate `AppTheme` updates to ALL views (not just `nav_rail`, `player_dock`, `karaoke_view`, `settings_view`)
- [x] Toast notification on invalid JSON theme reload

## Stage 3: App Shell & Navigation
- [x] `TitleBar` (`crates/lastwave-gpui/src/app_shell/mod.rs`): Window controls (minimize, maximize, close), back/forward navigation, global search bar with live suggestions, profile/account menu
- [x] `NavRail` (`crates/lastwave-gpui/src/views/navigation.rs`): Listen (`Home`, `Stats`, `Search`), Collection (`Podcasts`, `Playlists`), Offline (`Library`), System (`Store`, `Jam`, `Settings`), collapsible/expandable rail
- [x] Toast / Infobar notification host & Modal manager

## Stage 4: Player Bar, Audio Controls & Queue
- [x] `PlayerDock` (`crates/lastwave-gpui/src/dock/player_dock.rs`): Artwork, track title/artist, like toggle, play/pause, previous/next, shuffle, repeat, interactive seekbar with hover time, volume slider & mute toggle, quality badge, speed control, lyrics/queue/EQ buttons
- [x] `QueueView` (`crates/lastwave-gpui/src/views/queue.rs`): Current track, up-next list, reorder/remove/clear/save queue
- [x] `MiniPlayerView` (`crates/lastwave-gpui/src/views/mini_player.rs`): Compact floating player mode

## Stage 5: All Main Views (1:1 Parity)
- [x] `HomeView` (`home.rs`): Home shelves, spotlight, discovery sections, quick picks
- [x] `SearchView` (`search.rs`): Live search input, filter tabs (Songs, Albums, Artists, Playlists), results list, mood/genre chips
- [x] `LibraryView` (`library.rs`): Local library scan, folders, tracks, albums, artists
- [x] `CollectionsView` (`collections.rs`): Playlists, Liked songs, Downloads, History, Album/Artist/Playlist detail views
- [x] `GenresView` (`genres.rs`) & `MoodsView` (`moods.rs`): Genre/mood browsing
- [x] `PodcastsView` (`podcasts.rs`): Podcast home, shows, episodes
- [x] `NowPlayingView` (`now_playing.rs`): Full-bleed / minimal now playing stage, artwork, controls
- [x] `EqualizerPanel` (`features/mod.rs`): 15-band EQ sliders, presets, AutoEQ, preamp, enable toggle
- [x] `SettingsView` (`settings.rs`): General, Audio Output, Library, Scrobbler (Last.fm), Spotify Connect, YouTube Profile, Cache, Backup, Plugins, Theme/JSON Customization
- [x] `StatsView` (`stats.rs`), `StoreView` (`store.rs`), `JamView` (`jam.rs`), `AuthView` (`auth.rs`), `UpdatesView` (`updates.rs`), `CanvasView` (`canvas.rs`), `MiscView` (`misc.rs`)

## Stage 6: ~0% CPU Karaoke & Synced Lyrics Engine
- [x] `KaraokeView` (`karaoke.rs`): Line-synced and word/syllable-synced lyrics rendering
- [x] Active-only frame pacing (0% CPU when paused or hidden)
- [x] Smooth auto-scroll to active line, click-to-seek on any lyric line
- [x] Styled via `AppTheme.schema.karaoke` tokens

## Stage 7: Final Parity Audit & Polish
- [x] Zero `todo!()` / `unimplemented!()` macros in `crates/lastwave-gpui`
- [x] Zero `unwrap()` / `expect()` / `panic!()` in UI paths (`crates/lastwave-gpui`)
- [x] `cargo check -p lastwave-gpui` passes with 0 errors and 0 warnings attributable to `lastwave-gpui`
- [x] `cargo test -p lastwave-gpui` passes (6/6 karaoke timeline tests)
- [x] Parity audit against the `LastWave Tauri` reference: every Stage 1–6 view/feature maps to a `crates/lastwave-gpui/src` module

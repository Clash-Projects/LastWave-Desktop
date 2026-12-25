use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
#[cfg(not(windows))]
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    div, img, list, prelude::*, px, AnyElement, Context, Entity, FontWeight, ListAlignment,
    ListState, MouseButton, MouseDownEvent, SharedString, Window,
};
use lastwave_core::{
    extractor::{
        innertube_api::{YouTubeEntityKind, YouTubeMusicEntity, YtHomeShelf},
        yt_library_providers::YtLibraryProviders,
    },
    integrations::{
        feed::feed_repository::FeedData,
        home::home_providers::{load_home_feed, load_new_albums, load_personal_mix},
        spotify::spotify_api::{SpotifyHomeItem, SpotifyHomeSection},
    },
    models::stream_models::PlayableTrack,
    state::AppState,
    storage::home_snapshot::{PersonalMixData, SwrState},
};

use crate::{
    components::{
        artwork::{artwork_image_scaled, artwork_tile_scaled, ArtworkCache},
        motion::{hover_fade, lerp_rgba, pulse},
        painter::{font_with, rail_artwork_caption, rail_caption, tracked_text},
    },
    state::{non_empty_opt, AppHandle, PlaylistSource, ToastSeverity, TrackSummary},
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

#[derive(Clone, Debug)]
struct HomeLayoutConfigItem {
    id: String,
    visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FallbackShelfId {
    QuickPicks,
    Albums,
    PersonalMix,
    RecentPlays,
}

#[derive(Clone, Copy, Debug)]
enum HomeRenderEntry {
    Yt(usize),
    Fallback(FallbackShelfId),
    Spotify,
}

#[derive(Clone, Debug)]
struct HomeAlbumCard {
    id: String,
    title: String,
    artist: String,
    artwork_url: Option<String>,
}

#[derive(Clone, Debug)]
struct HomeArtistCard {
    id: String,
    name: String,
    subtitle: String,
    artwork_url: Option<String>,
}

/// The exact widths of omitted cards, including inter-card gaps, preserve the
/// scroll extent. Render one additional card width on either side of the view.
struct RailWindow {
    visible: std::ops::Range<usize>,
    before: f32,
    after: f32,
}

impl RailWindow {
    fn new(widths: &[f32], offset: f32, viewport: f32) -> Self {
        let start = (offset - 172.0).max(0.0);
        let end = offset + viewport + 172.0;
        let mut x = 0.0;
        let mut first = widths.len();
        let mut last = 0;
        for (idx, width) in widths.iter().enumerate() {
            if x + width >= start && x <= end {
                first = first.min(idx);
                last = idx + 1;
            }
            x += width + 12.0;
        }
        // An old offset can temporarily exceed a newly refreshed rail's size.
        if first == widths.len() && !widths.is_empty() {
            first = widths.len() - 1;
            last = widths.len();
        }
        let extent = |slice: &[f32]| {
            if slice.is_empty() {
                0.0
            } else {
                slice.iter().sum::<f32>() + (slice.len() - 1) as f32 * 12.0
            }
        };
        Self {
            visible: first..last,
            before: extent(&widths[..first]),
            after: extent(&widths[last..]),
        }
    }

    fn spacer(width: f32) -> gpui::Div {
        div().w(px(width)).h(px(1.0)).flex_shrink_0()
    }
}

/// Home feed view (1:1 port of `src/ui/home/{HomePage,HomeSpotlight,SpotifyHome}.svelte`
/// and `src/app/AuthGate.svelte`), wired to `YtLibraryProviders`, `FeedRepository`,
/// `home_providers`, and `SpotifyApi`.
pub struct HomeView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    quick_picks: Arc<Vec<TrackSummary>>,
    pub loading: bool,
    yt_shelves: Vec<YtHomeShelf>,
    yt_tracks: Vec<(Arc<Vec<TrackSummary>>, Arc<Vec<TrackSummary>>)>,
    feed_data: FeedData,
    new_albums: Vec<HomeAlbumCard>,
    personal_mix: Option<PersonalMixData>,
    fallback_artists: Vec<HomeArtistCard>,
    local_fallback_tracks: Arc<Vec<TrackSummary>>,
    spotify_sections: Option<Vec<SpotifyHomeSection>>,
    spotify_connected: bool,
    spotify_failed: bool,
    home_error: Option<String>,
    home_swr: Arc<SwrState>,
    load_seq: u64,
    feed_list: ListState,
    feed_revision: u64,
    list_key: Option<(u64, String, bool)>,
    display_scale: f32,
    viewport_width: f32,
}

impl HomeView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            quick_picks: Arc::default(),
            loading: false,
            yt_shelves: Vec::new(),
            yt_tracks: Vec::new(),
            feed_data: FeedData::default(),
            new_albums: Vec::new(),
            personal_mix: None,
            fallback_artists: Vec::new(),
            local_fallback_tracks: Arc::default(),
            spotify_sections: None,
            spotify_connected: false,
            spotify_failed: false,
            home_error: None,
            home_swr: Arc::new(SwrState::default()),
            load_seq: 0,
            feed_list: ListState::new(0, ListAlignment::Top, px(64.0)),
            feed_revision: 0,
            list_key: None,
            display_scale: 1.0,
            viewport_width: 1280.0,
        };
        view.refresh(cx);
        view
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_seq = self.load_seq.wrapping_add(1);
        let seq = self.load_seq;
        self.loading = true;
        self.home_error = None;
        self.spotify_failed = false;

        let app_state = Arc::clone(&self.app_state);
        let home_swr = Arc::clone(&self.home_swr);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let spotify_connected = app_state.spotify_auth.connected().await;
            let reco_source = app_state.prefs.recommendation_source();
            let use_spotify_home = reco_source == "spotify" && spotify_connected;

            if use_spotify_home {
                let raw_sections = app_state.spotify_api.home().await;
                let filtered: Vec<SpotifyHomeSection> = raw_sections
                    .into_iter()
                    .filter(|s| !s.items.is_empty())
                    .collect();

                // Also grab cached/fast feed so the optional hero spotlight has a seed track if needed.
                let feed = load_home_feed(
                    Arc::clone(&app_state.feed_repo),
                    Arc::clone(&app_state.db),
                    &app_state.prefs,
                    Arc::clone(&home_swr),
                    false,
                )
                .await;
                let quick_picks: Vec<TrackSummary> = feed
                    .quick_picks
                    .iter()
                    .take(24)
                    .map(TrackSummary::from)
                    .collect();

                let _ = this.update(cx, |view, cx| {
                    if view.load_seq != seq {
                        return;
                    }
                    view.feed_revision = view.feed_revision.wrapping_add(1);
                    view.spotify_connected = spotify_connected;
                    view.spotify_failed = filtered.is_empty();
                    view.spotify_sections = Some(filtered);
                    view.feed_data = feed;
                    view.quick_picks = Arc::new(quick_picks);
                    view.loading = false;
                    cx.notify();
                });
                return;
            }

            let conn = app_state.tube.connection();
            let yt_connected = conn.connected;

            // Collect local library fallback tracks synchronously in a blocking task.
            let playlists_repo = Arc::clone(&app_state.playlists);
            let local_tracks = tokio::task::spawn_blocking(move || {
                let mut seen = HashSet::new();
                let mut tracks = Vec::new();
                for pl in playlists_repo.all() {
                    for t in &pl.tracks {
                        let key = t.key();
                        if !t.name.trim().is_empty() && seen.insert(key) {
                            tracks.push(TrackSummary::from(t));
                        }
                        if tracks.len() >= 24 {
                            return tracks;
                        }
                    }
                }
                tracks
            })
            .await
            .unwrap_or_default();

            // 1. Fast SWR path when YouTube Music is connected.
            let providers =
                YtLibraryProviders::new(Arc::clone(&app_state.tube), Arc::clone(&app_state.db));
            if yt_connected {
                let cached_shelves = providers.yt_home_shelves(false).await;
                if !cached_shelves.is_empty() {
                    let cached_picks = first_picks_from_shelves(&cached_shelves);
                    let cached_albums = extract_albums_from_shelves(&cached_shelves);
                    let cached_artists = extract_artists_from_shelves(&cached_shelves);
                    let _ = this.update(cx, |view, cx| {
                        if view.load_seq != seq {
                            return;
                        }
                        view.feed_revision = view.feed_revision.wrapping_add(1);
                        view.spotify_connected = spotify_connected;
                        view.yt_shelves = cached_shelves;
                        view.prepare_yt_tracks();
                        if !cached_picks.is_empty() {
                            view.quick_picks = Arc::new(cached_picks);
                        }
                        if !cached_albums.is_empty() {
                            view.new_albums = cached_albums;
                        }
                        if !cached_artists.is_empty() {
                            view.fallback_artists = cached_artists;
                        }
                        view.local_fallback_tracks = Arc::new(local_tracks.clone());
                        cx.notify();
                    });
                }
            }

            // 2. Fetch live YT home shelves (authenticated if connected, else guest browse)
            //    plus FeedRepository SWR + New Releases + Personal Mix in parallel.
            let tube_for_shelves = Arc::clone(&app_state.tube);
            let yt_fut = async move {
                let mut shelves = tube_for_shelves
                    .fetch_home_shelves(16, 20, if yt_connected { 3 } else { 2 }, yt_connected)
                    .await;
                if shelves.is_empty() && yt_connected {
                    shelves = tube_for_shelves.fetch_home_shelves(16, 20, 2, false).await;
                }
                shelves
            };

            let feed_fut = load_home_feed(
                Arc::clone(&app_state.feed_repo),
                Arc::clone(&app_state.db),
                &app_state.prefs,
                Arc::clone(&home_swr),
                false,
            );

            let albums_fut = load_new_albums(
                Arc::clone(&app_state.feed_repo),
                Arc::clone(&app_state.db),
                Arc::clone(&home_swr),
                yt_connected,
                &conn.profile_email,
                &conn.active_page_id,
            );

            let mix_fut = load_personal_mix(
                Arc::clone(&app_state.feed_repo),
                Arc::clone(&app_state.db),
                Arc::clone(&home_swr),
                yt_connected,
                &conn.profile_email,
                &conn.active_page_id,
            );

            let (shelves, feed, albums_ent, personal_mix) =
                tokio::join!(yt_fut, feed_fut, albums_fut, mix_fut);

            let mut picks = first_picks_from_shelves(&shelves);
            if picks.is_empty() {
                picks = feed
                    .quick_picks
                    .iter()
                    .take(24)
                    .map(TrackSummary::from)
                    .collect();
            }
            if picks.is_empty() {
                picks = local_tracks.clone();
            }

            let mut new_albums = extract_albums_from_shelves(&shelves);
            if new_albums.is_empty() {
                new_albums = albums_ent
                    .into_iter()
                    .take(18)
                    .map(|e| HomeAlbumCard {
                        id: if e.browse_id.is_empty() {
                            e.playlist_id
                        } else {
                            e.browse_id
                        },
                        title: e.name,
                        artist: if e.artist.is_empty() {
                            e.subtitle
                        } else {
                            e.artist
                        },
                        artwork_url: non_empty_opt(&e.artwork_url),
                    })
                    .filter(|a| !a.id.is_empty())
                    .collect();
            }

            let mut fallback_artists = extract_artists_from_shelves(&shelves);
            if fallback_artists.is_empty() {
                let mut seen_artists = HashSet::new();
                for t in feed
                    .quick_picks
                    .iter()
                    .chain(feed.heavy_rotation.iter())
                    .chain(feed.charts.iter())
                {
                    let clean = t.artist.trim();
                    if clean.is_empty() || !seen_artists.insert(clean.to_lowercase()) {
                        continue;
                    }
                    fallback_artists.push(HomeArtistCard {
                        id: format!("name:{clean}"),
                        name: clean.to_string(),
                        subtitle: "Artist".to_string(),
                        artwork_url: non_empty_opt(&t.artwork_url),
                    });
                    if fallback_artists.len() >= 12 {
                        break;
                    }
                }
            }

            let home_error = if shelves.is_empty()
                && feed.is_empty()
                && new_albums.is_empty()
                && local_tracks.is_empty()
            {
                Some(if yt_connected {
                    "Could not load recommendations right now. Try refreshing.".to_string()
                } else {
                    "Connect YouTube Music to see personalized recommendations from your account."
                        .to_string()
                })
            } else {
                None
            };

            let _ = this.update(cx, |view, cx| {
                if view.load_seq != seq {
                    return;
                }
                view.feed_revision = view.feed_revision.wrapping_add(1);
                view.spotify_connected = spotify_connected;
                // Stale-while-revalidate: never wipe shelves that are already
                // on screen because a live fetch came back empty (offline,
                // signed out, quota, or a transient YouTube failure).
                if !shelves.is_empty() {
                    view.yt_shelves = shelves;
                    view.prepare_yt_tracks();
                }
                if !feed.is_empty() {
                    view.feed_data = feed;
                }
                if !picks.is_empty() {
                    view.quick_picks = Arc::new(picks);
                }
                if !new_albums.is_empty() {
                    view.new_albums = new_albums;
                }
                if personal_mix.is_some() {
                    view.personal_mix = personal_mix;
                }
                if !fallback_artists.is_empty() {
                    view.fallback_artists = fallback_artists;
                }
                if !local_tracks.is_empty() {
                    view.local_fallback_tracks = Arc::new(local_tracks);
                }
                // Only surface an error when the screen is genuinely empty
                // after merging the live result with the cached one.
                view.home_error = if view.yt_shelves.is_empty()
                    && view.feed_data.is_empty()
                    && view.quick_picks.is_empty()
                    && view.new_albums.is_empty()
                {
                    home_error
                } else {
                    None
                };
                view.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn prepare_yt_tracks(&mut self) {
        self.yt_tracks = self
            .yt_shelves
            .iter()
            .map(|shelf| {
                (
                    Arc::new(shelf.tracks.iter().map(TrackSummary::from).collect()),
                    Arc::new(shelf.track_cards.iter().map(TrackSummary::from).collect()),
                )
            })
            .collect();
    }

    fn rail_window(&self, id: &str, widths: &[f32]) -> RailWindow {
        let handle = crate::components::persistent_scroll(id);
        // The navigation and drawers reduce the actual viewport. Using the
        // entire window builds/layouts cards hidden behind that chrome on
        // every vertical scroll frame. The first layout uses an upper bound.
        let measured_width = f32::from(handle.bounds().size.width);
        let viewport = if measured_width > 0.0 {
            measured_width
        } else {
            self.viewport_width
        };
        RailWindow::new(widths, -f32::from(handle.offset().x), viewport)
    }

    fn current_playing_id(&self) -> Option<String> {
        self.app_state
            .playback
            .snapshot()
            .current
            .as_ref()
            .map(PlayableTrack::media_id)
    }

    fn is_track_playing(&self) -> bool {
        self.app_state.playback.snapshot().is_playing
    }

    fn home_layout_config(&self) -> Vec<HomeLayoutConfigItem> {
        let defaults = [
            ("quick_picks", true),
            ("recent_plays", true),
            ("albums", true),
            ("personal_mix", true),
            ("spotify_home", true),
            ("genres", true),
        ];

        let Some(raw) = self.app_state.prefs.get_string("lw_home_shelves") else {
            return defaults
                .into_iter()
                .map(|(id, visible)| HomeLayoutConfigItem {
                    id: id.to_string(),
                    visible,
                })
                .collect();
        };

        let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw)
        else {
            return defaults
                .into_iter()
                .map(|(id, visible)| HomeLayoutConfigItem {
                    id: id.to_string(),
                    visible,
                })
                .collect();
        };

        let def_map: HashMap<&str, bool> = defaults.iter().copied().collect();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for entry in arr {
            let Some(id) = entry.get("id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if !def_map.contains_key(id) || !seen.insert(id.to_string()) {
                continue;
            }
            let visible = entry
                .get("visible")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or_else(|| def_map.get(id).copied().unwrap_or(true));
            out.push(HomeLayoutConfigItem {
                id: id.to_string(),
                visible,
            });
        }
        for (id, visible) in defaults {
            if seen.insert(id.to_string()) {
                out.push(HomeLayoutConfigItem {
                    id: id.to_string(),
                    visible,
                });
            }
        }
        out
    }

    fn ordered_home_entries(&self) -> Vec<HomeRenderEntry> {
        let layout = self.home_layout_config();
        let mut entries = Vec::new();

        if !self.yt_shelves.is_empty() {
            let mut grouped: BTreeMap<&'static str, Vec<usize>> = BTreeMap::new();
            let mut unmatched: Vec<usize> = Vec::new();

            for (idx, shelf) in self.yt_shelves.iter().enumerate() {
                if let Some(id) = classify_yt_shelf(&shelf.title) {
                    grouped.entry(id).or_default().push(idx);
                } else {
                    unmatched.push(idx);
                }
            }

            let mut placed_ids: HashSet<String> = HashSet::new();
            for item in &layout {
                placed_ids.insert(item.id.clone());
                if !item.visible {
                    continue;
                }
                if item.id == "spotify_home" {
                    if self.spotify_connected {
                        entries.push(HomeRenderEntry::Spotify);
                    }
                    continue;
                }
                if let Some(matched) = grouped.get(item.id.as_str()) {
                    for &shelf in matched {
                        entries.push(HomeRenderEntry::Yt(shelf));
                    }
                }
            }

            for (id, matched) in grouped {
                if placed_ids.contains(id) {
                    continue;
                }
                for shelf in matched {
                    entries.push(HomeRenderEntry::Yt(shelf));
                }
            }

            for shelf in unmatched {
                entries.push(HomeRenderEntry::Yt(shelf));
            }
            return entries;
        }

        for item in &layout {
            if !item.visible {
                continue;
            }
            match item.id.as_str() {
                "spotify_home" => {
                    if self.spotify_connected {
                        entries.push(HomeRenderEntry::Spotify);
                    }
                }
                "quick_picks" => {
                    entries.push(HomeRenderEntry::Fallback(FallbackShelfId::QuickPicks))
                }
                "albums" => entries.push(HomeRenderEntry::Fallback(FallbackShelfId::Albums)),
                "personal_mix" => {
                    entries.push(HomeRenderEntry::Fallback(FallbackShelfId::PersonalMix))
                }
                "recent_plays" => {
                    entries.push(HomeRenderEntry::Fallback(FallbackShelfId::RecentPlays))
                }
                _ => {}
            }
        }
        entries
    }

    fn play_track_now(&self, track: TrackSummary, list: Vec<TrackSummary>) {
        let pb = Arc::clone(&self.app_state.playback);
        if list.is_empty() {
            let playable = track.to_playable();
            tokio::spawn(async move {
                pb.play(playable, "Home", false).await;
            });
            return;
        }
        let idx = list.iter().position(|t| t.id == track.id).unwrap_or(0);
        let playables: Vec<PlayableTrack> = list.iter().map(TrackSummary::to_playable).collect();
        tokio::spawn(async move {
            pb.play_queue(playables, idx, "Home", false, false).await;
        });
    }

    fn play_track_radio(&self, track: TrackSummary, cx: &mut Context<Self>) {
        let pb = Arc::clone(&self.app_state.playback);
        let title = track.title.clone();
        let playable = track.to_playable();
        tokio::spawn(async move {
            pb.play(playable, "Radio", true).await;
        });
        self.app_handle.show_toast(
            ToastSeverity::Info,
            "Started radio".to_string(),
            Some(title),
            cx,
        );
    }

    fn open_yt_entity(&self, entity: &YouTubeMusicEntity, cx: &mut gpui::App) {
        match entity.kind {
            YouTubeEntityKind::Artist => {
                let id = if !entity.browse_id.is_empty() {
                    entity.browse_id.clone()
                } else {
                    format!("name:{}", entity.name)
                };
                self.app_handle.open_artist(
                    id,
                    entity.name.clone(),
                    non_empty_opt(&entity.artwork_url),
                    cx,
                );
            }
            YouTubeEntityKind::Playlist | YouTubeEntityKind::Mix => {
                let pid = if !entity.playlist_id.is_empty() {
                    entity.playlist_id.clone()
                } else {
                    entity.browse_id.clone()
                };
                if !pid.is_empty() {
                    self.app_handle.open_playlist(
                        pid,
                        entity.name.clone(),
                        PlaylistSource::YouTube,
                        cx,
                    );
                }
            }
            YouTubeEntityKind::Album => {
                if !entity.browse_id.is_empty() {
                    let artist = if !entity.artist.is_empty() {
                        entity.artist.clone()
                    } else {
                        entity.subtitle.clone()
                    };
                    self.app_handle.open_album(
                        entity.browse_id.clone(),
                        entity.name.clone(),
                        artist,
                        non_empty_opt(&entity.artwork_url),
                        cx,
                    );
                } else if !entity.playlist_id.is_empty() {
                    self.app_handle.open_playlist(
                        entity.playlist_id.clone(),
                        entity.name.clone(),
                        PlaylistSource::YouTube,
                        cx,
                    );
                }
            }
        }
    }

    fn open_spotify_item(&self, item: &SpotifyHomeItem, cx: &mut gpui::App) {
        if item.kind == "playlist" {
            self.app_handle.open_playlist(
                item.id.clone(),
                item.name.clone(),
                PlaylistSource::Spotify,
                cx,
            );
            return;
        }
        let q = if item.kind == "album" && !item.subtitle.is_empty() {
            format!("{} {}", item.name, item.subtitle)
        } else {
            item.name.clone()
        };
        self.app_handle.open_search(q, cx);
    }

    fn render_skeleton(&self) -> AnyElement {
        let skel_bg = with_alpha(self.theme.border, 0.55);
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(pulse(
                ("home-skel", 0usize),
                div().h(px(220.0)).w_full().rounded(px(14.0)).bg(skel_bg),
            ))
            .child(pulse(
                ("home-skel", 1usize),
                div().h(px(14.0)).w(px(180.0)).rounded(px(4.0)).bg(skel_bg),
            ))
            .child(div().flex().flex_col().gap_2().children((0..6).map(|_| {
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(div().size(px(48.0)).rounded(px(8.0)).bg(skel_bg))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().h(px(11.0)).w_full().rounded(px(4.0)).bg(skel_bg))
                            .child(div().h(px(10.0)).w(px(140.0)).rounded(px(4.0)).bg(skel_bg)),
                    )
            })))
            .child(pulse(
                ("home-skel", 2usize),
                div().h(px(150.0)).w_full().rounded(px(10.0)).bg(skel_bg),
            ))
            .into_any_element()
    }

    fn render_spotlight(
        &self,
        featured: Option<&TrackSummary>,
        hero_pool: &Arc<Vec<TrackSummary>>,
        kicker: &str,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        // HomeSpotlight section: rounded-[12px], surface fill, 20px padding, no border.
        let radius = 12.0;
        let hover_bg = theme.surface_hover;
        // sm: breakpoint (640px) grows the cover 148 -> 168 and the title 22 -> 24;
        // lg: (1024px) shows the companion column.
        let wide_cover = viewport_w >= 640.0;
        let show_companions = viewport_w >= 1024.0;
        let art_size = if wide_cover { 168.0 } else { 148.0 };

        if let Some(track) = featured {
            let companions: Vec<TrackSummary> = hero_pool
                .iter()
                .filter(|t| t.id != track.id)
                .take(3)
                .cloned()
                .collect();

            let art = artwork_tile_scaled(
                &self.artwork,
                track.artwork_url.as_deref(),
                &track.title,
                art_size,
                art_size,
                12.0,
                theme,
                self.display_scale,
                cx,
            );
            // -inset-16 radial accent aura at 30%, baked to a texture
            // (GPUI has no radial gradients).
            let glow = self
                .artwork
                .update(cx, |cache, _| cache.radial_glow(theme.accent, 256));
            let art = div()
                .relative()
                .flex_shrink_0()
                .child(
                    div()
                        .absolute()
                        .top(px(-64.0))
                        .left(px(-64.0))
                        .size(px(art_size + 128.0))
                        .opacity(0.3)
                        .child(img(glow).size_full()),
                )
                .child(art);

            let t_play = track.clone();
            let pool_play = Arc::clone(hero_pool);
            let t_radio = track.clone();
            let t_ctx = track.clone();

            let tint = crate::components::detail_hero::artwork_tint(
                &self.artwork,
                track.artwork_url.as_deref(),
                cx,
            );
            let mut card = div()
                .id("home-spotlight-card")
                .relative()
                .overflow_hidden()
                .w_full()
                .flex_shrink_0()
                .p_5()
                .rounded(px(radius))
                .bg(crate::components::detail_hero::hero_background(theme, tint))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.app_handle
                            .open_context_menu(t_ctx.clone(), ev.position, cx);
                    }),
                );

            // flex-[58] against the companion column's flex-[42].
            let mut left_col = div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_5()
                .child(
                    div()
                        .rounded(px(12.0))
                        .shadow(theme.shadow_artwork())
                        .child(art),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            // tracking-[1px] uppercase kicker.
                            tracked_text(
                                kicker.to_string(),
                                font_with(theme.font_family.clone(), FontWeight::BOLD),
                                10.0,
                                1.0,
                                theme.text_tertiary,
                                14.0,
                            ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(if wide_cover { 24.0 } else { 22.0 }))
                                .line_height(gpui::DefiniteLength::Fraction(1.18))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(short_title(&track.title)),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.5))
                                .text_color(theme.text_secondary)
                                .child(track.artist.clone()),
                        )
                        .child(
                            div()
                                .pt_2p5()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2p5()
                                .child(
                                    div()
                                        .id("spotlight-play")
                                        .h(px(44.0))
                                        .px(px(24.0))
                                        .rounded_full()
                                        .bg(theme.accent)
                                        .text_color(theme.on_accent)
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .map(|el| {
                                            hover_fade(
                                                el,
                                                "hf:home-spotlight-play",
                                                theme.accent,
                                                lerp_rgba(theme.accent, theme.bg_elevated, 0.08),
                                                window,
                                                cx,
                                            )
                                        })
                                        .active(|s| s.opacity(0.82))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.play_track_now(
                                                    t_play.clone(),
                                                    pool_play.as_ref().clone(),
                                                );
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon_box_px(
                                            theme.icon(WaveIcon::Play),
                                            15.0,
                                            theme.on_accent,
                                        ))
                                        .child("Play"),
                                )
                                .child(
                                    div()
                                        .id("spotlight-radio")
                                        .h(px(44.0))
                                        .px(px(24.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_color(theme.text_primary)
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .map(|el| {
                                            hover_fade(
                                                el,
                                                "hf:home-spotlight-radio",
                                                with_alpha(hover_bg, 0.0),
                                                hover_bg,
                                                window,
                                                cx,
                                            )
                                        })
                                        .active(|s| s.opacity(0.82))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.play_track_radio(t_radio.clone(), cx);
                                            }),
                                        )
                                        .child(icon_box_px(
                                            theme.icon(WaveIcon::Radio),
                                            15.0,
                                            theme.text_primary,
                                        ))
                                        .child("Radio"),
                                ),
                        ),
                );
            left_col.style().flex_grow = Some(58.0);
            left_col.style().flex_basis =
                Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));

            // gap-5 between cover column, divider and "More for you".
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_5()
                .child(left_col);

            if show_companions && !companions.is_empty() {
                let mut right_col = div().min_w_0().flex().flex_col().gap(px(2.0));
                right_col.style().flex_grow = Some(42.0);
                right_col.style().flex_basis =
                    Some(gpui::Length::Definite(gpui::DefiniteLength::Fraction(0.0)));
                row = row
                    .child(div().w(px(1.0)).h(px(168.0)).bg(theme.border))
                    .child(
                        right_col
                            .child(div().mb(px(8.0)).child(tracked_text(
                                "MORE FOR YOU",
                                font_with(theme.font_family.clone(), FontWeight::BOLD),
                                9.5,
                                1.0,
                                theme.text_tertiary,
                                13.0,
                            )))
                            .children(companions.into_iter().enumerate().map(|(idx, item)| {
                                let art_small = artwork_tile_scaled(
                                    &self.artwork,
                                    item.artwork_url.as_deref(),
                                    &item.title,
                                    42.0,
                                    42.0,
                                    8.0,
                                    theme,
                                    self.display_scale,
                                    cx,
                                );
                                let item_play = item.clone();
                                let item_ctx = item.clone();
                                let comp_group =
                                    SharedString::from(format!("spotlight-comp-group-{idx}"));
                                div()
                                    .id(SharedString::from(format!("spotlight-comp-{idx}")))
                                    .group(comp_group.clone())
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(10.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(12.0))
                                    .cursor_pointer()
                                    .map(|el| {
                                        hover_fade(
                                            el,
                                            SharedString::from(format!(
                                                "hf:home-spotlight-comp-{idx}"
                                            )),
                                            with_alpha(hover_bg, 0.0),
                                            hover_bg,
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.play_track_radio(item_play.clone(), cx);
                                        }),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.app_handle.open_context_menu(
                                                item_ctx.clone(),
                                                ev.position,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div().relative().flex_shrink_0().child(art_small).child(
                                            // Hover scrim + 14px play glyph,
                                            // like the reference companion rows.
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .rounded(px(8.0))
                                                .bg(with_alpha(gpui::rgb(0x000000).into(), 0.55))
                                                .opacity(0.0)
                                                .group_hover(comp_group, |s| s.opacity(1.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon_box_px(
                                                    theme.icon(WaveIcon::Play),
                                                    14.0,
                                                    gpui::rgb(0xffffff).into(),
                                                )),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.text_primary)
                                                    .child(short_title(&item.title)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(
                                                        crate::components::typography::MICRO,
                                                    ))
                                                    .text_color(theme.text_secondary)
                                                    .child(item.artist),
                                            ),
                                    )
                            })),
                    );
            }

            card = card.child(row);
            return card.into_any_element();
        }

        // Empty fallback spotlight ("YOUR LISTENING ROOM")
        div()
            .w_full()
            .p_5()
            .rounded(px(radius))
            .bg(theme.bg_elevated)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_tertiary)
                            .child("YOUR LISTENING ROOM"),
                    )
                    .child(
                        div()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Find your next favorite."),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .child("Explore YouTube Music or add your local collection."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        // h-9 pill, accent fill, px-5, 13px bold.
                        div()
                            .id("spotlight-find-music")
                            .h(px(36.0))
                            .px(px(20.0))
                            .rounded_full()
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .map(|el| {
                                hover_fade(
                                    el,
                                    "hf:home-spotlight-find-music",
                                    theme.accent,
                                    lerp_rgba(theme.accent, theme.bg_elevated, 0.1),
                                    window,
                                    cx,
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.app_handle.navigate(Route::Search, cx);
                                }),
                            )
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Search),
                                14.0,
                                theme.on_accent,
                            ))
                            .child("Find music"),
                    )
                    .child(
                        // h-9 pill, outline, surface-overlay fill, px-4.
                        div()
                            .id("spotlight-add-folder")
                            .h(px(36.0))
                            .px(px(16.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface_overlay)
                            .text_color(theme.text_primary)
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .map(|el| {
                                hover_fade(
                                    el,
                                    "hf:home-spotlight-add-folder",
                                    theme.surface_overlay,
                                    hover_bg,
                                    window,
                                    cx,
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.app_handle.navigate(Route::Library, cx);
                                }),
                            )
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Folder),
                                14.0,
                                theme.text_primary,
                            ))
                            .child("Add folder"),
                    ),
            )
            .into_any_element()
    }

    fn render_discover_banner(
        &self,
        yt_connected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        // <section rounded-[14px] border outline-soft bg surface p-5>
        let radius = 14.0;
        let msg = self.home_error.clone().unwrap_or_else(|| {
            if yt_connected {
                "Could not load recommendations right now. Try refreshing.".to_string()
            } else {
                "Connect YouTube Music to see personalized recommendations from your account."
                    .to_string()
            }
        });
        let hover_bg = theme.surface_hover;

        div()
            .w_full()
            .p_5()
            .rounded(px(radius))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border_soft)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Discover"),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .child(msg),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        // h-8 rounded-8 outline button, surface-raised fill.
                        div()
                            .id("discover-refresh")
                            .h(px(32.0))
                            .px(px(12.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.surface_raised)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .map(|el| {
                                hover_fade(
                                    el,
                                    "hf:home-discover-refresh",
                                    theme.surface_raised,
                                    hover_bg,
                                    window,
                                    cx,
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.refresh(cx);
                                }),
                            )
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Refresh),
                                13.0,
                                theme.text_primary,
                            ))
                            .child(if self.loading {
                                "Refreshing..."
                            } else {
                                "Refresh"
                            }),
                    )
                    .when(!yt_connected, |el| {
                        el.child(
                            // h-8 rounded-8 accent button.
                            div()
                                .id("discover-connect-account")
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .bg(theme.accent)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.on_accent)
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .map(|el| {
                                    hover_fade(
                                        el,
                                        "hf:home-discover-connect-account",
                                        theme.accent,
                                        lerp_rgba(theme.accent, theme.bg_elevated, 0.1),
                                        window,
                                        cx,
                                    )
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.app_handle.navigate(Route::Auth, cx);
                                    }),
                                )
                                .child(icon_box_px(
                                    theme.icon(WaveIcon::Globe),
                                    13.0,
                                    theme.on_accent,
                                ))
                                .child("Music accounts"),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_quick_picks_grid(
        &self,
        id_prefix: &str,
        title: &str,
        eyebrow: Option<&str>,
        tracks: &Arc<Vec<TrackSummary>>,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let current_id = self.current_playing_id();
        let active_playing = self.is_track_playing();
        let grid_count = if tracks.len() >= 9 {
            9
        } else if tracks.len() >= 6 {
            6
        } else {
            tracks.len()
        };
        let visible_tracks = &tracks[..grid_count];
        let all_for_play = Arc::clone(tracks);
        let hover_bg = theme.surface_hover;

        // .quick-picks-grid { grid-template-columns: repeat(3, minmax(0,1fr)); gap: 4px 10px }
        // @container breakpoints: 2 columns under 820px, 1 under 480px.
        let cols = if viewport_w <= 480.0 {
            1
        } else if viewport_w <= 820.0 {
            2
        } else {
            3
        };
        let mut grid = div().grid().grid_cols(cols).gap_x(px(10.0)).gap_y(px(4.0));
        for (idx, track) in visible_tracks.iter().enumerate() {
            let is_playing_here = current_id.as_deref() == Some(track.id.as_str());
            let art = artwork_tile_scaled(
                &self.artwork,
                track.artwork_url.as_deref(),
                &track.title,
                44.0,
                44.0,
                8.0,
                theme,
                self.display_scale,
                cx,
            );
            let art_box = div()
                .size(px(44.))
                .flex_shrink_0()
                .rounded(px(8.))
                .overflow_hidden()
                .child(art);
            let click_pool = Arc::clone(tracks);
            let context_pool = Arc::clone(tracks);
            let dur = if track.duration_ms > 0 {
                track.format_duration()
            } else {
                String::new()
            };

            grid = grid.child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-qp-{idx}")))
                    .relative()
                    .h(px(56.0))
                    .px_1p5()
                    .py_1()
                    .rounded(px(10.0))
                    .bg(if is_playing_here {
                        theme.accent_soft
                    } else {
                        gpui::rgba(0x00000000)
                    })
                    .map(|el| {
                        hover_fade(
                            el,
                            SharedString::from(format!("hf:home-{id_prefix}-qp-{idx}")),
                            if is_playing_here {
                                theme.accent_soft
                            } else {
                                with_alpha(hover_bg, 0.0)
                            },
                            hover_bg,
                            window,
                            cx,
                        )
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.play_track_radio(click_pool[idx].clone(), cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.app_handle.open_context_menu(
                                context_pool[idx].clone(),
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .child(art_box)
                    .child(crate::components::painter::quick_pick_caption(
                        track.title.clone().into(),
                        track.artist.clone().into(),
                        dur.into(),
                        if is_playing_here {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                        theme.text_secondary,
                        theme.text_tertiary,
                    ))
                    .child(track_overlay(theme, true, is_playing_here, active_playing)),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(self.render_shelf_header(
                id_prefix,
                title,
                eyebrow,
                Some(("Play all", all_for_play)),
                None,
                window,
                cx,
            ))
            .child(grid)
            .into_any_element()
    }

    /// Left/right buttons that scroll a horizontal shelf rail. Desktop mouse
    /// users get the same affordance as the reference carousels; Shift+Wheel
    /// and trackpads work natively through GPUI's scroll handling.
    fn rail_arrows(
        &self,
        rail_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let fg = theme.text_secondary;

        let left_handle = crate::components::persistent_scroll(rail_id.to_string());
        let left_rail = rail_id.to_string();
        let left = div()
            .id(SharedString::from(format!("{rail_id}-arrow-left")))
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border_soft)
            .bg(theme.bg_elevated)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .map(|el| {
                hover_fade(
                    el,
                    SharedString::from(format!("hf:home-{rail_id}-arrow-left")),
                    theme.bg_elevated,
                    hover_bg,
                    window,
                    cx,
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    crate::components::scroll::scroll_horizontal(
                        &left_rail,
                        &left_handle,
                        320.0,
                        window,
                        cx,
                    );
                }),
            )
            .child(icon_box_px(theme.icon(WaveIcon::ChevronLeft), 14.0, fg));

        let right_handle = crate::components::persistent_scroll(rail_id.to_string());
        let right_rail = rail_id.to_string();
        let right = div()
            .id(SharedString::from(format!("{rail_id}-arrow-right")))
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border_soft)
            .bg(theme.bg_elevated)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .map(|el| {
                hover_fade(
                    el,
                    SharedString::from(format!("hf:home-{rail_id}-arrow-right")),
                    theme.bg_elevated,
                    hover_bg,
                    window,
                    cx,
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    crate::components::scroll::scroll_horizontal(
                        &right_rail,
                        &right_handle,
                        -320.0,
                        window,
                        cx,
                    );
                }),
            )
            .child(icon_box_px(theme.icon(WaveIcon::ChevronRight), 14.0, fg));

        div()
            .flex()
            .items_center()
            .gap_1()
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn render_shelf_header(
        &self,
        id_prefix: &str,
        title: &str,
        eyebrow: Option<&str>,
        play_all: Option<(&str, Arc<Vec<TrackSummary>>)>,
        see_all: Option<(&str, Route)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let accent = theme.accent;
        let eyebrow_clean = eyebrow.map(str::trim).filter(|s| !s.is_empty());

        div()
            .flex()
            .items_end()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .when_some(eyebrow_clean, |el, eb| {
                        el.child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_tertiary)
                                .child(eb.to_uppercase()),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when_some(play_all, |el, (label, list)| {
                        let first = list.first().cloned();
                        let label_str = label.to_string();
                        el.when_some(first, |btn_el, first_track| {
                            btn_el.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-play-all")))
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(accent)
                                    .map(|el| {
                                        hover_fade(
                                            el,
                                            SharedString::from(format!(
                                                "hf:home-{id_prefix}-play-all"
                                            )),
                                            with_alpha(theme.surface_hover, 0.0),
                                            theme.surface_hover,
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.play_track_now(
                                                first_track.clone(),
                                                list.as_ref().clone(),
                                            );
                                            cx.notify();
                                        }),
                                    )
                                    .child(label_str),
                            )
                        })
                    })
                    .when_some(see_all, |el, (label, route)| {
                        let label_str = label.to_string();
                        el.child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-see-all")))
                                .px_2()
                                .py_1()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .map(|el| {
                                    hover_fade(
                                        el,
                                        SharedString::from(format!("hf:home-{id_prefix}-see-all")),
                                        with_alpha(theme.surface_hover, 0.0),
                                        theme.surface_hover,
                                        window,
                                        cx,
                                    )
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.app_handle.navigate(route, cx);
                                    }),
                                )
                                .child(label_str),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_yt_shelf(
        &self,
        idx: usize,
        shelf: &YtHomeShelf,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefix = format!("yt-shelf-{idx}");
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;

        let source_idx = self
            .yt_shelves
            .iter()
            .position(|source| std::ptr::eq(source, shelf))
            .expect("rendered shelf belongs to the current feed");
        let (track_summaries, card_summaries) = &self.yt_tracks[source_idx];
        let play_list = if !track_summaries.is_empty() {
            Arc::clone(track_summaries)
        } else {
            Arc::clone(card_summaries)
        };

        let rail_id = format!("{prefix}-rail");
        let mut section = div().flex().flex_col().gap_2p5();

        if !track_summaries.is_empty() {
            section = section.child(self.render_quick_picks_grid(
                &prefix,
                &shelf.title,
                Some(shelf.subtitle.as_str()),
                &track_summaries,
                viewport_w,
                window,
                cx,
            ));
        } else {
            section = section.child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap_3()
                    .child(self.render_shelf_header(
                        &prefix,
                        &shelf.title,
                        Some(shelf.subtitle.as_str()),
                        if !play_list.is_empty() {
                            Some(("Play all", play_list))
                        } else {
                            None
                        },
                        None,
                        window,
                        cx,
                    ))
                    .child(self.rail_arrows(&rail_id, window, cx)),
            );
        }

        if !card_summaries.is_empty() || !shelf.entities.is_empty() {
            // Mixed artist/album rails must retain the tallest card's height
            // even when that card is outside the horizontal viewport.
            let art_height = if !card_summaries.is_empty()
                || shelf
                    .entities
                    .iter()
                    .any(|entity| entity.kind != YouTubeEntityKind::Artist)
            {
                152.0
            } else {
                128.0
            };
            let rail_height = art_height + 24.0 + 25.0 * (theme.line_height / theme.font_size_base);
            let mut rail = div()
                .id(SharedString::from(rail_id.clone()))
                .w_full()
                .min_h(px(rail_height))
                .min_w_0()
                .scroll_x_snapped(rail_id.clone(), 172.0)
                .pb_2()
                .flex()
                .items_start()
                .gap(px(12.0));

            let widths: Vec<f32> = std::iter::repeat_n(160.0, card_summaries.len())
                .chain(shelf.entities.iter().map(|entity| {
                    if entity.kind == YouTubeEntityKind::Artist {
                        148.0
                    } else {
                        160.0
                    }
                }))
                .collect();
            let visible = self.rail_window(&rail_id, &widths);
            let track_count = card_summaries.len();
            if visible.before > 0.0 {
                rail = rail.child(RailWindow::spacer(visible.before));
            }
            for (c_idx, track) in card_summaries.iter().enumerate() {
                if !visible.visible.contains(&c_idx) {
                    continue;
                }
                let cached_art = artwork_image_scaled(
                    &self.artwork,
                    track.artwork_url.as_deref(),
                    152.0,
                    self.display_scale,
                    cx,
                );
                let click_pool = Arc::clone(card_summaries);
                let context_pool = Arc::clone(card_summaries);
                let visual = if let Some((image, opacity)) = cached_art {
                    rail_artwork_caption(
                        image,
                        opacity,
                        152.0,
                        152.0,
                        12.0,
                        track.title.clone(),
                        Some(track.artist.clone().into()),
                        theme.text_primary,
                        theme.text_secondary,
                        theme.surface_overlay,
                        false,
                    )
                    .into_any_element()
                } else {
                    let art = artwork_tile_scaled(
                        &self.artwork,
                        track.artwork_url.as_deref(),
                        &track.title,
                        152.0,
                        152.0,
                        12.0,
                        theme,
                        self.display_scale,
                        cx,
                    );
                    let art_box = div()
                        .relative()
                        .w_full()
                        .rounded(px(12.0))
                        .overflow_hidden()
                        .child(art);
                    div()
                        .flex()
                        .flex_col()
                        .child(art_box)
                        .child(rail_caption(
                            track.title.clone(),
                            Some(track.artist.clone().into()),
                            theme.text_primary,
                            theme.text_secondary,
                            false,
                        ))
                        .into_any_element()
                };
                rail = rail.child(
                    div()
                        .id(SharedString::from(format!("{prefix}-tc-{c_idx}")))
                        .relative()
                        .w(px(160.0))
                        .flex_shrink_0()
                        .p_1()
                        .rounded(px(12.0))
                        .cursor_pointer()
                        .map(|el| {
                            hover_fade(
                                el,
                                SharedString::from(format!("hf:home-{prefix}-tc-{c_idx}")),
                                with_alpha(hover_bg, 0.0),
                                hover_bg,
                                window,
                                cx,
                            )
                        })
                        .flex()
                        .flex_col()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.play_track_radio(click_pool[c_idx].clone(), cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.app_handle.open_context_menu(
                                    context_pool[c_idx].clone(),
                                    ev.position,
                                    cx,
                                );
                            }),
                        )
                        .child(visual)
                        .child(track_overlay(theme, false, false, false)),
                );
            }

            for (e_idx, entity) in shelf.entities.iter().enumerate() {
                if !visible.visible.contains(&(track_count + e_idx)) {
                    continue;
                }
                let is_artist = entity.kind == YouTubeEntityKind::Artist;
                let art_size = if is_artist { 128.0 } else { 152.0 };
                let radius = if is_artist { 64.0 } else { 12.0 };
                let cached_art = artwork_image_scaled(
                    &self.artwork,
                    non_empty_opt(&entity.artwork_url).as_deref(),
                    art_size,
                    self.display_scale,
                    cx,
                );
                let ent_click = entity.clone();
                let subtitle = if !entity.subtitle.trim().is_empty() {
                    entity.subtitle.clone()
                } else if !entity.artist.trim().is_empty() {
                    entity.artist.clone()
                } else if is_artist {
                    "Artist".to_string()
                } else {
                    String::new()
                };
                let visual = if let Some((image, opacity)) = cached_art {
                    rail_artwork_caption(
                        image,
                        opacity,
                        art_size,
                        art_size,
                        radius,
                        entity.name.clone(),
                        (!subtitle.is_empty()).then(|| subtitle.clone().into()),
                        theme.text_primary,
                        if is_artist {
                            theme.text_tertiary
                        } else {
                            theme.text_secondary
                        },
                        theme.surface_overlay,
                        is_artist,
                    )
                    .into_any_element()
                } else {
                    let art = artwork_tile_scaled(
                        &self.artwork,
                        non_empty_opt(&entity.artwork_url).as_deref(),
                        &entity.name,
                        art_size,
                        art_size,
                        radius,
                        theme,
                        self.display_scale,
                        cx,
                    );
                    div()
                        .flex()
                        .flex_col()
                        .when(is_artist, |el| el.items_center())
                        .child(art)
                        .child(rail_caption(
                            entity.name.clone(),
                            (!subtitle.is_empty()).then(|| subtitle.into()),
                            theme.text_primary,
                            if is_artist {
                                theme.text_tertiary
                            } else {
                                theme.text_secondary
                            },
                            is_artist,
                        ))
                        .into_any_element()
                };

                let card = div()
                    .id(SharedString::from(format!("{prefix}-ent-{e_idx}")))
                    .w(px(if is_artist { 148.0 } else { 160.0 }))
                    .flex_shrink_0()
                    .p_1()
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .map(|el| {
                        hover_fade(
                            el,
                            SharedString::from(format!("hf:home-{prefix}-ent-{e_idx}")),
                            with_alpha(hover_bg, 0.0),
                            hover_bg,
                            window,
                            cx,
                        )
                    })
                    .flex()
                    .flex_col()
                    .when(is_artist, |el| el.items_center())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_yt_entity(&ent_click, cx);
                        }),
                    )
                    .child(visual);

                rail = rail.child(card);
            }
            if visible.after > 0.0 {
                rail = rail.child(RailWindow::spacer(visible.after));
            }

            section = section.child(rail);
        }

        section.into_any_element()
    }

    fn render_albums_shelf(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.new_albums.is_empty() {
            return None;
        }
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let mut rail = div()
            .id("fallback-albums-rail")
            .w_full()
            .min_w_0()
            .scroll_x_snapped("fallback-albums-rail", 172.0)
            .pb_2()
            .flex()
            .items_start()
            .gap(px(12.0));

        let visible = self.rail_window("fallback-albums-rail", &vec![160.0; self.new_albums.len()]);
        if visible.before > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.before));
        }
        for (idx, album) in self.new_albums.iter().enumerate() {
            if !visible.visible.contains(&idx) {
                continue;
            }
            let art = artwork_tile_scaled(
                &self.artwork,
                album.artwork_url.as_deref(),
                &album.title,
                152.0,
                152.0,
                12.0,
                theme,
                self.display_scale,
                cx,
            );
            let a_id = album.id.clone();
            let a_title = album.title.clone();
            let a_artist = album.artist.clone();
            let a_art = album.artwork_url.clone();
            let card_group = SharedString::from(format!("fb-album-group-{idx}"));

            rail = rail.child(
                div()
                    .id(SharedString::from(format!("fb-album-{idx}")))
                    .group(card_group.clone())
                    .w(px(160.0))
                    .flex_shrink_0()
                    .p_1()
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .map(|el| {
                        hover_fade(
                            el,
                            SharedString::from(format!("hf:home-fb-album-{idx}")),
                            with_alpha(hover_bg, 0.0),
                            hover_bg,
                            window,
                            cx,
                        )
                    })
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_handle.open_album(
                                a_id.clone(),
                                a_title.clone(),
                                a_artist.clone(),
                                a_art.clone(),
                                cx,
                            );
                        }),
                    )
                    .child(
                        // Hover scrim + 44px accent disc, like the reference shelf cards.
                        div()
                            .relative()
                            .overflow_hidden()
                            .rounded(px(12.0))
                            .child(art)
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(gpui::linear_gradient(
                                        180.0,
                                        gpui::linear_color_stop(gpui::rgba(0x00000000), 0.0),
                                        gpui::linear_color_stop(gpui::rgba(0x0000008c), 1.0),
                                    ))
                                    .opacity(0.0)
                                    .group_hover(card_group, |s| s.opacity(1.0))
                                    .child(
                                        div()
                                            .size(px(44.0))
                                            .rounded_full()
                                            .bg(theme.accent)
                                            .shadow_md()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon_box(
                                                theme.icon(WaveIcon::ArrowRight),
                                                IconSize::Lg,
                                                theme.on_accent,
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .truncate()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(album.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(album.artist.clone()),
                    ),
            );
        }
        if visible.after > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.after));
        }

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .justify_between()
                        .gap_3()
                        .child(self.render_shelf_header(
                            "fb-albums",
                            "Albums For You",
                            Some("Rotation"),
                            None,
                            Some(("See all", Route::Collections)),
                            window,
                            cx,
                        ))
                        .child(self.rail_arrows("fallback-albums-rail", window, cx)),
                )
                .child(rail)
                .into_any_element(),
        )
    }

    fn render_artists_or_mix_shelf(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;

        if let Some(ref mix) = self.personal_mix {
            if !mix.tracks.is_empty() {
                let tracks: Vec<TrackSummary> =
                    mix.tracks.iter().take(12).map(TrackSummary::from).collect();
                let mut rail = div()
                    .id("fb-mix-rail")
                    .w_full()
                    .min_w_0()
                    .scroll_x_snapped("fb-mix-rail", 172.0)
                    .pb_2()
                    .flex()
                    .items_start()
                    .gap(px(12.0));

                let visible = self.rail_window("fb-mix-rail", &vec![160.0; tracks.len()]);
                if visible.before > 0.0 {
                    rail = rail.child(RailWindow::spacer(visible.before));
                }
                for (idx, track) in tracks.iter().enumerate() {
                    if !visible.visible.contains(&idx) {
                        continue;
                    }
                    let art = artwork_tile_scaled(
                        &self.artwork,
                        track.artwork_url.as_deref(),
                        &track.title,
                        152.0,
                        152.0,
                        12.0,
                        theme,
                        self.display_scale,
                        cx,
                    );
                    let t_click = track.clone();
                    let t_ctx = track.clone();
                    let list_play = tracks.clone();
                    rail = rail.child(
                        div()
                            .id(SharedString::from(format!("fb-mix-item-{idx}")))
                            .w(px(160.0))
                            .flex_shrink_0()
                            .p_1()
                            .rounded(px(12.0))
                            .cursor_pointer()
                            .map(|el| {
                                hover_fade(
                                    el,
                                    SharedString::from(format!("hf:home-fb-mix-item-{idx}")),
                                    with_alpha(hover_bg, 0.0),
                                    hover_bg,
                                    window,
                                    cx,
                                )
                            })
                            .flex()
                            .flex_col()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.play_track_now(t_click.clone(), list_play.clone());
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_handle.open_context_menu(
                                        t_ctx.clone(),
                                        ev.position,
                                        cx,
                                    );
                                }),
                            )
                            .child(art)
                            .child(
                                div()
                                    .mt_2()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(track.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(track.artist.clone()),
                            ),
                    );
                }
                if visible.after > 0.0 {
                    rail = rail.child(RailWindow::spacer(visible.after));
                }

                let subtitle = format!("Inspired by {}", mix.seed.artist);
                return Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .justify_between()
                                .gap_3()
                                .child(self.render_shelf_header(
                                    "fb-mix",
                                    "Personal Mix",
                                    Some(subtitle.as_str()),
                                    Some(("Play all", Arc::new(tracks))),
                                    None,
                                    window,
                                    cx,
                                ))
                                .child(self.rail_arrows("fb-mix-rail", window, cx)),
                        )
                        .child(rail)
                        .into_any_element(),
                );
            }
        }

        if self.fallback_artists.is_empty() {
            return None;
        }

        let mut rail = div()
            .id("fb-artists-rail")
            .w_full()
            .min_w_0()
            .scroll_x_snapped("fb-artists-rail", 160.0)
            .pb_2()
            .flex()
            .items_start()
            .gap(px(12.0));

        let visible =
            self.rail_window("fb-artists-rail", &vec![148.0; self.fallback_artists.len()]);
        if visible.before > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.before));
        }
        for (idx, artist) in self.fallback_artists.iter().enumerate() {
            if !visible.visible.contains(&idx) {
                continue;
            }
            let art = artwork_tile_scaled(
                &self.artwork,
                artist.artwork_url.as_deref(),
                &artist.name,
                124.0,
                124.0,
                62.0,
                theme,
                self.display_scale,
                cx,
            );
            let a_id = artist.id.clone();
            let a_name = artist.name.clone();
            let a_art = artist.artwork_url.clone();
            rail = rail.child(
                div()
                    .id(SharedString::from(format!("fb-artist-{idx}")))
                    .w(px(148.0))
                    .flex_shrink_0()
                    .p_1p5()
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .map(|el| {
                        hover_fade(
                            el,
                            SharedString::from(format!("hf:home-fb-artist-{idx}")),
                            with_alpha(hover_bg, 0.0),
                            hover_bg,
                            window,
                            cx,
                        )
                    })
                    .flex()
                    .flex_col()
                    .items_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_handle.open_artist(
                                a_id.clone(),
                                a_name.clone(),
                                a_art.clone(),
                                cx,
                            );
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .mt_2()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(artist.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_center()
                            .text_size(px(11.5))
                            .text_color(theme.text_tertiary)
                            .child(artist.subtitle.clone()),
                    ),
            );
        }
        if visible.after > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.after));
        }

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .justify_between()
                        .gap_3()
                        .child(self.render_shelf_header(
                            "fb-artists",
                            "Artists For You",
                            None,
                            None,
                            Some(("See all", Route::Collections)),
                            window,
                            cx,
                        ))
                        .child(self.rail_arrows("fb-artists-rail", window, cx)),
                )
                .child(rail)
                .into_any_element(),
        )
    }

    fn render_charts_section(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let charts: Vec<TrackSummary> = if !self.feed_data.charts.is_empty() {
            self.feed_data
                .charts
                .iter()
                .take(5)
                .map(TrackSummary::from)
                .collect()
        } else {
            self.quick_picks.iter().take(5).cloned().collect()
        };
        if charts.is_empty() {
            return None;
        }

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let current_id = self.current_playing_id();
        let all_charts = charts.clone();

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.render_shelf_header(
                    "fb-charts",
                    "Trending Now",
                    Some("CHARTS"),
                    Some(("Play all", Arc::new(all_charts))),
                    None,
                    window,
                    cx,
                ))
                .child(div().flex().flex_col().gap_0p5().children(
                    charts.into_iter().enumerate().map(|(i, track)| {
                        let is_playing_here = current_id.as_deref() == Some(track.id.as_str());
                        let art = artwork_tile_scaled(
                            &self.artwork,
                            track.artwork_url.as_deref(),
                            &track.title,
                            40.0,
                            40.0,
                            8.0,
                            theme,
                            self.display_scale,
                            cx,
                        );
                        let t_click = track.clone();
                        let t_ctx = track.clone();
                        let dur = if track.duration_ms > 0 {
                            track.format_duration()
                        } else {
                            String::new()
                        };

                        div()
                            .id(SharedString::from(format!("chart-row-{i}")))
                            .h(px(54.0))
                            .w_full()
                            .px_2()
                            .rounded(px(10.0))
                            .map(|el| {
                                hover_fade(
                                    el,
                                    SharedString::from(format!("hf:home-chart-row-{i}")),
                                    with_alpha(hover_bg, 0.0),
                                    hover_bg,
                                    window,
                                    cx,
                                )
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_3p5()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.play_track_radio(t_click.clone(), cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_handle.open_context_menu(
                                        t_ctx.clone(),
                                        ev.position,
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                div()
                                    .w(px(32.0))
                                    .text_center()
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_tertiary)
                                    .child(format!("{:02}", i + 1)),
                            )
                            .child(art)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if is_playing_here {
                                                theme.accent
                                            } else {
                                                theme.text_primary
                                            })
                                            .child(track.title),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_secondary)
                                            .child(track.artist),
                                    ),
                            )
                            .when(!dur.is_empty(), |el| {
                                el.child(
                                    div()
                                        .w(px(44.0))
                                        .text_right()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_tertiary)
                                        .child(dur),
                                )
                            })
                    }),
                ))
                .into_any_element(),
        )
    }

    fn render_spotify_home(
        &self,
        featured: Option<&TrackSummary>,
        hero_pool: &Arc<Vec<TrackSummary>>,
        kicker: &str,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;

        if self.spotify_failed || self.spotify_sections.as_ref().is_some_and(Vec::is_empty) {
            return div()
                .w_full()
                .p_5()
                .rounded(px(14.0))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("Spotify Home didn't load"),
                )
                .child(div().text_size(px(13.0)).text_color(theme.text_secondary).child(
                    "Spotify sent nothing back. Retry, or sign in to Spotify again in Settings.",
                ))
                .child(
                    div().pt_1().child(
                        LwButton::new("spotify-home-retry", theme)
                            .primary()
                            .label("Retry")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh(cx);
                            })),
                    ),
                )
                .into_any_element();
        }

        if self.spotify_sections.is_none() {
            return self.render_skeleton();
        }
        if featured.is_some() {
            self.render_spotlight(featured, hero_pool, kicker, viewport_w, window, cx)
        } else {
            div().into_any_element()
        }
    }

    fn render_spotify_section(
        &self,
        s_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let Some(section) = self
            .spotify_sections
            .as_ref()
            .and_then(|sections| sections.get(s_idx))
        else {
            return div().into_any_element();
        };
        let art_height = if section.items.iter().any(|item| item.kind != "artist") {
            152.0
        } else {
            128.0
        };
        let rail_height = art_height + 24.0 + 25.0 * (theme.line_height / theme.font_size_base);
        let mut rail = div()
            .id(SharedString::from(format!("sp-home-rail-{s_idx}")))
            .w_full()
            .min_h(px(rail_height))
            .min_w_0()
            .scroll_x(format!("sp-home-rail-{s_idx}"))
            .pb_2()
            .flex()
            .items_start()
            .gap(px(12.0));

        let visible = self.rail_window(
            &format!("sp-home-rail-{s_idx}"),
            &section
                .items
                .iter()
                .map(|item| if item.kind == "artist" { 148.0 } else { 160.0 })
                .collect::<Vec<_>>(),
        );
        if visible.before > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.before));
        }
        for (i_idx, item) in section.items.iter().enumerate() {
            if !visible.visible.contains(&i_idx) {
                continue;
            }
            let is_artist = item.kind == "artist";
            let art = artwork_tile_scaled(
                &self.artwork,
                non_empty_opt(&item.artwork_url).as_deref(),
                &item.name,
                if is_artist { 128.0 } else { 152.0 },
                if is_artist { 128.0 } else { 152.0 },
                if is_artist { 64.0 } else { 12.0 },
                theme,
                self.display_scale,
                cx,
            );
            let item_click = item.clone();
            rail = rail.child(
                div()
                    .id(SharedString::from(format!("sp-home-{s_idx}-{i_idx}")))
                    .w(px(if is_artist { 148.0 } else { 160.0 }))
                    .flex_shrink_0()
                    .p_1()
                    .rounded(px(12.0))
                    .cursor_pointer()
                    .map(|el| {
                        hover_fade(
                            el,
                            SharedString::from(format!("hf:home-sp-home-{s_idx}-{i_idx}")),
                            with_alpha(hover_bg, 0.0),
                            hover_bg,
                            window,
                            cx,
                        )
                    })
                    .flex()
                    .flex_col()
                    .when(is_artist, |el| el.items_center())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_spotify_item(&item_click, cx);
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .mt_2()
                            .w_full()
                            .truncate()
                            .when(is_artist, |el| el.text_center())
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .when(is_artist, |el| el.text_center())
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(item.subtitle.clone()),
                    ),
            );
        }
        if visible.after > 0.0 {
            rail = rail.child(RailWindow::spacer(visible.after));
        }

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap_3()
                    .child(self.render_shelf_header(
                        &format!("sp-shelf-{s_idx}"),
                        &section.title,
                        None,
                        None,
                        None,
                        window,
                        cx,
                    ))
                    .child(self.rail_arrows(&format!("sp-home-rail-{s_idx}"), window, cx)),
            )
            .child(rail)
            .into_any_element()
    }
}

impl HomeView {
    fn render_feed_header(
        &self,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let conn = self.app_state.tube.connection();
        let yt_connected = conn.connected;

        let display_name = self.app_state.prefs.display_name();
        let username = if !display_name.trim().is_empty() {
            display_name.trim().to_string()
        } else {
            conn.account_name.trim().to_string()
        };

        let (greeting, date_label) = local_greeting_and_date();
        let heading = if username.is_empty() {
            greeting.to_string()
        } else {
            format!("{greeting}, {username}")
        };
        let subheading = if username.is_empty() {
            format!("{date_label} · picked for you")
        } else {
            format!("For {username} · {date_label} · picked from your taste")
        };

        let spotify_mode =
            self.app_state.prefs.recommendation_source() == "spotify" && self.spotify_connected;

        let ordered_entries = self.ordered_home_entries();
        let hero_pool = ordered_entries
            .iter()
            .find_map(|entry| {
                let HomeRenderEntry::Yt(idx) = entry else {
                    return None;
                };
                let (tracks, cards) = &self.yt_tracks[*idx];
                if !tracks.is_empty() {
                    Some(tracks)
                } else {
                    (!cards.is_empty()).then_some(cards)
                }
            })
            .unwrap_or_else(|| {
                if self.quick_picks.is_empty() {
                    &self.local_fallback_tracks
                } else {
                    &self.quick_picks
                }
            });
        let featured = hero_pool.first().cloned();
        let kicker = if yt_connected {
            "FOR YOU · YOUTUBE MUSIC MIX"
        } else {
            "FOR YOU · FEATURED MIX"
        };

        // .home-page { gap:22px; padding:20px clamp(18px,2.5vw,32px) 44px }
        let side_pad = (viewport_w * 0.025).clamp(18.0, 32.0).round();
        let mut content = div()
            .w_full()
            .flex_shrink_0()
            .px(px(side_pad))
            .pt(px(20.0))
            .pb(px(22.0))
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(
                div().flex().items_center().justify_between().gap_4().child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(22.0))
                                .line_height(gpui::DefiniteLength::Fraction(1.2))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child(heading),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.0))
                                .text_color(theme.text_secondary)
                                .child(subheading),
                        ),
                ),
            );

        if spotify_mode {
            content = content.child(self.render_spotify_home(
                featured.as_ref(),
                hero_pool,
                kicker,
                viewport_w,
                window,
                cx,
            ));
            return content.into_any_element();
        }

        if featured.is_none() && self.yt_shelves.is_empty() && self.loading {
            content = content.child(self.render_skeleton());
            return content.into_any_element();
        }

        content = content.child(self.render_spotlight(
            featured.as_ref(),
            hero_pool,
            kicker,
            viewport_w,
            window,
            cx,
        ));

        if featured.is_none()
            && self.yt_shelves.is_empty()
            && self.new_albums.is_empty()
            && self.fallback_artists.is_empty()
        {
            content = content.child(self.render_discover_banner(yt_connected, window, cx));
        }

        content.into_any_element()
    }

    fn render_feed_shelf(
        &self,
        idx: usize,
        entry: HomeRenderEntry,
        viewport_w: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shelf = match entry {
            HomeRenderEntry::Yt(shelf_idx) => {
                Some(self.render_yt_shelf(idx, &self.yt_shelves[shelf_idx], viewport_w, window, cx))
            }
            HomeRenderEntry::Fallback(FallbackShelfId::QuickPicks) => {
                (!self.quick_picks.is_empty()).then(|| {
                    self.render_quick_picks_grid(
                        "fb-qp",
                        "Quick Picks",
                        None,
                        &self.quick_picks,
                        viewport_w,
                        window,
                        cx,
                    )
                })
            }
            HomeRenderEntry::Fallback(FallbackShelfId::Albums) => {
                self.render_albums_shelf(window, cx)
            }
            HomeRenderEntry::Fallback(FallbackShelfId::PersonalMix) => {
                self.render_artists_or_mix_shelf(window, cx)
            }
            HomeRenderEntry::Fallback(FallbackShelfId::RecentPlays) => {
                self.render_charts_section(window, cx)
            }
            HomeRenderEntry::Spotify => None,
        };
        let side_pad = (viewport_w * 0.025).clamp(18.0, 32.0).round();
        div()
            .w_full()
            .px(px(side_pad))
            .when_some(shelf, |el, shelf| el.pb(px(22.0)).child(shelf))
            .into_any_element()
    }
}

/// The whole card reveals the control, including the caption. Test the live
/// hitbox again at paint so a stationary pointer follows scrolling cards.
fn track_overlay(theme: &AppTheme, quick: bool, current: bool, playing: bool) -> impl IntoElement {
    let theme = theme.clone();
    gpui::canvas(
        move |bounds, w, cx| {
            let hitbox = w.insert_hitbox(bounds, gpui::HitboxBehavior::Normal);
            let overlay = if current
                || (bounds.contains(&w.mouse_position())
                    && w.content_mask().bounds.contains(&w.mouse_position()))
            {
                let rem = w.rem_size();
                let (origin, side, radius, alpha) = if quick {
                    (
                        bounds.origin
                            + gpui::point(rem * 0.375, (bounds.size.height - px(44.)) / 2.),
                        44.,
                        8.,
                        0.55,
                    )
                } else {
                    (
                        bounds.origin + gpui::point(rem * 0.25, rem * 0.25),
                        152.,
                        12.,
                        0.45,
                    )
                };
                let mut overlay = div()
                    .debug_selector(|| "track-overlay".into())
                    .size(px(side))
                    .rounded(px(radius))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(with_alpha(gpui::rgb(0x000000).into(), alpha))
                    .map(|el| {
                        if quick {
                            el.child(icon_box_px(
                                theme.icon(if current && playing {
                                    WaveIcon::Pause
                                } else {
                                    WaveIcon::Play
                                }),
                                15.,
                                theme.text_primary,
                            ))
                        } else {
                            el.child(
                                div()
                                    .size(px(44.))
                                    .rounded_full()
                                    .bg(theme.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::Play),
                                        IconSize::Sm,
                                        theme.on_accent,
                                    )),
                            )
                        }
                    })
                    .into_any_element();
                overlay.prepaint_as_root(origin, gpui::size(px(side), px(side)).into(), w, cx);
                Some(overlay)
            } else {
                None
            };
            (hitbox, overlay)
        },
        move |_, (hitbox, overlay), w, cx| {
            let hovered = hitbox.is_hovered(w);
            if current || hovered {
                if let Some(mut overlay) = overlay {
                    overlay.paint(w, cx);
                }
            }
            if !current {
                let owner = w.current_view();
                w.on_mouse_event(move |_: &gpui::MouseMoveEvent, phase, w, cx| {
                    if phase == gpui::DispatchPhase::Capture && hitbox.is_hovered(w) != hovered {
                        cx.notify(owner);
                    }
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.display_scale = window.scale_factor();
        self.viewport_width = f32::from(window.viewport_size().width);
        let spotify_mode =
            self.app_state.prefs.recommendation_source() == "spotify" && self.spotify_connected;
        let ordered_entries = self.ordered_home_entries();
        let count = 1 + if spotify_mode {
            self.spotify_sections.as_ref().map_or(0, Vec::len)
        } else {
            ordered_entries.len()
        };
        let key = (
            self.feed_revision,
            format!("{:?}", self.home_layout_config()),
            spotify_mode,
        );
        if self.list_key.as_ref() != Some(&key) || self.feed_list.item_count() != count {
            // Data/layout changes invalidate cached heights. Preserve position
            // during SWR updates; ordinary redraws never reset measured rows.
            let top = self.feed_list.logical_scroll_top();
            crate::components::scroll::cancel_scroll("home-feed");
            self.feed_list.reset(count);
            if self
                .list_key
                .as_ref()
                .is_some_and(|old| old.2 == spotify_mode)
            {
                self.feed_list.scroll_to(gpui::ListOffset {
                    item_ix: top.item_ix.min(count.saturating_sub(1)),
                    offset_in_item: top.offset_in_item,
                });
            }
            self.list_key = Some(key);
        }
        let view = cx.entity().downgrade();
        let viewport_w = f32::from(window.viewport_size().width);
        div()
            .id("home-scroll")
            .size_full()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, |_, _, _| {
                crate::components::scroll::cancel_scroll("home-feed");
            })
            .child(crate::components::scroll::smooth_list(
                list(self.feed_list.clone(), move |row, window, cx| {
                    let element = view
                        .update(cx, |this, cx| {
                            if row == 0 {
                                this.render_feed_header(viewport_w, window, cx)
                            } else if spotify_mode {
                                let side_pad = (viewport_w * 0.025).clamp(18.0, 32.0).round();
                                div()
                                    .w_full()
                                    .px(px(side_pad))
                                    .pb(px(24.0))
                                    .child(this.render_spotify_section(row - 1, window, cx))
                                    .into_any_element()
                            } else {
                                this.render_feed_shelf(
                                    row - 1,
                                    ordered_entries[row - 1],
                                    viewport_w,
                                    window,
                                    cx,
                                )
                            }
                        })
                        .unwrap_or_else(|_| div().into_any_element());
                    element
                })
                .size_full()
                .pb(px(22.0)),
                &self.feed_list,
                "home-feed",
                cx.entity_id(),
            ))
    }
}

fn first_picks_from_shelves(shelves: &[YtHomeShelf]) -> Vec<TrackSummary> {
    for s in shelves {
        if !s.tracks.is_empty() {
            return s.tracks.iter().take(24).map(TrackSummary::from).collect();
        }
        if !s.track_cards.is_empty() {
            return s
                .track_cards
                .iter()
                .take(24)
                .map(TrackSummary::from)
                .collect();
        }
    }
    Vec::new()
}

fn extract_albums_from_shelves(shelves: &[YtHomeShelf]) -> Vec<HomeAlbumCard> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for s in shelves {
        for e in &s.entities {
            if e.kind != YouTubeEntityKind::Album {
                continue;
            }
            let id = if e.browse_id.is_empty() {
                e.playlist_id.clone()
            } else {
                e.browse_id.clone()
            };
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            out.push(HomeAlbumCard {
                id,
                title: e.name.clone(),
                artist: if e.artist.is_empty() {
                    e.subtitle.clone()
                } else {
                    e.artist.clone()
                },
                artwork_url: non_empty_opt(&e.artwork_url),
            });
            if out.len() >= 18 {
                return out;
            }
        }
    }
    out
}

fn extract_artists_from_shelves(shelves: &[YtHomeShelf]) -> Vec<HomeArtistCard> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for s in shelves {
        for e in &s.entities {
            if e.kind != YouTubeEntityKind::Artist {
                continue;
            }
            let id = if e.browse_id.is_empty() {
                format!("name:{}", e.name)
            } else {
                e.browse_id.clone()
            };
            if e.name.trim().is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            out.push(HomeArtistCard {
                id,
                name: e.name.clone(),
                subtitle: if e.subtitle.trim().is_empty() {
                    "Artist".to_string()
                } else {
                    e.subtitle.clone()
                },
                artwork_url: non_empty_opt(&e.artwork_url),
            });
            if out.len() >= 14 {
                return out;
            }
        }
    }
    out
}

fn classify_yt_shelf(title: &str) -> Option<&'static str> {
    let lower = title.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("quick pick") {
        return Some("quick_picks");
    }
    if lower.contains("listen again")
        || lower.contains("keep listening")
        || lower.contains("jump back in")
        || lower.contains("forgotten fav")
        || lower.contains("recently played")
    {
        return Some("recent_plays");
    }
    if lower.contains("new release")
        || lower.contains("new & notable")
        || lower.contains("albums for you")
        || lower.contains("recommended albums")
    {
        return Some("albums");
    }
    if lower.contains("mixed for you")
        || lower.contains("personal mix")
        || lower.contains("your mixes")
        || lower.contains("made for you")
        || lower.contains("endless")
    {
        return Some("personal_mix");
    }
    if lower.contains("moods") || lower.contains("genres") {
        return Some("genres");
    }
    None
}

fn short_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return s;
    }
    if let Some(idx) = s.find(" | ") {
        if idx > 2 {
            s = s[..idx].trim().to_string();
        }
    }
    for marker in [
        " (official",
        " [official",
        " (music video",
        " [music video",
        " (lyric",
        " [lyric",
        " (audio",
        " [audio",
        " (visualizer",
        " [visualizer",
        " (hd",
        " [hd",
        " (4k",
        " [4k",
    ] {
        let lower = s.to_ascii_lowercase();
        if let Some(pos) = lower.find(marker) {
            if pos > 1 {
                s = s[..pos].trim().to_string();
            }
        }
    }
    if s.is_empty() {
        raw.trim().to_string()
    } else {
        s
    }
}

fn local_greeting_and_date() -> (&'static str, String) {
    let (hour, weekday, month, day) = local_calendar_fields();
    let greeting = if hour < 5 {
        "Up late"
    } else if hour < 12 {
        "Good morning"
    } else if hour < 18 {
        "Good afternoon"
    } else {
        "Good evening"
    };
    let weekday_str = match weekday {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    };
    let month_str = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    (greeting, format!("{weekday_str}, {month_str} {day}"))
}

#[cfg(windows)]
fn local_calendar_fields() -> (u16, u16, u16, u16) {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin {
        year: 2026,
        month: 1,
        day_of_week: 0,
        day: 1,
        hour: 12,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    // SAFETY: `st` is a valid stack-allocated `SYSTEMTIME` struct with matching ABI layout.
    unsafe {
        GetLocalTime(&mut st);
    }
    (st.hour, st.day_of_week, st.month, st.day)
}

#[cfg(not(windows))]
fn local_calendar_fields() -> (u16, u16, u16, u16) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let hour = ((secs % 86_400) / 3600) as u16;
    // 1970-01-01 was Thursday (4)
    let weekday = ((days + 4).rem_euclid(7)) as u16;
    // Howard Hinnant civil-from-days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u16;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u16;
    (hour, weekday, m, d)
}

#[cfg(test)]
mod rail_tests {
    use super::RailWindow;

    #[gpui::test]
    fn quick_pick_overlay_tracks_hover_and_preserves_card_clicks(cx: &mut gpui::TestAppContext) {
        use super::*;
        use gpui::{point, size, MouseMoveEvent, ScrollHandle};
        use std::{cell::Cell, rc::Rc};
        struct Page {
            scroll: ScrollHandle,
            clicked: Rc<Cell<bool>>,
            current: bool,
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let theme = AppTheme::midnight();
                let clicked = self.clicked.clone();
                div()
                    .id("picks")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .id("pick")
                            .relative()
                            .w_full()
                            .h(px(56.))
                            .flex()
                            .items_center()
                            .on_mouse_down(MouseButton::Left, move |_, _, _| clicked.set(true))
                            .child(div().size(px(44.)).flex_shrink_0())
                            .child(crate::components::painter::quick_pick_caption(
                                "A title much wider than this card".into(),
                                "Artist".into(),
                                "3:21".into(),
                                theme.text_primary,
                                theme.text_secondary,
                                theme.text_tertiary,
                            ))
                            .child(track_overlay(&theme, true, self.current, true)),
                    )
                    .child(div().h(px(200.)))
            }
        }
        let scroll = ScrollHandle::new();
        let clicked = Rc::new(Cell::new(false));
        let (page, cx) = cx.add_window_view(|_, _| Page {
            scroll: scroll.clone(),
            clicked: clicked.clone(),
            current: false,
        });
        // A full window draw recomputes the mouse hit test between prepaint and paint.
        let draw = |cx: &mut gpui::VisualTestContext, width| {
            cx.simulate_resize(size(px(width), px(100.)));
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(cx, 240.);
        let position = point(px(120.), px(30.));
        cx.simulate_event(MouseMoveEvent {
            position,
            ..Default::default()
        });
        draw(cx, 240.);
        let overlay = cx.debug_bounds("track-overlay").unwrap();
        assert_eq!(overlay.size, size(px(44.), px(44.)));
        cx.simulate_click(position, Default::default());
        assert!(clicked.replace(false));
        scroll.set_offset(point(px(0.), px(-40.)));
        draw(cx, 240.);
        assert_eq!(scroll.offset().y, px(-40.));
        cx.simulate_click(position, Default::default());
        assert!(!clicked.get());
        page.update(cx, |p, _| p.current = true);
        draw(cx, 80.);
        assert_eq!(
            cx.debug_bounds("track-overlay").unwrap().top(),
            overlay.top() - px(40.)
        );
        cx.simulate_click(point(px(20.), px(8.)), Default::default());
        assert!(clicked.get());
    }

    #[test]
    fn mixed_card_widths_preserve_full_scroll_extent() {
        let widths: Vec<_> = (0..40)
            .map(|i| if i % 3 == 0 { 148.0 } else { 160.0 })
            .collect();
        let full = widths.iter().sum::<f32>() + (widths.len() - 1) as f32 * 12.0;
        for offset in [0.0, 600.0, 1800.0, 4000.0] {
            let visible = RailWindow::new(&widths, offset, 800.0);
            let mut parts = widths[visible.visible.clone()].to_vec();
            if visible.before > 0.0 {
                parts.insert(0, visible.before);
            }
            if visible.after > 0.0 {
                parts.push(visible.after);
            }
            let actual = parts.iter().sum::<f32>() + (parts.len() - 1) as f32 * 12.0;
            assert_eq!(actual, full);
            assert!(visible.visible.len() < widths.len());
        }
    }

    #[test]
    fn overscan_includes_viewport_and_handles_refreshed_short_rails() {
        let visible = RailWindow::new(&[160.0; 20], 600.0, 800.0);
        assert!(visible.visible.contains(&3));
        assert!(visible.visible.contains(&8));
        assert!(!visible.visible.contains(&19));
        assert_eq!(RailWindow::new(&[160.0; 2], 5000.0, 800.0).visible, 1..2);
        assert_eq!(RailWindow::new(&[], 0.0, 800.0).visible, 0..0);
    }
}

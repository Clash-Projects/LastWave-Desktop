use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, MouseDownEvent,
    SharedString, Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    extractor::innertube_api::{YouTubeTopResult, YtMoodChip},
    integrations::search::search_repository::{SearchResultItem, SearchTab},
    models::stream_models::PlayableTrack,
    state::AppState,
    storage::{
        library_index::{group_library_albums, merge_library_tracks, LibraryAlbum},
        playlists::StoredTrack,
    },
};

use crate::{
    components::{
        artwork::{artwork_tile, ArtworkCache},
        detail_hero::{color_tile, tile_columns},
        track_row::TrackRow,
    },
    state::{format_ms, non_empty_opt, AppHandle, PlaylistSource, TrackSummary},
    theme::{icon_box, icon_box_px, lerp_rgba, with_alpha, AppTheme, IconSize, WaveIcon},
    views::moods::mood_tint,
};

const MOOD_TILE_COUNT: usize = 10;
const SEARCH_CACHE_CAP: usize = 32;
const DEBOUNCE_MS: u64 = 150;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SearchFilter {
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
    Local,
}

#[derive(Clone)]
struct CachedSearchBundle {
    top_result: Option<YouTubeTopResult>,
    tracks: Vec<TrackSummary>,
    videos: Vec<TrackSummary>,
    albums: Vec<SearchResultItem>,
    artists: Vec<SearchResultItem>,
    playlists: Vec<SearchResultItem>,
    local_tracks: Vec<TrackSummary>,
    local_albums: Vec<LibraryAlbum<StoredTrack>>,
}

/// Search view (1:1 port of `src/ui/search/SearchPage.svelte`).
pub struct SearchView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub query: String,
    pub filter: SearchFilter,
    pub results: Vec<TrackSummary>,
    search_input: Entity<InputState>,
    last_synced_query: String,
    last_searched_query: String,
    suppress_input_change: bool,
    search_seq: u64,
    searching: bool,
    /// The last search never reached YouTube Music, so "no results" would be a lie.
    search_failed: bool,
    top_result: Option<YouTubeTopResult>,
    videos: Vec<TrackSummary>,
    albums: Vec<SearchResultItem>,
    artists: Vec<SearchResultItem>,
    playlists: Vec<SearchResultItem>,
    local_tracks: Vec<TrackSummary>,
    local_albums: Vec<LibraryAlbum<StoredTrack>>,
    recent_searches: Vec<String>,
    mood_chips: Vec<YtMoodChip>,
    moods_loading: bool,
    cache: HashMap<String, CachedSearchBundle>,
    cache_order: VecDeque<String>,
    /// Last window width seen in render; drives responsive table headers.
    viewport_w: f32,
    _subscriptions: Vec<Subscription>,
}

impl SearchView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search songs, albums, artists, playlists...")
        });

        let sub = cx.subscribe_in(
            &search_input,
            window,
            |this, inp, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    if this.suppress_input_change {
                        return;
                    }
                    let val = inp.read(cx).value().to_string();
                    this.query = val.clone();
                    let trimmed = val.trim().to_string();
                    this.last_synced_query = trimmed.clone();
                    if trimmed.is_empty() {
                        this.clear_results_state(cx);
                    } else if trimmed != this.last_searched_query {
                        this.trigger_search(trimmed, true, false, cx);
                    } else {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let trimmed = this.query.trim().to_string();
                    if !trimmed.is_empty() {
                        let repo = Arc::clone(&this.app_state.search_repo);
                        let q_hist = trimmed.clone();
                        tokio::spawn(async move {
                            repo.push_history(&q_hist);
                        });
                        if !this.recent_searches.iter().any(|r| r == &trimmed) {
                            this.recent_searches.insert(0, trimmed.clone());
                            this.recent_searches.truncate(12);
                        }
                        this.trigger_search(trimmed, false, true, cx);
                    }
                }
                _ => {}
            },
        );

        let mut view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            query: String::new(),
            filter: SearchFilter::All,
            results: Vec::new(),
            search_input,
            last_synced_query: String::new(),
            last_searched_query: String::new(),
            suppress_input_change: false,
            search_seq: 0,
            searching: false,
            search_failed: false,
            top_result: None,
            videos: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            playlists: Vec::new(),
            local_tracks: Vec::new(),
            local_albums: Vec::new(),
            recent_searches: Vec::new(),
            mood_chips: Vec::new(),
            moods_loading: false,
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
            viewport_w: 0.0,
            _subscriptions: vec![sub],
        };
        view.load_recent_searches(cx);
        view
    }

    /// Network-backed browse tiles load on first visit, not at startup.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.mood_chips.is_empty() && !self.moods_loading {
            self.load_mood_chips(cx);
        }
    }

    // NOTE: `lastwave-core`'s search history API persists query strings only
    // (`search_repository::{history, push_history, remove_history, clear_history}`
    // backed by the `search_history(query, updated_at_millis)` table). The Tauri
    // reference additionally stores recent track/album/artist entries in
    // WebView localStorage, which has no counterpart here yet.
    fn load_recent_searches(&mut self, cx: &mut Context<Self>) {
        let repo = Arc::clone(&self.app_state.search_repo);
        cx.spawn(async move |this, cx| {
            let history = tokio::task::spawn_blocking(move || repo.history())
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.recent_searches = history;
                cx.notify();
            });
        })
        .detach();
    }

    fn load_mood_chips(&mut self, cx: &mut Context<Self>) {
        if self.moods_loading {
            return;
        }
        self.moods_loading = true;
        let tube = Arc::clone(&self.app_state.tube);
        cx.spawn(async move |this, cx| {
            let chips = tube.fetch_mood_chips().await.unwrap_or_default();
            let filtered: Vec<YtMoodChip> = chips
                .into_iter()
                .filter(|c| {
                    let t = c.title.trim();
                    !t.eq_ignore_ascii_case("podcast") && !t.eq_ignore_ascii_case("podcasts")
                })
                .take(MOOD_TILE_COUNT)
                .collect();
            let _ = this.update(cx, |view, cx| {
                view.moods_loading = false;
                if !filtered.is_empty() {
                    view.mood_chips = filtered;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_results_state(&mut self, cx: &mut Context<Self>) {
        self.search_seq = self.search_seq.wrapping_add(1);
        self.searching = false;
        self.last_searched_query.clear();
        self.top_result = None;
        self.results.clear();
        self.videos.clear();
        self.albums.clear();
        self.artists.clear();
        self.playlists.clear();
        self.local_tracks.clear();
        self.local_albums.clear();
        self.load_recent_searches(cx);
        if self.mood_chips.is_empty() && !self.moods_loading {
            self.load_mood_chips(cx);
        }
        cx.notify();
    }

    fn apply_bundle(&mut self, query: &str, bundle: CachedSearchBundle) {
        self.last_searched_query = query.to_string();
        self.top_result = bundle.top_result;
        self.results = bundle.tracks;
        self.videos = bundle.videos;
        self.albums = bundle.albums;
        self.artists = bundle.artists;
        self.playlists = bundle.playlists;
        self.local_tracks = bundle.local_tracks;
        self.local_albums = bundle.local_albums;
    }

    fn insert_cache(&mut self, key: String, bundle: CachedSearchBundle) {
        self.cache_order.retain(|k| k != &key);
        self.cache.insert(key.clone(), bundle);
        self.cache_order.push_back(key);
        while self.cache.len() > SEARCH_CACHE_CAP {
            if let Some(oldest) = self.cache_order.pop_front() {
                self.cache.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn touch_cache(&mut self, key: &str) -> Option<CachedSearchBundle> {
        let hit = self.cache.get(key).cloned()?;
        self.cache_order.retain(|k| k != key);
        self.cache_order.push_back(key.to_string());
        Some(hit)
    }

    fn trigger_search(
        &mut self,
        raw_query: String,
        debounce: bool,
        record_history: bool,
        cx: &mut Context<Self>,
    ) {
        let q = raw_query.trim().to_string();
        if q.is_empty() {
            self.clear_results_state(cx);
            return;
        }

        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        let cache_key = q.to_lowercase();

        if let Some(cached) = self.touch_cache(&cache_key) {
            self.searching = false;
            self.search_failed = false;
            self.apply_bundle(&q, cached);
            if record_history {
                self.record_history_async(&q, cx);
            }
            cx.notify();
            return;
        }

        self.searching = true;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            if debounce {
                tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS)).await;
                let still_valid = this
                    .read_with(cx, |view, _| view.search_seq == seq && view.query.trim() == q)
                    .unwrap_or(false);
                if !still_valid {
                    return;
                }
            }

            let local_state = Arc::clone(&state);
            let local_q = q.clone();
            let local_fut = tokio::task::spawn_blocking(move || search_local_library(&local_state, &local_q));

            let (tracks_res, albums_res, artists_res, playlists_res, top_res, videos_res, local_res) = tokio::join!(
                state.search_repo.search(SearchTab::Tracks, &q),
                state.search_repo.search(SearchTab::Albums, &q),
                state.search_repo.search(SearchTab::Artists, &q),
                state.search_repo.search(SearchTab::Playlists, &q),
                state.tube.search_top_result(&q),
                state.tube.search_videos(&q, 30),
                local_fut,
            );

            let (local_tracks, local_albums) = local_res.unwrap_or_default();

            let mut tracks: Vec<TrackSummary> = tracks_res
                .into_iter()
                .map(track_summary_from_search_item)
                .collect();

            if tracks.is_empty() && !local_tracks.is_empty() {
                tracks = local_tracks.clone();
            }

            let failed = top_res.is_err() && videos_res.is_err();
            let top_result = top_res.ok().flatten();
            let bundle = CachedSearchBundle {
                top_result,
                tracks,
                videos: videos_res
                    .unwrap_or_default()
                    .iter()
                    .map(TrackSummary::from)
                    .collect(),
                albums: albums_res,
                artists: artists_res
                    .into_iter()
                    .filter(|a| !a.entity_id.is_empty())
                    .collect(),
                playlists: playlists_res
                    .into_iter()
                    .filter(|p| !p.entity_id.is_empty())
                    .collect(),
                local_tracks,
                local_albums,
            };

            let updated = this
                .update(cx, |view, cx| {
                    if view.search_seq != seq {
                        return false;
                    }
                    view.searching = false;
                    view.search_failed = failed;
                    // A cached failure would hide results until the app restarts.
                    if !failed {
                        view.insert_cache(cache_key, bundle.clone());
                    }
                    view.apply_bundle(&q, bundle);
                    cx.notify();
                    true
                })
                .unwrap_or(false);

            if updated && (record_history || debounce) {
                let repo = Arc::clone(&state.search_repo);
                let q_hist = q.clone();
                let history = tokio::task::spawn_blocking(move || {
                    repo.push_history(&q_hist);
                    repo.history()
                })
                .await
                .unwrap_or_default();
                let _ = this.update(cx, |view, cx| {
                    view.recent_searches = history;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn record_history_async(&self, query: &str, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let repo = Arc::clone(&self.app_state.search_repo);
        cx.spawn(async move |this, cx| {
            let history = tokio::task::spawn_blocking(move || {
                repo.push_history(&trimmed);
                repo.history()
            })
            .await
            .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.recent_searches = history;
                cx.notify();
            });
        })
        .detach();
    }

    fn run_query_from_ui(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_string();
        self.query = trimmed.clone();
        self.last_synced_query = trimmed.clone();
        self.suppress_input_change = true;
        self.search_input.update(cx, |inp, cx| {
            inp.set_value(trimmed.clone(), window, cx);
        });
        self.suppress_input_change = false;
        if trimmed.is_empty() {
            self.clear_results_state(cx);
        } else {
            self.trigger_search(trimmed, false, true, cx);
        }
    }

    fn play_track_in_list(
        &mut self,
        track: &TrackSummary,
        list: &[TrackSummary],
        cx: &mut Context<Self>,
    ) {
        let current_q = self.query.trim().to_string();
        if !current_q.is_empty() {
            self.record_history_async(&current_q, cx);
        }
        let queue: Vec<PlayableTrack> = if list.is_empty() {
            vec![track.to_playable()]
        } else {
            list.iter().map(TrackSummary::to_playable).collect()
        };
        let start_idx = list
            .iter()
            .position(|t| t.id == track.id && t.title == track.title)
            .unwrap_or(0);
        let pb = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            pb.play_queue(queue, start_idx, "Search", false, false)
                .await;
        });
    }

    fn open_top_result(&mut self, top: &YouTubeTopResult, cx: &mut Context<Self>) {
        let current_q = self.query.trim().to_string();
        if !current_q.is_empty() {
            self.record_history_async(&current_q, cx);
        }
        match top.kind.as_str() {
            "artist" => {
                if !top.browse_id.is_empty() {
                    self.app_handle.open_artist(
                        top.browse_id.clone(),
                        top.name.clone(),
                        non_empty_opt(&top.artwork_url),
                        cx,
                    );
                }
            }
            "album" => {
                if !top.browse_id.is_empty() {
                    self.app_handle.open_album(
                        top.browse_id.clone(),
                        top.name.clone(),
                        top.artist.clone(),
                        non_empty_opt(&top.artwork_url),
                        cx,
                    );
                }
            }
            "playlist" => {
                let id = if !top.playlist_id.is_empty() {
                    top.playlist_id.clone()
                } else {
                    top.browse_id.clone()
                };
                if !id.is_empty() {
                    self.app_handle.open_playlist(
                        id,
                        top.name.clone(),
                        PlaylistSource::YouTube,
                        cx,
                    );
                }
            }
            _ => {
                if let Some(track) = self.top_result_as_track(top) {
                    let pb = Arc::clone(&self.app_state.playback);
                    let playable = track.to_playable();
                    tokio::spawn(async move {
                        pb.play(playable, "Search", true).await;
                    });
                }
            }
        }
    }

    fn top_result_as_track(&self, top: &YouTubeTopResult) -> Option<TrackSummary> {
        if top.kind != "song" && top.kind != "video" {
            return None;
        }
        if !top.video_id.is_empty() {
            if let Some(existing) = self.results.iter().find(|t| t.video_id == top.video_id) {
                return Some(existing.clone());
            }
            return Some(TrackSummary {
                id: top.video_id.clone(),
                title: top.name.clone(),
                artist: top.artist.clone(),
                album: String::new(),
                duration_ms: parse_duration_from_subtitle(&top.subtitle) * 1000,
                artwork_url: non_empty_opt(&top.artwork_url),
                video_id: top.video_id.clone(),
                album_id: non_empty_opt(&top.browse_id),
                ..Default::default()
            });
        }
        None
    }

    fn toggle_track_like(&mut self, track: &TrackSummary, cx: &mut Context<Self>) {
        let now_liked = self.app_state.playlists.toggle_liked(track.to_stored());
        if !track.video_id.is_empty() && self.app_state.tube.connection().connected {
            let tube = Arc::clone(&self.app_state.tube);
            let vid = track.video_id.clone();
            tokio::spawn(async move {
                if now_liked {
                    let _ = tube.like_video(&vid).await;
                } else {
                    let _ = tube.remove_video_like(&vid).await;
                }
            });
        }
        cx.notify();
    }

    fn render_section_header(
        &self,
        title: &str,
        show_all_target: Option<SearchFilter>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_fg = theme.text_primary;
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(title.to_string()),
            )
            .when_some(show_all_target, |el, target| {
                el.child(
                    div()
                        .id(SharedString::from(format!("search-see-all-{title}")))
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.text_color(hover_fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.filter = target;
                                cx.notify();
                            }),
                        )
                        .child("Show all"),
                )
            })
            .into_any_element()
    }

    fn render_empty_query_view(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let overlay_bg = theme.surface_overlay;
        let mut root = div().flex().flex_col().gap_7();

        if !self.recent_searches.is_empty() {
            let clear_color = theme.text_secondary;
            let clear_hover = theme.text_primary;
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child("Recent searches"),
                            )
                            .child(
                                div()
                                    .id("search-clear-history")
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(clear_color)
                                    .hover(move |s| s.text_color(clear_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.recent_searches.clear();
                                            let repo = Arc::clone(&this.app_state.search_repo);
                                            tokio::spawn(async move {
                                                repo.clear_history();
                                            });
                                            cx.notify();
                                        }),
                                    )
                                    .child("Clear"),
                            ),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(
                        self.recent_searches.iter().enumerate().map(|(idx, item)| {
                            let q_click = item.clone();
                            let q_remove = item.clone();
                            div()
                                .id(("recent-search-card", idx))
                                .flex_1()
                                .min_w(px(220.0))
                                .rounded(px(9.0))
                                .bg(theme.bg_elevated)
                                .border_1()
                                .border_color(theme.border)
                                .hover(move |s| s.bg(theme.surface_raised))
                                .flex()
                                .items_center()
                                .pr(px(5.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.run_query_from_ui(q_click.clone(), window, cx);
                                    }),
                                )
                                .child(
                                    // 6/7 padding, 9px gap, 36px history glyph.
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap(px(9.0))
                                        .px(px(7.0))
                                        .py(px(6.0))
                                        .child(
                                            div()
                                                .w(px(36.0))
                                                .h(px(36.0))
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(icon_box_px(
                                                    theme.icon(WaveIcon::History),
                                                    17.0,
                                                    theme.text_secondary,
                                                )),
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
                                                        .child(item.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(11.5))
                                                        .text_color(theme.text_secondary)
                                                        .child("Search"),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("recent-search-rm", idx))
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .rounded(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .hover(move |s| s.bg(overlay_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.recent_searches.retain(|q| q != &q_remove);
                                                let repo = Arc::clone(&this.app_state.search_repo);
                                                let rm = q_remove.clone();
                                                tokio::spawn(async move {
                                                    repo.remove_history(&rm);
                                                });
                                                cx.notify();
                                            }),
                                        )
                                        .child(icon_box_px(
                                            theme.icon(WaveIcon::Close),
                                            12.0,
                                            theme.text_secondary,
                                        )),
                                )
                        }),
                    )),
            );
        }

        let mood_cols = tile_columns(f32::from(window.viewport_size().width) - 260.0);
        let moods_section =
            if self.moods_loading && self.mood_chips.is_empty() {
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Moods & moments"),
                        )
                        .child(div().grid().grid_cols(mood_cols).gap(px(14.0)).children(
                            (0..MOOD_TILE_COUNT).map(|idx| {
                                div()
                                    .id(("mood-skeleton", idx))
                                    .h(px(112.0))
                                    .rounded(px(14.0))
                                    .bg(theme.bg_elevated)
                                    .border_1()
                                    .border_color(theme.border)
                            }),
                        ))
                        .into_any_element(),
                )
            } else if !self.mood_chips.is_empty() {
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.text_primary)
                                .child("Moods & moments"),
                        )
                        .child(div().grid().grid_cols(mood_cols).gap(px(14.0)).children(
                            self.mood_chips.iter().enumerate().map(|(idx, chip)| {
                                let tint = mood_tint(idx);
                                let browse_id = chip.browse_id.clone();
                                let params = chip.params.clone();
                                let title = chip.title.clone();
                                color_tile(("mood-chip", idx), tint, title.clone())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.app_handle.open_mood(
                                                idx,
                                                browse_id.clone(),
                                                params.clone(),
                                                title.clone(),
                                                cx,
                                            );
                                        }),
                                    )
                            }),
                        ))
                        .into_any_element(),
                )
            } else {
                None
            };

        if let Some(section) = moods_section {
            root = root.child(section);
        }

        root.into_any_element()
    }

    fn render_top_result_card(&self, top: &YouTubeTopResult, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let is_artist = top.kind == "artist";
        let art_size = if top.kind == "video" { 112.0 } else { 104.0 };
        let art_radius = if is_artist { art_size / 2.0 } else { 12.0 };

        let art = artwork_tile(
            &self.artwork,
            non_empty_opt(&top.artwork_url).as_deref(),
            &top.name,
            art_size,
            art_radius,
            theme,
            cx,
        );

        let sub_parts: Vec<&str> = [top.type_label.as_str(), top.subtitle.as_str()]
            .into_iter()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let subtitle = sub_parts.join(" • ");

        let primary_is_play = !matches!(top.kind.as_str(), "artist" | "album" | "playlist");
        let primary_label = match top.kind.as_str() {
            "artist" => "View artist".to_string(),
            "album" => "Open album".to_string(),
            "playlist" => "Open playlist".to_string(),
            _ => "Play".to_string(),
        };

        let top_for_click = top.clone();
        let top_for_btn = top.clone();
        let top_for_ctx = top.clone();
        let ctx_track = self.top_result_as_track(top);

        let has_artist_btn = matches!(top.kind.as_str(), "song" | "video" | "album")
            && !top.artist_browse_id.is_empty()
            && !top.artist.is_empty();
        let artist_id = top.artist_browse_id.clone();
        let artist_name = top.artist.clone();

        let card_bg = gpui::linear_gradient(
            135.0,
            gpui::linear_color_stop(lerp_rgba(theme.bg_elevated, theme.accent, 0.09), 0.0),
            gpui::linear_color_stop(theme.bg_elevated, 1.0),
        );
        let card_hover = lerp_rgba(theme.bg_elevated, theme.accent, 0.12);

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child("Top result"),
            )
            .child(
                div()
                    .id("search-top-result-card")
                    // .top-card: 18px padding + gap, 16px radius, outline-soft hairline.
                    .p(px(18.0))
                    .rounded(px(16.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(theme.border_soft)
                    .hover(move |s| s.bg(card_hover).border_color(theme.border))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_top_result(&top_for_click, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(ref tr) = ctx_track {
                                this.app_handle
                                    .open_context_menu(tr.clone(), ev.position, cx);
                            } else if top_for_ctx.kind == "album" {
                                let album_track = TrackSummary {
                                    id: top_for_ctx.browse_id.clone(),
                                    title: top_for_ctx.name.clone(),
                                    artist: top_for_ctx.artist.clone(),
                                    album: top_for_ctx.name.clone(),
                                    artwork_url: non_empty_opt(&top_for_ctx.artwork_url),
                                    album_id: non_empty_opt(&top_for_ctx.browse_id),
                                    ..Default::default()
                                };
                                this.app_handle
                                    .open_context_menu(album_track, ev.position, cx);
                            }
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(22.0))
                                    .line_height(gpui::DefiniteLength::Fraction(1.15))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .line_clamp(2)
                                    .child(top.name.clone()),
                            )
                            .when(!subtitle.is_empty(), |el| {
                                el.child(
                                    div()
                                        .mt(px(4.0))
                                        .text_size(px(12.5))
                                        .text_color(theme.text_secondary)
                                        .truncate()
                                        .child(subtitle),
                                )
                            })
                            .child(
                                div()
                                    .mt(px(14.0))
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        // Buttons sm: h-34, px-14, 13px, radius 10.
                                        div()
                                            .id("search-top-primary")
                                            .h(px(34.0))
                                            .px(px(14.0))
                                            .rounded(px(10.0))
                                            .bg(theme.accent)
                                            .text_color(theme.on_accent)
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap_2()
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.92))
                                            .when(primary_is_play, |el| {
                                                el.child(icon_box_px(
                                                    theme.icon(WaveIcon::Play),
                                                    13.0,
                                                    theme.on_accent,
                                                ))
                                            })
                                            .child(primary_label)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.open_top_result(&top_for_btn, cx);
                                                }),
                                            ),
                                    )
                                    .when(has_artist_btn, |el| {
                                        el.child(
                                            div()
                                                .id("search-top-artist")
                                                .h(px(34.0))
                                                .px(px(14.0))
                                                .rounded(px(10.0))
                                                .bg(with_alpha(theme.text_primary, 0.06))
                                                .border_1()
                                                .border_color(with_alpha(theme.text_primary, 0.07))
                                                .text_color(theme.text_primary)
                                                .text_size(px(13.0))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(with_alpha(theme.text_primary, 0.084))
                                                })
                                                .child(icon_box_px(
                                                    theme.icon(WaveIcon::Artist),
                                                    13.0,
                                                    theme.text_primary,
                                                ))
                                                .child(artist_name.clone())
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.app_handle.open_artist(
                                                            artist_id.clone(),
                                                            artist_name.clone(),
                                                            None,
                                                            cx,
                                                        );
                                                    }),
                                                ),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_side_songs(&self, songs: &[TrackSummary], cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let all_tracks = Rc::new(self.results.clone());

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(self.render_section_header("Songs", Some(SearchFilter::Songs), cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(songs.iter().enumerate().map(|(idx, track)| {
                        let art = artwork_tile(
                            &self.artwork,
                            track.artwork_url.as_deref(),
                            &track.title,
                            44.0,
                            8.0,
                            theme,
                            cx,
                        );
                        let sub = [track.artist.as_str(), track.album.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" • ");
                        let dur = if track.duration_ms > 0 {
                            format_ms(track.duration_ms)
                        } else {
                            String::new()
                        };
                        let tr_play = track.clone();
                        let list_play = all_tracks.clone();
                        let tr_ctx = track.clone();
                        let row_group =
                            SharedString::from(format!("search-side-group-{idx}"));
                        div()
                            .id(("search-side-song", idx))
                            .group(row_group.clone())
                            .w_full()
                            .px_2()
                            .py_1p5()
                            .rounded(px(10.0))
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_3()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.play_track_in_list(&tr_play, &list_play, cx);
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_handle.open_context_menu(
                                        tr_ctx.clone(),
                                        ev.position,
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                // Hover play scrim over the 44px art.
                                div()
                                    .relative()
                                    .flex_shrink_0()
                                    .child(art)
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .rounded(px(8.0))
                                            .bg(with_alpha(gpui::rgb(0x000000).into(), 0.45))
                                            .opacity(0.0)
                                            .group_hover(row_group, |s| s.opacity(1.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon_box(
                                                theme.icon(WaveIcon::Play),
                                                IconSize::Md,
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
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(track.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .child(sub),
                                    ),
                            )
                            .when(!dur.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_tertiary)
                                        .child(dur),
                                )
                            })
                    })),
            )
            .into_any_element()
    }

    fn render_track_list(
        &self,
        id_prefix: &str,
        tracks: &[TrackSummary],
        full_queue: &[TrackSummary],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full_queue = Rc::new(full_queue.to_vec());
        let tracks = tracks.to_vec();
        let id_prefix = id_prefix.to_string();
        let view = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .child(crate::components::track_row::track_list_header(
                &self.theme,
                true,
                self.viewport_w >= 1024.0,
            ))
            .child(crate::components::virtual_rows::virtual_rows(
                tracks.len(),
                54.0,
                gpui::rems(0.125),
                move |range, _, cx| {
                    view.update(cx, |this, cx| {
                        this.render_track_rows(&id_prefix, range, &tracks, &full_queue, cx)
                    })
                    .unwrap_or_default()
                },
            ))
            .into_any_element()
    }

    fn render_track_rows(
        &self,
        id_prefix: &str,
        range: std::ops::Range<usize>,
        tracks: &[TrackSummary],
        full_queue: &Rc<Vec<TrackSummary>>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(PlayableTrack::media_id);
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();
        let weak_self = cx.entity().downgrade();
        let app_state = Arc::clone(&self.app_state);
        let query_for_hist = self.query.trim().to_string();

        range
            .map(|idx| {
                let track = &tracks[idx];
                let is_curr = current_id.as_deref() == Some(track.id.as_str())
                    || (!track.video_id.is_empty()
                        && current_id.as_deref() == Some(track.video_id.as_str()));
                let is_liked = liked_keys.contains(&track.queue_key());
                let queue_for_row = Rc::clone(full_queue);
                let state_for_play = Arc::clone(&app_state);
                let q_hist = query_for_hist.clone();
                let weak_for_play = weak_self.clone();

                let state_for_like = Arc::clone(&app_state);
                let weak_for_like = weak_self.clone();

                TrackRow::new(
                    id_prefix,
                    idx,
                    track.clone(),
                    self.theme.clone(),
                    self.artwork.clone(),
                    self.app_handle.clone(),
                )
                .is_current(is_curr)
                .is_playing(is_curr && is_playing)
                .is_liked(is_liked)
                .show_album(true)
                .on_play(move |clicked, _window, cx| {
                    let playables: Vec<PlayableTrack> = queue_for_row
                        .iter()
                        .map(TrackSummary::to_playable)
                        .collect();
                    let start = queue_for_row
                        .iter()
                        .position(|t| t.id == clicked.id && t.title == clicked.title)
                        .unwrap_or(0);
                    let pb = Arc::clone(&state_for_play.playback);
                    let repo = Arc::clone(&state_for_play.search_repo);
                    let q_h = q_hist.clone();
                    tokio::spawn(async move {
                        if !q_h.is_empty() {
                            repo.push_history(&q_h);
                        }
                        pb.play_queue(playables, start, "Search", false, false)
                            .await;
                    });
                    if let Some(ent) = weak_for_play.upgrade() {
                        let _ = ent.update(cx, |_, cx| cx.notify());
                    }
                })
                .on_toggle_like(move |liked_track, _window, cx| {
                    if let Some(ent) = weak_for_like.upgrade() {
                        let tr = liked_track.clone();
                        let _ = ent.update(cx, |view, cx| {
                            view.toggle_track_like(&tr, cx);
                        });
                    } else {
                        let _ = state_for_like
                            .playlists
                            .toggle_liked(liked_track.to_stored());
                    }
                })
                .into_any_element()
            })
            .collect()
    }

    fn render_albums_grid(&self, limit: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .flex()
            .flex_wrap()
            .gap_3p5()
            .children(
                self.albums
                    .iter()
                    .take(limit)
                    .enumerate()
                    .map(|(idx, album)| {
                        let art = artwork_tile(
                            &self.artwork,
                            non_empty_opt(&album.artwork_url).as_deref(),
                            &album.name,
                            150.0,
                            10.0,
                            theme,
                            cx,
                        );
                        let id = album.entity_id.clone();
                        let title = album.name.clone();
                        let artist = album.artist.clone();
                        let art_opt = non_empty_opt(&album.artwork_url);
                        let sub = if album.artist.is_empty() {
                            if album.subtitle.is_empty() {
                                "Album".to_string()
                            } else {
                                album.subtitle.clone()
                            }
                        } else {
                            album.artist.clone()
                        };
                        let ctx_summary = TrackSummary {
                            id: id.clone(),
                            title: title.clone(),
                            artist: artist.clone(),
                            album: title.clone(),
                            artwork_url: art_opt.clone(),
                            album_id: non_empty_opt(&id),
                            ..Default::default()
                        };

                        div()
                            .id(("search-album-card", idx))
                            .w(px(166.0))
                            .p_2()
                            .rounded(px(12.0))
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let q = this.query.trim().to_string();
                                    if !q.is_empty() {
                                        this.record_history_async(&q, cx);
                                    }
                                    this.app_handle.open_album(
                                        id.clone(),
                                        title.clone(),
                                        artist.clone(),
                                        art_opt.clone(),
                                        cx,
                                    );
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_handle.open_context_menu(
                                        ctx_summary.clone(),
                                        ev.position,
                                        cx,
                                    );
                                }),
                            )
                            .child(art)
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(album.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(sub),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_artists_grid(&self, limit: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .flex()
            .flex_wrap()
            .gap_3p5()
            .children(
                self.artists
                    .iter()
                    .take(limit)
                    .enumerate()
                    .map(|(idx, artist)| {
                        let art = artwork_tile(
                            &self.artwork,
                            non_empty_opt(&artist.artwork_url).as_deref(),
                            &artist.name,
                            150.0,
                            75.0,
                            theme,
                            cx,
                        );
                        let id = artist.entity_id.clone();
                        let name = artist.name.clone();
                        let art_opt = non_empty_opt(&artist.artwork_url);
                        let sub = if artist.subtitle.is_empty() {
                            "Artist".to_string()
                        } else {
                            artist.subtitle.clone()
                        };

                        div()
                            .id(("search-artist-card", idx))
                            .w(px(166.0))
                            .p_2p5()
                            .rounded(px(12.0))
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1p5()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let q = this.query.trim().to_string();
                                    if !q.is_empty() {
                                        this.record_history_async(&q, cx);
                                    }
                                    this.app_handle.open_artist(
                                        id.clone(),
                                        name.clone(),
                                        art_opt.clone(),
                                        cx,
                                    );
                                }),
                            )
                            .child(art)
                            .child(
                                div()
                                    .w_full()
                                    .text_center()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(artist.name.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_center()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(sub),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_playlists_grid(&self, limit: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        div()
            .flex()
            .flex_wrap()
            .gap_3p5()
            .children(
                self.playlists
                    .iter()
                    .take(limit)
                    .enumerate()
                    .map(|(idx, pl)| {
                        let art = artwork_tile(
                            &self.artwork,
                            non_empty_opt(&pl.artwork_url).as_deref(),
                            &pl.name,
                            150.0,
                            10.0,
                            theme,
                            cx,
                        );
                        let id = pl.entity_id.clone();
                        let title = pl.name.clone();
                        let sub = if pl.subtitle.is_empty() {
                            if pl.artist.is_empty() {
                                "Playlist".to_string()
                            } else {
                                pl.artist.clone()
                            }
                        } else {
                            pl.subtitle.clone()
                        };

                        div()
                            .id(("search-playlist-card", idx))
                            .w(px(166.0))
                            .p_2()
                            .rounded(px(12.0))
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let q = this.query.trim().to_string();
                                    if !q.is_empty() {
                                        this.record_history_async(&q, cx);
                                    }
                                    this.app_handle.open_playlist(
                                        id.clone(),
                                        title.clone(),
                                        PlaylistSource::YouTube,
                                        cx,
                                    );
                                }),
                            )
                            .child(art)
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(pl.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(sub),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_local_results(&self, q: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        if self.local_tracks.is_empty() && self.local_albums.is_empty() {
            return self.render_no_results(
                "No local matches",
                &format!("No downloaded or local library tracks match \"{q}\"."),
            );
        }

        let mut root = div().flex().flex_col().gap_6();

        if !self.local_tracks.is_empty() {
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(format!("Local songs ({})", self.local_tracks.len())),
                    )
                    .child(self.render_track_list(
                        "search-local",
                        &self.local_tracks,
                        &self.local_tracks,
                        cx,
                    )),
            );
        }

        if !self.local_albums.is_empty() {
            let hover_bg = theme.surface_hover;
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(format!("Local albums ({})", self.local_albums.len())),
                    )
                    .child(div().flex().flex_wrap().gap_3p5().children(
                        self.local_albums.iter().enumerate().map(|(idx, album)| {
                            let art = artwork_tile(
                                &self.artwork,
                                non_empty_opt(&album.artwork_url).as_deref(),
                                &album.title,
                                150.0,
                                10.0,
                                theme,
                                cx,
                            );
                            let tracks: Vec<PlayableTrack> = album
                                .tracks
                                .iter()
                                .map(|st| TrackSummary::from(st).to_playable())
                                .collect();
                            let album_title = album.title.clone();
                            div()
                                .id(("search-local-album", idx))
                                .w(px(166.0))
                                .p_2()
                                .rounded(px(12.0))
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, _cx| {
                                        let pb = Arc::clone(&this.app_state.playback);
                                        let q_tracks = tracks.clone();
                                        let label = album_title.clone();
                                        tokio::spawn(async move {
                                            pb.play_queue(q_tracks, 0, &label, false, false).await;
                                        });
                                    }),
                                )
                                .child(art)
                                .child(
                                    div()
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
                                        .child(format!(
                                            "{} • {} tracks",
                                            album.artist,
                                            album.tracks.len()
                                        )),
                                )
                        }),
                    )),
            );
        }

        root.into_any_element()
    }

    fn render_no_results(&self, title: &str, description: &str) -> AnyElement {
        let theme = &self.theme;
        div()
            .w_full()
            .py_12()
            .px_6()
            .rounded(px(14.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(icon_box(
                theme.icon(WaveIcon::Search),
                IconSize::Xxl,
                theme.text_tertiary,
            ))
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text_primary)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .child(description.to_string()),
            )
            .into_any_element()
    }
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport_w = f32::from(window.viewport_size().width);
        // Detect external updates to `self.query` (e.g. TitleBar / CommandPalette navigation).
        let external_q = self.query.trim().to_string();
        if external_q != self.last_synced_query {
            self.last_synced_query = external_q.clone();
            let raw_q = self.query.clone();
            self.suppress_input_change = true;
            self.search_input.update(cx, |inp, cx| {
                inp.set_value(raw_q, window, cx);
            });
            self.suppress_input_change = false;
            if external_q.is_empty() {
                self.clear_results_state(cx);
            } else {
                self.trigger_search(external_q.clone(), false, true, cx);
            }
        }

        let theme = &self.theme;
        let q = self.query.trim().to_string();
        let has_query = !q.is_empty();
        let hover_bg = theme.surface_hover;
        let hover_fg = theme.text_primary;

        let filters = [
            (SearchFilter::All, "All"),
            (SearchFilter::Songs, "Songs"),
            (SearchFilter::Videos, "Videos"),
            (SearchFilter::Albums, "Albums"),
            (SearchFilter::Artists, "Artists"),
            (SearchFilter::Playlists, "Playlists"),
            (SearchFilter::Local, "Local"),
        ];

        // .page-search: max 640, 46px tall, 16/8 padding, 12px radius,
        // surface fill and outline hairline.
        let search_bar = div()
            .w_full()
            .max_w(px(640.0))
            .h(px(46.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .rounded(px(12.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(icon_box_px(
                theme.icon(WaveIcon::Search),
                18.0,
                theme.text_secondary,
            ))
            .child(
                div().flex_1().min_w_0().child(
                    TextInput::new(&self.search_input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false),
                ),
            )
            .when(!self.query.is_empty(), |el| {
                el.child(
                    div()
                        .id("search-page-clear")
                        .w(px(30.0))
                        .h(px(30.0))
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.run_query_from_ui(String::new(), window, cx);
                                this.search_input.update(cx, |inp, cx| {
                                    inp.focus(window, cx);
                                });
                            }),
                        )
                        .child(icon_box_px(
                            theme.icon(WaveIcon::Close),
                            13.0,
                            theme.text_secondary,
                        )),
                )
            });

        let top_vid = self
            .top_result
            .as_ref()
            .map(|t| t.video_id.as_str())
            .unwrap_or("");
        let side_songs: Vec<TrackSummary> = self
            .results
            .iter()
            .filter(|t| top_vid.is_empty() || t.video_id != top_vid)
            .take(4)
            .cloned()
            .collect();

        let all_empty = self.top_result.is_none()
            && self.results.is_empty()
            && self.videos.is_empty()
            && self.albums.is_empty()
            && self.artists.is_empty()
            && self.playlists.is_empty();

        let body: AnyElement = if !has_query {
            self.render_empty_query_view(window, cx)
        } else if self.filter == SearchFilter::Local {
            self.render_local_results(&q, cx)
        } else if self.searching && all_empty {
            div()
                .flex()
                .gap_5()
                .child(
                    div()
                        .w(px(400.0))
                        .h(px(190.0))
                        .rounded(px(16.0))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children((0usize..4).map(|i| {
                            div()
                                .id(("search-skel-row", i))
                                .h(px(52.0))
                                .rounded(px(10.0))
                                .bg(theme.bg_elevated)
                                .border_1()
                                .border_color(theme.border)
                        })),
                )
                .into_any_element()
        } else if all_empty {
            let mut empty_box = div()
                .flex()
                .flex_col()
                .gap_3()
                .child(if self.search_failed {
                    self.render_no_results(
                        "Couldn't reach YouTube Music",
                        "Check your connection, then search again.",
                    )
                } else {
                    self.render_no_results(
                        "No results",
                        &format!("Nothing found for \"{q}\". Check the spelling or try fewer words."),
                    )
                });
            if self.search_failed {
                let retry_q = q.clone();
                empty_box = empty_box.child(
                    div().flex().justify_center().child(
                        LwButton::new("search-retry", theme)
                            .secondary()
                            .leading(WaveIcon::Refresh)
                            .label("Try again")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_search(retry_q.clone(), false, false, cx);
                            })),
                    ),
                );
            }
            if !self.local_tracks.is_empty() || !self.local_albums.is_empty() {
                empty_box = empty_box.child(
                    div().flex().justify_center().child(
                        LwButton::new("search-switch-local", theme)
                            .ghost()
                            .label(format!(
                                "View {} local match{}",
                                self.local_tracks.len() + self.local_albums.len(),
                                if self.local_tracks.len() + self.local_albums.len() == 1 {
                                    ""
                                } else {
                                    "es"
                                }
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.filter = SearchFilter::Local;
                                cx.notify();
                            })),
                    ),
                );
            }
            empty_box.into_any_element()
        } else {
            match self.filter {
                SearchFilter::All => {
                    let mut sections = div().flex().flex_col().gap_7();

                    if self.top_result.is_some() || !side_songs.is_empty() {
                        let mut top_row = div().flex().flex_wrap().gap_5();
                        if let Some(ref top) = self.top_result {
                            top_row = top_row.child(
                                div()
                                    .flex_1()
                                    .min_w(px(240.0))
                                    .max_w(px(440.0))
                                    .child(self.render_top_result_card(top, cx)),
                            );
                        }
                        if !side_songs.is_empty() {
                            top_row = top_row.child(
                                div()
                                    .flex_1()
                                    .min_w(px(320.0))
                                    .child(self.render_side_songs(&side_songs, cx)),
                            );
                        }
                        sections = sections.child(top_row);
                    }

                    let more_tracks: Vec<TrackSummary> = self
                        .results
                        .iter()
                        .filter(|t| {
                            (top_vid.is_empty() || t.video_id != top_vid)
                                && !side_songs
                                    .iter()
                                    .any(|s| s.id == t.id && s.title == t.title)
                        })
                        .take(8)
                        .cloned()
                        .collect();
                    if !more_tracks.is_empty() {
                        sections = sections.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .child(self.render_section_header(
                                    "More songs",
                                    Some(SearchFilter::Songs),
                                    cx,
                                ))
                                .child(self.render_track_list(
                                    "search-more",
                                    &more_tracks,
                                    &self.results,
                                    cx,
                                )),
                        );
                    }

                    if !self.albums.is_empty() {
                        sections = sections.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .child(self.render_section_header(
                                    "Albums",
                                    Some(SearchFilter::Albums),
                                    cx,
                                ))
                                .child(self.render_albums_grid(6, cx)),
                        );
                    }

                    if !self.artists.is_empty() {
                        sections = sections.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .child(self.render_section_header(
                                    "Artists",
                                    Some(SearchFilter::Artists),
                                    cx,
                                ))
                                .child(self.render_artists_grid(6, cx)),
                        );
                    }

                    if !self.playlists.is_empty() {
                        sections = sections.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .child(self.render_section_header(
                                    "Playlists",
                                    Some(SearchFilter::Playlists),
                                    cx,
                                ))
                                .child(self.render_playlists_grid(6, cx)),
                        );
                    }

                    sections.into_any_element()
                }
                SearchFilter::Songs => {
                    if self.results.is_empty() {
                        self.render_no_results("No songs", &format!("No songs match \"{q}\"."))
                    } else {
                        self.render_track_list("search-songs", &self.results, &self.results, cx)
                    }
                }
                SearchFilter::Videos => {
                    if self.videos.is_empty() {
                        self.render_no_results("No videos", &format!("No videos match \"{q}\"."))
                    } else {
                        self.render_track_list("search-videos", &self.videos, &self.videos, cx)
                    }
                }
                SearchFilter::Albums => {
                    if self.albums.is_empty() {
                        self.render_no_results("No albums", &format!("No albums match \"{q}\"."))
                    } else {
                        self.render_albums_grid(self.albums.len(), cx)
                    }
                }
                SearchFilter::Artists => {
                    if self.artists.is_empty() {
                        self.render_no_results("No artists", &format!("No artists match \"{q}\"."))
                    } else {
                        self.render_artists_grid(self.artists.len(), cx)
                    }
                }
                SearchFilter::Playlists => {
                    if self.playlists.is_empty() {
                        self.render_no_results(
                            "No playlists",
                            &format!("No playlists match \"{q}\"."),
                        )
                    } else {
                        self.render_playlists_grid(self.playlists.len(), cx)
                    }
                }
                SearchFilter::Local => self.render_local_results(&q, cx),
            }
        };

        // px-6 py-6 pb-12 md:px-8, space-y-6.
        let side_pad = if f32::from(window.viewport_size().width) >= 768.0 {
            32.0
        } else {
            24.0
        };
        div()
            .id("search-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/search.rs:1946")
            .px(px(side_pad))
            .pt(px(24.0))
            .pb(px(48.0))
            .flex()
            .flex_col()
            .gap(px(24.0))
            .when(!has_query, |el| {
                el.child(
                    div()
                        .text_size(px(22.0))
                        .line_height(gpui::DefiniteLength::Fraction(1.25))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("Search"),
                )
            })
            .child(search_bar)
            .when(has_query, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .children(filters.into_iter().enumerate().map(|(idx, (f, label))| {
                            crate::components::controls::LwButton::new(
                                format!("search-chip-{idx}"),
                                theme,
                            )
                            .chip()
                            .small()
                            .active(self.filter == f)
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter = f;
                                cx.notify();
                            }))
                        }))
                        .when(self.searching, |row| {
                            row.child(
                                div()
                                    .ml_2()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_tertiary)
                                    .child(icon_box(
                                        theme.icon(WaveIcon::Refresh),
                                        IconSize::Xs,
                                        theme.text_tertiary,
                                    ))
                                    .child("Searching..."),
                            )
                        }),
                )
            })
            .child(body)
    }
}

fn track_summary_from_search_item(item: SearchResultItem) -> TrackSummary {
    let id = if item.video_id.is_empty() {
        format!(
            "{}|{}",
            item.name.to_lowercase(),
            item.artist.to_lowercase()
        )
    } else {
        item.video_id.clone()
    };
    TrackSummary {
        id,
        title: item.name,
        artist: item.artist,
        album: item.subtitle,
        duration_ms: (item.duration_seconds.max(0) as u64) * 1000,
        artwork_url: non_empty_opt(&item.artwork_url),
        video_id: item.video_id,
        ..Default::default()
    }
}

fn parse_duration_from_subtitle(subtitle: &str) -> u64 {
    for token in subtitle.split_whitespace() {
        let parts: Vec<&str> = token.split(':').collect();
        if (2..=3).contains(&parts.len()) && parts.iter().all(|p| p.parse::<u64>().is_ok()) {
            let mut total = 0u64;
            for p in parts {
                if let Ok(val) = p.parse::<u64>() {
                    total = total.saturating_mul(60).saturating_add(val);
                }
            }
            if total > 0 {
                return total;
            }
        }
    }
    0
}

fn search_local_library(
    state: &Arc<AppState>,
    query: &str,
) -> (Vec<TrackSummary>, Vec<LibraryAlbum<StoredTrack>>) {
    let q_lower = query.trim().to_lowercase();
    if q_lower.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let playlists = state.playlists.all();
    let local_tracks: Vec<StoredTrack> = playlists.into_iter().flat_map(|pl| pl.tracks).collect();
    let downloads = state.downloads.all();
    let merged = merge_library_tracks(&local_tracks, &downloads);

    let mut seen_tracks = HashSet::new();
    let mut matching_tracks = Vec::new();
    for st in &merged {
        let hay = format!(
            "{}\0{}\0{}",
            st.name.to_lowercase(),
            st.artist.to_lowercase(),
            st.album.to_lowercase()
        );
        if hay.contains(&q_lower) && seen_tracks.insert(st.key()) {
            let mut summary = TrackSummary::from(st);
            summary.is_downloaded = state.downloads.is_downloaded(&st.name, &st.artist);
            matching_tracks.push(summary);
        }
    }

    let albums = group_library_albums(&merged);
    let matching_albums: Vec<LibraryAlbum<StoredTrack>> = albums
        .into_iter()
        .filter(|alb| {
            alb.title.to_lowercase().contains(&q_lower)
                || alb.artist.to_lowercase().contains(&q_lower)
        })
        .collect();

    (matching_tracks, matching_albums)
}

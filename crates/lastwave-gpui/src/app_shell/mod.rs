//! 1:1 port of `src/ui/app_shell/{TitleBar,CommandPalette}.svelte`.
use crate::components::ScrollSurface as _;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnimationExt as _, 
    deferred, div, prelude::*, px, AnyElement, App, Context, Entity, Focusable, FontWeight,
    KeyDownEvent, MouseButton, PathPromptOptions, SharedString, Subscription, Window,
    WindowControlArea,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
    tooltip::Tooltip,
};
use lastwave_core::{
    integrations::search::search_repository::SearchTab, state::AppState,
    storage::library_index::merge_library_tracks,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{AppHandle, ModalKind, RightPanelKind, ToastSeverity, TrackSummary},
    theme::{icon_box, icon_box_px, with_alpha, AppTheme, GlassElevation, IconSize, WaveIcon},
    views::navigation::Route,
};

const TELEGRAM_URL: &str = "https://t.me/clashprojects";
const DISCORD_URL: &str = "https://discord.com/invite/TMCEPSUNk2";
const QUERY_LRU_CAP: usize = 64;

fn shortcut_mod_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

#[derive(Clone)]
enum SearchHitKind {
    Recent {
        query: String,
    },
    Track {
        track: TrackSummary,
    },
    Album {
        id: String,
        title: String,
        artist: String,
        artwork_url: Option<String>,
    },
    Artist {
        id: String,
        name: String,
        artwork_url: Option<String>,
    },
    SeeAll {
        query: String,
    },
}

#[derive(Clone)]
struct SearchHit {
    key: String,
    label: String,
    sub: String,
    art: Option<String>,
    kind: SearchHitKind,
}

#[derive(Clone, Default)]
struct CachedLiveSearch {
    tracks: Vec<TrackSummary>,
    albums: Vec<(String, String, String, Option<String>)>,
    artists: Vec<(String, String, Option<String>)>,
}

pub struct TitleBar {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub title: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Captured at startup: whether the window was opened frameless (modern
    /// top bar). Toggling the pref takes effect after a restart, so the shell
    /// keeps drawing its window controls until then.
    pub modern_titlebar: bool,
    pub search_query: String,
    pub account_name: Option<String>,
    search_input: Entity<InputState>,
    search_focused: bool,
    pending_focus_search: bool,
    pending_sync_query: Option<String>,
    selected_hit_idx: Option<usize>,
    recent_queries: Vec<String>,
    live_results: Option<(String, CachedLiveSearch)>,
    query_lru: HashMap<String, CachedLiveSearch>,
    query_lru_order: VecDeque<String>,
    search_seq: u64,
    profile_menu_open: bool,
    app_menu_open: bool,
    /// Bar button under the pointer; its glyph switches to the hover ink.
    hovered_btn: Option<SharedString>,
    /// Window control under the pointer (0 min, 1 max, 2 close).
    hovered_win: Option<u8>,
    on_back: Box<dyn Fn(&mut Window, &mut Context<Self>) + 'static>,
    on_forward: Box<dyn Fn(&mut Window, &mut Context<Self>) + 'static>,
    on_search: Box<dyn Fn(&str, &mut Window, &mut Context<Self>) + 'static>,
    _subscriptions: Vec<Subscription>,
}

impl TitleBar {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        on_back: impl Fn(&mut Window, &mut Context<Self>) + 'static,
        on_forward: impl Fn(&mut Window, &mut Context<Self>) + 'static,
        on_search: impl Fn(&str, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx
            .new(|cx| {
                InputState::new(window, cx)
                    .placeholder(crate::l10n::t("titlebar.search", "Search"))
            });
        let sub = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Focus => {
                    this.search_focused = true;
                    this.profile_menu_open = false;
                    this.app_menu_open = false;
                    this.recent_queries = this.app_state.db.load_search_history(6);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.search_focused = false;
                    this.selected_hit_idx = None;
                    cx.notify();
                }
                InputEvent::Change => {
                    let val = this.search_input.read(cx).value().to_string();
                    this.on_search_changed(val, cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.submit_search(window, cx);
                }
            },
        );

        // Maximize/restore happens natively via WindowControlArea; re-render
        // the bar when the window bounds change so the max/restore glyph swaps.
        let bounds_sub = cx.observe_window_bounds(window, |_, _, cx| cx.notify());

        let modern_titlebar =
            theme.schema.layout.frameless && app_state.prefs.get_bool("lw_modern_titlebar").unwrap_or(true);
        let recent_queries = app_state.db.load_search_history(6);
        let mut tb = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            title: "LastWave".to_string(),
            can_go_back: false,
            can_go_forward: false,
            modern_titlebar,
            search_query: String::new(),
            account_name: None,
            search_input,
            search_focused: false,
            pending_focus_search: false,
            pending_sync_query: None,
            selected_hit_idx: None,
            recent_queries,
            live_results: None,
            query_lru: HashMap::new(),
            query_lru_order: VecDeque::new(),
            search_seq: 0,
            profile_menu_open: false,
            app_menu_open: false,
            hovered_btn: None,
            hovered_win: None,
            on_back: Box::new(on_back),
            on_forward: Box::new(on_forward),
            on_search: Box::new(on_search),
            _subscriptions: vec![sub, bounds_sub],
        };
        let state = Arc::clone(&tb.app_state);
        tb.sync_account(&state);
        tb
    }

    pub fn sync_account(&mut self, state: &AppState) {
        let display = state.prefs.display_name();
        let conn = state.tube.connection();
        if !display.trim().is_empty() {
            self.account_name = Some(display);
        } else if conn.connected && !conn.account_name.is_empty() {
            self.account_name = Some(conn.account_name);
        } else if conn.connected && !conn.profile_email.is_empty() {
            self.account_name = Some(conn.profile_email);
        } else {
            self.account_name = None;
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_menu_open = false;
        self.app_menu_open = false;
        self.search_focused = true;
        self.recent_queries = self.app_state.db.load_search_history(6);
        self.search_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub fn request_focus_search(&mut self, cx: &mut Context<Self>) {
        self.pending_focus_search = true;
        self.search_focused = true;
        self.profile_menu_open = false;
        self.app_menu_open = false;
        self.recent_queries = self.app_state.db.load_search_history(6);
        cx.notify();
    }

    pub fn set_search_query_deferred(&mut self, query: String, cx: &mut Context<Self>) {
        if self.search_query.trim() != query.trim() {
            self.search_query = query.clone();
            self.pending_sync_query = Some(query);
            cx.notify();
        }
    }

    pub fn is_search_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_focused
            || self
                .search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    pub fn has_open_popover(&self) -> bool {
        self.search_focused || self.profile_menu_open || self.app_menu_open
    }

    pub fn close_popovers(&mut self, cx: &mut Context<Self>) -> bool {
        let had_any = self.search_focused || self.profile_menu_open || self.app_menu_open;
        if had_any {
            self.search_focused = false;
            self.selected_hit_idx = None;
            self.profile_menu_open = false;
            self.app_menu_open = false;
            cx.notify();
        }
        had_any
    }

    fn on_search_changed(&mut self, raw: String, cx: &mut Context<Self>) {
        // Echo of `set_search_query_deferred`: the app filled the box in, so
        // the results popup must not open over the page it just navigated to.
        if raw == self.search_query {
            return;
        }
        self.search_query = raw.clone();
        self.selected_hit_idx = None;
        self.search_focused = true;
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        let trimmed = raw.trim().to_string();

        if trimmed.is_empty() {
            self.recent_queries = self.app_state.db.load_search_history(6);
            self.live_results = None;
            cx.notify();
            return;
        }

        let cache_key = trimmed.to_lowercase();
        if let Some(cached) = self.query_lru.get(&cache_key).cloned() {
            self.touch_lru(&cache_key);
            self.live_results = Some((trimmed, cached));
            cx.notify();
            return;
        }

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let should_run = this
                .read_with(cx, |tb, _| {
                    tb.search_seq == seq && tb.search_query.trim() == trimmed
                })
                .unwrap_or(false);
            if !should_run {
                return;
            }

            let (suggestions, tracks_res, albums_res, artists_res) = tokio::join!(
                state.search_repo.get_suggestions(&trimmed),
                state.search_repo.search(SearchTab::Tracks, &trimmed),
                state.search_repo.search(SearchTab::Albums, &trimmed),
                state.search_repo.search(SearchTab::Artists, &trimmed),
            );

            let mut tracks: Vec<TrackSummary> = tracks_res
                .into_iter()
                .take(4)
                .map(|item| TrackSummary {
                    id: if item.video_id.is_empty() {
                        format!(
                            "{}|{}",
                            item.name.to_lowercase(),
                            item.artist.to_lowercase()
                        )
                    } else {
                        item.video_id.clone()
                    },
                    title: item.name,
                    artist: item.artist,
                    album: item.subtitle,
                    duration_ms: (item.duration_seconds.max(0) as u64) * 1000,
                    artwork_url: (!item.artwork_url.is_empty()).then_some(item.artwork_url),
                    video_id: item.video_id,
                    ..Default::default()
                })
                .collect();

            if tracks.is_empty() {
                let q_lower = trimmed.to_lowercase();
                let playlists = state.playlists.all();
                let local_tracks: Vec<_> = playlists.into_iter().flat_map(|pl| pl.tracks).collect();
                let downloads = state.downloads.all();
                let merged = merge_library_tracks(&local_tracks, &downloads);
                for st in merged {
                    if st.name.to_lowercase().contains(&q_lower)
                        || st.artist.to_lowercase().contains(&q_lower)
                    {
                        tracks.push(TrackSummary::from(&st));
                        if tracks.len() >= 2 {
                            break;
                        }
                    }
                }
            }

            let albums: Vec<(String, String, String, Option<String>)> = albums_res
                .into_iter()
                .take(2)
                .map(|a| {
                    (
                        a.entity_id,
                        a.name,
                        a.artist,
                        (!a.artwork_url.is_empty()).then_some(a.artwork_url),
                    )
                })
                .collect();

            let mut artists: Vec<(String, String, Option<String>)> = artists_res
                .into_iter()
                .take(2)
                .map(|a| {
                    (
                        a.entity_id,
                        a.name,
                        (!a.artwork_url.is_empty()).then_some(a.artwork_url),
                    )
                })
                .collect();

            if artists.is_empty() {
                for s in suggestions {
                    if s.tab == SearchTab::Artists {
                        artists.push((
                            String::new(),
                            s.text,
                            (!s.artwork_url.is_empty()).then_some(s.artwork_url),
                        ));
                        break;
                    }
                }
            }

            let result = CachedLiveSearch {
                tracks,
                albums,
                artists,
            };

            let _ = this.update(cx, |tb, cx| {
                if tb.search_seq == seq && tb.search_query.trim() == trimmed {
                    tb.insert_lru(cache_key, result.clone());
                    tb.live_results = Some((trimmed, result));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn touch_lru(&mut self, key: &str) {
        self.query_lru_order.retain(|k| k != key);
        self.query_lru_order.push_back(key.to_string());
    }

    fn insert_lru(&mut self, key: String, val: CachedLiveSearch) {
        self.query_lru_order.retain(|k| k != &key);
        self.query_lru.insert(key.clone(), val);
        self.query_lru_order.push_back(key);
        while self.query_lru.len() > QUERY_LRU_CAP {
            if let Some(oldest) = self.query_lru_order.pop_front() {
                self.query_lru.remove(&oldest);
            } else {
                break;
            }
        }
    }

    fn build_search_hits(&self) -> Vec<SearchHit> {
        let query = self.search_query.trim();
        if query.is_empty() {
            return self
                .recent_queries
                .iter()
                .take(4)
                .map(|q| SearchHit {
                    key: format!("recent:{q}"),
                    label: q.clone(),
                    sub: "Recent".to_string(),
                    art: None,
                    kind: SearchHitKind::Recent { query: q.clone() },
                })
                .collect();
        }

        let mut hits = Vec::new();
        if let Some((cached_q, data)) = &self.live_results {
            if cached_q == query {
                for track in data.tracks.iter().take(2) {
                    hits.push(SearchHit {
                        key: format!("track:{}", track.id),
                        label: track.title.clone(),
                        sub: if track.artist.is_empty() {
                            "Song".to_string()
                        } else {
                            format!("Song · {}", track.artist)
                        },
                        art: track.artwork_url.clone(),
                        kind: SearchHitKind::Track {
                            track: track.clone(),
                        },
                    });
                }
                if let Some((id, title, artist, art)) = data.albums.first() {
                    hits.push(SearchHit {
                        key: format!("album:{id}:{title}"),
                        label: title.clone(),
                        sub: if artist.is_empty() {
                            "Album".to_string()
                        } else {
                            format!("Album · {artist}")
                        },
                        art: art.clone(),
                        kind: SearchHitKind::Album {
                            id: id.clone(),
                            title: title.clone(),
                            artist: artist.clone(),
                            artwork_url: art.clone(),
                        },
                    });
                }
                if let Some((id, name, art)) = data.artists.first() {
                    hits.push(SearchHit {
                        key: format!("artist:{id}:{name}"),
                        label: name.clone(),
                        sub: "Artist".to_string(),
                        art: art.clone(),
                        kind: SearchHitKind::Artist {
                            id: id.clone(),
                            name: name.clone(),
                            artwork_url: art.clone(),
                        },
                    });
                }
            }
        }

        hits.push(SearchHit {
            key: "see-all".to_string(),
            label: format!("See all results for “{query}”"),
            sub: "Open Search page".to_string(),
            art: None,
            kind: SearchHitKind::SeeAll {
                query: query.to_string(),
            },
        });
        hits
    }

    fn execute_hit(&mut self, hit: SearchHit, window: &mut Window, cx: &mut Context<Self>) {
        self.search_focused = false;
        self.selected_hit_idx = None;
        match hit.kind {
            SearchHitKind::Recent { query } => {
                self.search_query = query.clone();
                self.search_input.update(cx, |inp, cx| {
                    inp.set_value(query.clone(), window, cx);
                });
                self.app_state.db.push_search_history(&query);
                (self.on_search)(&query, window, cx);
            }
            SearchHitKind::Track { track } => {
                let playable = track.to_playable();
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move {
                    pb.play(playable, "search-suggestion", false).await;
                });
            }
            SearchHitKind::Album {
                id,
                title,
                artist,
                artwork_url,
            } => {
                if id.is_empty() {
                    (self.on_search)(&title, window, cx);
                } else {
                    self.app_handle
                        .open_album(id, title, artist, artwork_url, cx);
                }
            }
            SearchHitKind::Artist {
                id,
                name,
                artwork_url,
            } => {
                if id.is_empty() {
                    (self.on_search)(&name, window, cx);
                } else {
                    self.app_handle.open_artist(id, name, artwork_url, cx);
                }
            }
            SearchHitKind::SeeAll { query } => {
                if !query.is_empty() {
                    self.app_state.db.push_search_history(&query);
                }
                (self.on_search)(&query, window, cx);
            }
        }
        cx.notify();
    }

    fn submit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hits = self.build_search_hits();
        if let Some(idx) = self.selected_hit_idx {
            if let Some(hit) = hits.get(idx).cloned() {
                self.execute_hit(hit, window, cx);
                return;
            }
        }
        let query = self.search_query.trim().to_string();
        if !query.is_empty() {
            self.app_state.db.push_search_history(&query);
            self.recent_queries = self.app_state.db.load_search_history(6);
        }
        self.search_focused = false;
        self.selected_hit_idx = None;
        (self.on_search)(&query, window, cx);
        cx.notify();
    }

    fn on_search_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.search_focused = false;
            self.selected_hit_idx = None;
            cx.notify();
            return;
        }
        if key != "down" && key != "up" {
            return;
        }
        let hits = self.build_search_hits();
        if hits.is_empty() {
            return;
        }
        cx.stop_propagation();
        self.search_focused = true;
        let next = match (key, self.selected_hit_idx) {
            ("down", None) => Some(0),
            ("down", Some(i)) => Some((i + 1).min(hits.len().saturating_sub(1))),
            ("up", None) => Some(hits.len().saturating_sub(1)),
            ("up", Some(0)) => None,
            ("up", Some(i)) => Some(i.saturating_sub(1)),
            _ => self.selected_hit_idx,
        };
        self.selected_hit_idx = next;
        cx.notify();
    }

    fn pick_avatar_picture(&mut self, cx: &mut Context<Self>) {
        self.profile_menu_open = false;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose avatar picture".into()),
        });
        let handle = self.app_handle.clone();
        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path_str = path.to_string_lossy().into_owned();
            let _ = cx.update(|cx| {
                handle.open_modal(
                    ModalKind::AvatarCrop {
                        image_path: path_str,
                    },
                    cx,
                );
            });
        })
        .detach();
        cx.notify();
    }

    fn render_bar_button(
        &self,
        id: &'static str,
        icon: impl Into<SharedString>,
        tooltip: String,
        disabled: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let pressed_bg = theme.surface_pressed;
        let fg = if disabled {
            with_alpha(theme.text_secondary, 0.35)
        } else {
            theme.text_secondary
        };
        let hover_fg = theme.text_primary;
        let icon: SharedString = icon.into();
        let hover_id = SharedString::from(id);
        let hovered = self.hovered_btn.as_ref() == Some(&hover_id);
        let hover_id_for_listener = hover_id.clone();
        let icon_color = if hovered { hover_fg } else { fg };

        let mut btn = div()
            .id(id)
            .w(px(36.0))
            .h(px(36.0))
            .rounded(px(theme.radius.max(6.0)))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.5))
            .text_color(fg)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            // .bar-btn icons are 15px (WaveDensity.iconSecondary).
            .child(icon_box_px(icon, 15.0, icon_color));

        if !disabled {
            btn = btn
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .active(move |s| s.bg(pressed_bg).opacity(0.85))
                .on_hover(cx.listener(move |this, is_hovered, _, cx| {
                    if *is_hovered {
                        this.hovered_btn = Some(hover_id_for_listener.clone());
                    } else if this.hovered_btn.as_ref() == Some(&hover_id_for_listener) {
                        this.hovered_btn = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        on_click(this, window, cx);
                    }),
                );
        }

        btn.into_any_element()
    }

    fn render_window_controls(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let hover_fg = theme.text_primary;
        // Full screen (F11) drops the native min/max hit-testing, so those two
        // buttons handle clicks themselves there: minimize, and leave full screen.
        let fullscreen = window.is_fullscreen();
        let max_icon = theme.icon(if fullscreen || window.is_maximized() {
            WaveIcon::ChromeRestore
        } else {
            WaveIcon::ChromeMaximize
        });
        let controls_right = theme.schema.layout.titlebar_buttons_right;

        let close_hover_bg = theme.danger;
        // .win-btn.danger:hover { color: #fff }
        let close_hover_fg: gpui::Rgba = gpui::rgb(0xffffff).into();

        // Windows uses native hit testing (including Snap Layouts) when it can.
        // The GPUI handlers below are attached on every platform as well, so a
        // stale hit test (or full screen, where the native areas are dropped)
        // can never leave the buttons dead: if the NC path runs it consumes the
        // event, otherwise the click lands here.
        let min_btn = div()
            .id("win-min")
            .when(cfg!(windows) && !fullscreen, |el| {
                el.window_control_area(WindowControlArea::Min)
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.minimize_window();
            })
            .w(px(44.0))
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(theme.text_secondary)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .tooltip(|window, cx| {
                Tooltip::new(crate::l10n::t("titlebar.minimize", "Minimize")).build(window, cx)
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                let next = if *hovered { Some(0u8) } else { None };
                if this.hovered_win != next {
                    this.hovered_win = next;
                    cx.notify();
                }
            }))
            .child(icon_box(
                theme.icon(WaveIcon::ChromeMinimize),
                IconSize::Xs,
                if self.hovered_win == Some(0) {
                    hover_fg
                } else {
                    theme.text_secondary
                },
            ));

        let max_btn = div()
            .id("win-max")
            .when(cfg!(windows) && !fullscreen, |el| {
                el.window_control_area(WindowControlArea::Max)
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    window.zoom_window();
                }
            })
            .w(px(44.0))
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(theme.text_secondary)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .tooltip(move |window, cx| {
                let label = if window.is_fullscreen() {
                    "Exit full screen"
                } else if window.is_maximized() {
                    crate::l10n::t("titlebar.restore", "Restore")
                } else {
                    crate::l10n::t("titlebar.maximize", "Maximize")
                };
                Tooltip::new(label).build(window, cx)
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                let next = if *hovered { Some(1u8) } else { None };
                if this.hovered_win != next {
                    this.hovered_win = next;
                    cx.notify();
                }
            }))
            .child(icon_box(
                max_icon,
                IconSize::Xs,
                if self.hovered_win == Some(1) {
                    hover_fg
                } else {
                    theme.text_secondary
                },
            ));

        let app_state = Arc::clone(&self.app_state);
        let app_handle = self.app_handle.clone();
        let close_btn = div()
            .id("win-close")
            .when(cfg!(windows), |el| {
                el.window_control_area(WindowControlArea::Close)
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                if crate::prepare_window_close(&app_state, app_handle.0.as_ref(), window, cx) {
                    window.remove_window();
                }
            })
            .w(px(44.0))
            .h(px(44.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(theme.text_secondary)
            .hover(move |s| s.bg(close_hover_bg).text_color(close_hover_fg))
            .tooltip(|window, cx| {
                Tooltip::new(crate::l10n::t("titlebar.close", "Close")).build(window, cx)
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                let next = if *hovered { Some(2u8) } else { None };
                if this.hovered_win != next {
                    this.hovered_win = next;
                    cx.notify();
                }
            }))
            .child(icon_box(
                theme.icon(WaveIcon::Close),
                IconSize::Xs,
                if self.hovered_win == Some(2) {
                    close_hover_fg
                } else {
                    theme.text_secondary
                },
            ));

        if controls_right {
            div()
                .flex()
                .items_center()
                .h_full()
                .pl(px(2.0))
                .child(min_btn)
                .child(max_btn)
                .child(close_btn)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .h_full()
                .pr(px(2.0))
                .child(close_btn)
                .child(max_btn)
                .child(min_btn)
                .into_any_element()
        }
    }

    fn route_glyph(&self, route: Route) -> String {
        self.theme.icon_for_key(route.key(), route.icon())
    }

    fn render_menu_row(
        &self,
        id: &'static str,
        icon: impl Into<SharedString>,
        label: &str,
        hint: Option<&str>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let active_bg = theme.surface_pressed;
        let icon: SharedString = icon.into();
        // .lw-menu-row: min-height 32, 6/10/6/12 padding, 10px radius, 14px text.
        div()
            .id(id)
            .w_full()
            .min_h(px(32.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .py(px(6.0))
            .rounded(px((theme.radius_menu - 4.0).max(0.0)))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .active(move |s| s.bg(active_bg))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(14.0))
            .line_height(gpui::DefiniteLength::Fraction(1.3))
            .text_color(theme.text_primary)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
            .child(
                div()
                    .w(px(18.0))
                    .flex_shrink_0()
                    .text_color(theme.text_secondary)
                    .child(icon_box_px(icon, 15.0, theme.text_secondary)),
            )
            .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
            .when_some(hint.map(str::to_string), |el, h| {
                el.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_tertiary)
                        .child(h),
                )
            })
            .into_any_element()
    }
}

/// Tiling compositors place and close windows themselves and ask apps not to
/// draw window controls.
fn is_tiling_desktop(xdg_current_desktop: &str) -> bool {
    const TILING: [&str; 7] = ["niri", "sway", "hyprland", "river", "i3", "qtile", "dwl"];
    xdg_current_desktop
        .split(':')
        .any(|desktop| TILING.contains(&desktop.trim().to_ascii_lowercase().as_str()))
}

fn window_buttons_hidden() -> bool {
    static HIDDEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HIDDEN.get_or_init(|| {
        cfg!(target_os = "linux")
            && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|v| is_tiling_desktop(&v))
    })
}

#[test]
fn tiling_desktops_are_detected() {
    assert!(is_tiling_desktop("sway:wlroots"));
    assert!(is_tiling_desktop("Hyprland"));
    assert!(!is_tiling_desktop("ubuntu:GNOME"));
    assert!(!is_tiling_desktop("swaybar"));
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(q) = self.pending_sync_query.take() {
            self.search_input.update(cx, |inp, cx| {
                inp.set_value(q, window, cx);
            });
        }
        if self.pending_focus_search {
            self.pending_focus_search = false;
            self.search_input.update(cx, |inp, cx| {
                inp.focus(window, cx);
            });
        }

        let theme = &self.theme;
        // Modern = custom (frameless) top bar; Legacy = native OS title bar,
        // in which case the shell does not draw its own window controls.
        // The mode is fixed for the session (native decorations cannot be
        // added back at runtime); the pref only changes after a restart.
        let frameless = self.modern_titlebar;
        let modern_pref = self
            .app_state
            .prefs
            .get_bool("lw_modern_titlebar")
            .unwrap_or(true);
        let mod_key = shortcut_mod_label();
        let controls_right = theme.schema.layout.titlebar_buttons_right;
        let viewport_w = f32::from(window.viewport_size().width);
        // style:width="round(nearest, clamp(140px, 28vw, 300px), var(--lw-px-step, 1px))"
        let search_w = (viewport_w * 0.28).clamp(140.0, 300.0).round();
        // The suggestions flyout is inset-x-0 under the search field.
        let dropdown_w = search_w;

        let nav_cluster = div()
            .flex()
            .items_center()
            .gap_0p5()
            .pl(px(6.0))
            .child(self.render_bar_button(
                "titlebar-rail-toggle",
                theme.icon(WaveIcon::PanelLeft),
                crate::l10n::t("titlebar.toggle_navigation", "Toggle navigation").to_string(),
                false,
                |this, _, cx| this.app_handle.toggle_nav_collapsed(cx),
                cx,
            ))
            .child(self.render_bar_button(
                "titlebar-back",
                theme.icon(WaveIcon::ChevronLeft),
                crate::l10n::t("titlebar.back", "Back").to_string(),
                !self.can_go_back,
                |this, window, cx| (this.on_back)(window, cx),
                cx,
            ))
            .child(self.render_bar_button(
                "titlebar-forward",
                theme.icon(WaveIcon::ChevronRight),
                crate::l10n::t("titlebar.forward", "Forward").to_string(),
                !self.can_go_forward,
                |this, window, cx| (this.on_forward)(window, cx),
                cx,
            ));

        // Search box + live dropdown
        let hits = self.build_search_hits();
        let show_dropdown = self.search_focused
            && (!self.search_query.trim().is_empty() || !self.recent_queries.is_empty());
        let search_empty = self.search_query.is_empty();
        let hover_bg = theme.surface_hover;
        let text_primary = theme.text_primary;

        let search_box = div()
            .id("titlebar-search-root")
            .relative()
            .w(px(search_w))
            .ml_2()
            .on_key_down(cx.listener(Self::on_search_key_down))
            .child(
                // .title-search-input: 30px tall, 8px radius, 32/28 padding,
                // Fluent text-field fill/stroke with an accent focus underline.
                div()
                    .relative()
                    .h(px(30.0))
                    .pl(px(32.0))
                    .pr(px(28.0))
                    .rounded(px(8.0))
                    .bg(if self.search_focused {
                        theme.surface_raised
                    } else {
                        with_alpha(theme.text_primary, 0.06)
                    })
                    .border_1()
                    .border_color(with_alpha(theme.text_primary, 0.08))
                    .when(!self.search_focused, |el| {
                        el.hover(move |s| s.bg(with_alpha(text_primary, 0.085)))
                    })
                    .flex()
                    .items_center()
                    .when(self.search_focused, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(px(1.0))
                                .right(px(1.0))
                                .bottom(px(1.0))
                                .h(px(2.0))
                                .bg(theme.accent),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(8.0))
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Search),
                                15.0,
                                theme.text_tertiary,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                TextInput::new(&self.search_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false),
                            ),
                    )
                    .when(!search_empty, |el| {
                        el.child(
                            div()
                                .id("titlebar-search-clear")
                                .absolute()
                                .right(px(4.0))
                                .top(px(5.0))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.text_tertiary)
                                .hover(move |s| s.text_color(text_primary))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.search_query.clear();
                                        this.live_results = None;
                                        this.selected_hit_idx = None;
                                        this.recent_queries =
                                            this.app_state.db.load_search_history(6);
                                        this.search_input.update(cx, |inp, cx| {
                                            inp.set_value("", window, cx);
                                            inp.focus(window, cx);
                                        });
                                        cx.notify();
                                    }),
                                )
                                .child(icon_box_px(
                                    theme.icon(WaveIcon::Close),
                                    10.0,
                                    theme.text_tertiary,
                                )),
                        )
                    })
                    .when(search_empty && !self.search_focused, |el| {
                        el.child(
                            div()
                                .absolute()
                                .right(px(8.0))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(with_alpha(theme.text_tertiary, 0.7))
                                .child(format!("{mod_key} F")),
                        )
                    }),
            )
            .when(show_dropdown && !hits.is_empty(), |el| {
                el.child(
                    deferred(div()
                        .id("titlebar-search-dropdown")
                        .occlude()
                        .absolute()
                        .top(px(34.0))
                        .left_0()
                        .w(px(dropdown_w))
                        // .lw-flyout-surface: 4px padding, 14px radius.
                        .p(px(4.0))
                        .rounded(px(theme.radius_menu))
                        .bg(theme.glass(GlassElevation::Popover).fill)
                        .border_1()
                        .border_color(theme.glass(GlassElevation::Popover).border)
                        .shadow_md()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(hits.into_iter().enumerate().map(|(idx, hit)| {
                            let is_sel = self.selected_hit_idx == Some(idx);
                            let hit_for_click = hit.clone();
                            let icon_or_art: AnyElement = match &hit.kind {
                                SearchHitKind::Recent { .. } => div()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(icon_box_px(
                                        theme.icon(WaveIcon::History),
                                        15.0,
                                        theme.text_secondary,
                                    ))
                                    .into_any_element(),
                                SearchHitKind::SeeAll { .. } => div()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(icon_box_px(
                                        theme.icon(WaveIcon::Search),
                                        15.0,
                                        theme.text_secondary,
                                    ))
                                    .into_any_element(),
                                SearchHitKind::Artist { .. } => artwork_tile(
                                    &self.artwork,
                                    hit.art.as_deref(),
                                    &hit.label,
                                    28.0,
                                    14.0,
                                    theme,
                                    cx,
                                ),
                                _ => artwork_tile(
                                    &self.artwork,
                                    hit.art.as_deref(),
                                    &hit.label,
                                    28.0,
                                    8.0,
                                    theme,
                                    cx,
                                ),
                            };

                            let recent_q = match &hit.kind {
                                SearchHitKind::Recent { query } => Some(query.clone()),
                                _ => None,
                            };
                            let track_opt = match &hit.kind {
                                SearchHitKind::Track { track } => Some(track.clone()),
                                _ => None,
                            };

                            div()
                                .id(SharedString::from(format!("tb-hit-{idx}-{}", hit.key)))
                                .w_full()
                                .px_1p5()
                                .py_1p5()
                                .rounded(px(8.0))
                                .cursor_pointer()
                                .when(is_sel, |r| r.bg(theme.surface_pressed))
                                .when(!is_sel, |r| r.hover(move |s| s.bg(hover_bg)))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.execute_hit(hit_for_click.clone(), window, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(icon_or_art)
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
                                                        .line_height(gpui::DefiniteLength::Fraction(1.25))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme.text_primary)
                                                        .child(hit.label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .mt(px(2.0))
                                                        .text_size(px(11.5))
                                                        .line_height(gpui::DefiniteLength::Fraction(1.25))
                                                        .text_color(theme.text_secondary)
                                                        .child(hit.sub.clone()),
                                                ),
                                        ),
                                )
                                .when_some(recent_q, |row, rq| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("tb-rm-recent-{idx}")))
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(10.0))
                                            .text_color(theme.text_tertiary)
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.app_state.db.remove_search_history(&rq);
                                                    this.recent_queries =
                                                        this.app_state.db.load_search_history(6);
                                                    cx.notify();
                                                }),
                                            )
                                            .child(icon_box(
                                                theme.icon(WaveIcon::Close),
                                                IconSize::Xs,
                                                theme.text_tertiary,
                                            )),
                                    )
                                })
                                .when_some(track_opt, |row, track| {
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("tb-hit-more-{idx}")))
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_secondary)
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.app_handle.open_context_menu(
                                                        track.clone(),
                                                        ev.position,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(icon_box(
                                                theme.icon(WaveIcon::More),
                                                IconSize::Xs,
                                                theme.text_secondary,
                                            )),
                                    )
                                })
                        })),
                ).with_priority(10))
            });

        let cmd_palette_btn = self.render_bar_button(
            "titlebar-cmd-palette",
            theme.icon(WaveIcon::Command),
            crate::l10n::t_fmt(
                "titlebar.commands_with_mod",
                "Commands ({mod}+K)",
                &[("mod", mod_key)],
            ),
            false,
            |this, _, cx| this.app_handle.open_command_palette(cx),
            cx,
        );

        // Profile avatar & popover
        let prefs_pic = self.app_state.prefs.profile_picture_path();
        let conn = self.app_state.tube.connection();
        let avatar_src = if !prefs_pic.trim().is_empty() {
            Some(prefs_pic.clone())
        } else if !conn.photo_url.trim().is_empty() {
            Some(conn.photo_url.clone())
        } else {
            None
        };
        let display_name = self.account_name.clone().unwrap_or_default();
        let initial = display_name
            .trim()
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();

        let avatar_badge: AnyElement = if let Some(src) = avatar_src {
            artwork_tile(
                &self.artwork,
                Some(src.as_str()),
                if initial.is_empty() {
                    "Guest"
                } else {
                    initial.as_str()
                },
                26.0,
                13.0,
                theme,
                cx,
            )
        } else {
            div()
                .size(px(26.0))
                .rounded_full()
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_soft)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(if initial.is_empty() {
                    icon_box(
                        theme.icon(WaveIcon::Contact),
                        IconSize::Sm,
                        theme.text_primary,
                    )
                    .into_any_element()
                } else {
                    initial.into_any_element()
                })
                .into_any_element()
        };

        let profile_tip = if !display_name.is_empty() {
            display_name.clone()
        } else if conn.connected {
            "YouTube Music connected".to_string()
        } else {
            "Profile & Integrations".to_string()
        };

        let has_local_avatar = !prefs_pic.trim().is_empty();
        let raw_display_name = self.app_state.prefs.display_name();
        let yt_status_label = if conn.connected {
            if !conn.account_name.is_empty() {
                format!("YouTube: {}", conn.account_name)
            } else {
                "YouTube Music connected".to_string()
            }
        } else {
            "Connect YouTube Music".to_string()
        };

        let profile_cluster = div()
            .relative()
            .child(
                div()
                    .id("titlebar-profile-btn")
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(move |window, cx| Tooltip::new(profile_tip.clone()).build(window, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.profile_menu_open = !this.profile_menu_open;
                            this.app_menu_open = false;
                            this.search_focused = false;
                            cx.notify();
                        }),
                    )
                    .child(avatar_badge),
            )
            .when(self.profile_menu_open, |el| {
                let raw_name = raw_display_name.clone();
                el.child(
                    deferred(
                        div()
                            .id("titlebar-profile-popover")
                            .occlude()
                            .absolute()
                            .top(px(36.0))
                            .right_0()
                            .w(px(248.0))
                            .p(px(4.0))
                            .rounded(px(theme.radius_menu))
                            .bg(theme.glass(GlassElevation::Popover).fill)
                            .border_1()
                            .border_color(theme.glass(GlassElevation::Popover).border)
                            .shadow_md()
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(self.render_menu_row(
                                "profile-edit-name",
                                theme.icon(WaveIcon::Edit),
                                if raw_name.trim().is_empty() {
                                    "Set Display Name..."
                                } else {
                                    "Edit Display Name..."
                                },
                                None,
                                move |this, _, cx| {
                                    this.profile_menu_open = false;
                                    this.app_handle.open_modal(
                                        ModalKind::DisplayName {
                                            current_name: raw_name.clone(),
                                        },
                                        cx,
                                    );
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "profile-pick-avatar",
                                theme.icon(WaveIcon::Photo),
                                if has_local_avatar {
                                    "Change Avatar Picture..."
                                } else {
                                    "Choose Avatar Picture..."
                                },
                                None,
                                |this, _, cx| this.pick_avatar_picture(cx),
                                cx,
                            ))
                            .when(has_local_avatar, |menu| {
                                menu.child(self.render_menu_row(
                                    "profile-remove-avatar",
                                    theme.icon(WaveIcon::Trash),
                                    "Remove Avatar Picture",
                                    None,
                                    |this, _, cx| {
                                        this.profile_menu_open = false;
                                        this.app_state.prefs.set_profile_picture_path("");
                                        this.app_handle.show_toast(
                                            ToastSeverity::Info,
                                            "Removed profile picture",
                                            None,
                                            cx,
                                        );
                                        cx.notify();
                                    },
                                    cx,
                                ))
                            })
                            // .lw-menu-sep: 1px, 5px vertical margin, 10% ink.
                            .child(
                                div()
                                    .h(px(1.0))
                                    .my(px(5.0))
                                    .bg(with_alpha(theme.text_primary, 0.10)),
                            )
                            .child(self.render_menu_row(
                                "profile-yt-auth",
                                theme.icon(WaveIcon::Video),
                                &yt_status_label,
                                None,
                                |this, _, cx| {
                                    this.profile_menu_open = false;
                                    this.app_handle.navigate(Route::Auth, cx);
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .with_priority(10),
                )
            });

        // Overflow App Menu
        let app_menu_cluster = div()
            .relative()
            .child(self.render_bar_button(
                "titlebar-app-menu-btn",
                theme.icon(WaveIcon::More),
                crate::l10n::t("titlebar.menu", "Menu").to_string(),
                false,
                |this, _, cx| {
                    this.app_menu_open = !this.app_menu_open;
                    this.profile_menu_open = false;
                    this.search_focused = false;
                    cx.notify();
                },
                cx,
            ))
            .when(self.app_menu_open, |el| {
                let cmd_hint = format!("{mod_key}+K");
                el.child(
                    deferred(
                        div()
                            .id("titlebar-app-menu-popover")
                            .debug_selector(|| "titlebar-app-menu-popover".into())
                            .occlude()
                            .absolute()
                            .top(px(36.0))
                            .right_0()
                            .w(px(216.0))
                            .p(px(4.0))
                            .rounded(px(theme.radius_menu))
                            .bg(theme.glass(GlassElevation::Popover).fill)
                            .border_1()
                            .border_color(theme.glass(GlassElevation::Popover).border)
                            .shadow_md()
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(self.render_menu_row(
                                "app-menu-search",
                                self.route_glyph(Route::Search),
                                "Search",
                                Some(cmd_hint.as_str()),
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Search, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-now-playing",
                                self.route_glyph(Route::NowPlaying),
                                "Now Playing",
                                Some("F11"),
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::NowPlaying, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-eq",
                                theme.icon(WaveIcon::Eq),
                                "Equalizer",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle
                                        .toggle_right_panel(RightPanelKind::Equalizer, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-output",
                                theme.icon(WaveIcon::Speaker),
                                "Audio Output",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle
                                        .toggle_right_panel(RightPanelKind::OutputPath, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .h(px(1.0))
                                    .my(px(5.0))
                                    .bg(with_alpha(theme.text_primary, 0.10)),
                            )
                            .child(self.render_menu_row(
                                "app-menu-store",
                                self.route_glyph(Route::Store),
                                "Plugins & Themes",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Store, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-jam",
                                self.route_glyph(Route::Jam),
                                "Jam",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Jam, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-stats",
                                self.route_glyph(Route::Stats),
                                "Stats",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Stats, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .h(px(1.0))
                                    .my(px(5.0))
                                    .bg(with_alpha(theme.text_primary, 0.10)),
                            )
                            .child(self.render_menu_row(
                                "app-menu-settings",
                                self.route_glyph(Route::Settings),
                                "Settings",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Settings, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-titlebar-style",
                                theme.icon(WaveIcon::PanelLeft),
                                if modern_pref {
                                    "Use Legacy Top Bar"
                                } else {
                                    "Use Modern Top Bar"
                                },
                                Some("Restart"),
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    let next = !this
                                        .app_state
                                        .prefs
                                        .get_bool("lw_modern_titlebar")
                                        .unwrap_or(true);
                                    this.app_state.prefs.set_bool("lw_modern_titlebar", next);
                                    this.app_handle.show_toast(
                                        ToastSeverity::Info,
                                        if next {
                                            "Modern top bar enabled"
                                        } else {
                                            "Legacy top bar enabled"
                                        },
                                        Some("Restart LastWave to apply".to_string()),
                                        cx,
                                    );
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-updates",
                                self.route_glyph(Route::Updates),
                                "Check for Updates",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Updates, cx);
                                    cx.notify();
                                },
                                cx,
                            ))
                            .child(self.render_menu_row(
                                "app-menu-misc",
                                self.route_glyph(Route::Misc),
                                "Help & Shortcuts",
                                None,
                                |this, _, cx| {
                                    this.app_menu_open = false;
                                    this.app_handle.navigate(Route::Misc, cx);
                                    cx.notify();
                                },
                                cx,
                            )),
                    )
                    .with_priority(10),
                )
            });

        let right_actions = div()
            .flex()
            .items_center()
            .gap_1()
            .child(self.render_bar_button(
                "titlebar-telegram",
                theme.icon(WaveIcon::Share),
                "Telegram community".to_string(),
                false,
                |_, _, cx| cx.open_url(TELEGRAM_URL),
                cx,
            ))
            .child(self.render_bar_button(
                "titlebar-discord",
                theme.icon(WaveIcon::Globe),
                "Discord server".to_string(),
                false,
                |_, _, cx| cx.open_url(DISCORD_URL),
                cx,
            ))
            .child(div().mx(px(2.0)).child(profile_cluster))
            .child(app_menu_cluster);

        // .title-bar: height 44px, rail-translucent background and a 1px
        // divider along the bottom edge (inset shadow in the reference).
        let mut bar = div()
            .relative()
            .h(px(44.0))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .bg(theme.rail_translucent)
            .border_b_1()
            .border_color(theme.divider);

        if frameless && !controls_right && !window_buttons_hidden() {
            bar = bar.child(self.render_window_controls(window, cx));
        }

        bar = bar
            .child(nav_cluster)
            .child(search_box)
            .child(div().ml(px(4.0)).child(cmd_palette_btn))
            .child(
                // Windows handles caption dragging natively. Other platforms
                // need an explicit move request on mouse-down (including the
                // input serial required by Wayland compositors).
                div()
                    .id("titlebar-drag-spacer")
                    .when(cfg!(windows), |el| {
                        el.window_control_area(WindowControlArea::Drag)
                    })
                    .when(!cfg!(windows), |el| {
                        el.on_mouse_down(MouseButton::Left, |event, window, cx| {
                            cx.stop_propagation();
                            if window.is_fullscreen() {
                                return;
                            }
                            if event.click_count == 2 {
                                window.zoom_window();
                            } else {
                                window.start_window_move();
                            }
                        })
                    })
                    .flex_1()
                    .h_full(),
            )
            .child(right_actions);

        if frameless && controls_right && !window_buttons_hidden() {
            bar = bar.child(self.render_window_controls(window, cx));
        }

        bar.into_any_element()
    }
}

#[derive(Clone)]
enum PaletteActionKind {
    Navigate(Route),
    TogglePanel(RightPanelKind),
    TogglePlay,
    Next,
    Previous,
    ToggleShuffle,
    CycleRepeat,
    ToggleMute,
    ToggleEqDsp,
    ToggleMiniPlayer,
    ToggleFullscreen,
    PlayTrack(TrackSummary),
}

#[derive(Clone)]
struct PaletteEntry {
    id: String,
    group: &'static str,
    label: String,
    subtitle: Option<String>,
    icon: String,
    art: Option<String>,
    kind: PaletteActionKind,
}

/// Command Palette overlay (1:1 port of `src/ui/app_shell/CommandPalette.svelte`).
pub struct CommandPalette {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub is_open: bool,
    open_seq: u64,
    search_input: Entity<InputState>,
    query: String,
    selected_index: usize,
    pending_focus: bool,
    local_tracks: Vec<TrackSummary>,
    online_tracks: Vec<TrackSummary>,
    query_lru: HashMap<String, Vec<TrackSummary>>,
    query_lru_order: VecDeque<String>,
    search_seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl CommandPalette {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Jump to track, page, or command...")
        });

        let sub = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let q = this.search_input.read(cx).value().to_string();
                    this.on_query_changed(q, cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.run_selected(window, cx);
                }
                _ => {}
            },
        );

        // The search input owns Up/Down once it is focused, so intercept those
        // keystrokes before action dispatch to keep list navigation working.
        let nav_weak = cx.entity().downgrade();
        let sub_keys = cx.intercept_keystrokes(move |event, _window, cx| {
            let key = event.keystroke.key.as_str();
            if !matches!(key, "up" | "down") {
                return;
            }
            let Some(palette) = nav_weak.upgrade() else {
                return;
            };
            let handled = palette.update(cx, |this, cx| this.handle_nav_key(key, cx));
            if handled {
                cx.stop_propagation();
            }
        });

        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            is_open: false,
            open_seq: 0,
            search_input,
            query: String::new(),
            selected_index: 0,
            pending_focus: false,
            local_tracks: Vec::new(),
            online_tracks: Vec::new(),
            query_lru: HashMap::new(),
            query_lru_order: VecDeque::new(),
            search_seq: 0,
            _subscriptions: vec![sub, sub_keys],
        }
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.is_open = true;
        self.open_seq = self.open_seq.wrapping_add(1);
        self.query.clear();
        self.selected_index = 0;
        self.online_tracks.clear();
        self.pending_focus = true;
        self.refresh_local_tracks();
        cx.notify();
    }

    pub fn open_with_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(cx);
        self.pending_focus = false;
        self.search_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
            inp.focus(window, cx);
        });
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_open {
            self.is_open = false;
            self.pending_focus = false;
            cx.notify();
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.is_open {
            self.close(cx);
        } else {
            self.open(cx);
        }
    }

    pub fn toggle_with_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open {
            self.close(cx);
        } else {
            self.open_with_window(window, cx);
        }
    }

    fn refresh_local_tracks(&mut self) {
        let playlists = self.app_state.playlists.all();
        let raw_local: Vec<_> = playlists.into_iter().flat_map(|pl| pl.tracks).collect();
        let downloads = self.app_state.downloads.all();
        let merged = merge_library_tracks(&raw_local, &downloads);
        self.local_tracks = merged.iter().map(TrackSummary::from).collect();
    }

    fn on_query_changed(&mut self, q: String, cx: &mut Context<Self>) {
        self.query = q.clone();
        self.selected_index = 0;
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        let trimmed = q.trim().to_string();

        if trimmed.chars().count() < 2 {
            self.online_tracks.clear();
            cx.notify();
            return;
        }

        let cache_key = trimmed.to_lowercase();
        if let Some(cached) = self.query_lru.get(&cache_key).cloned() {
            self.query_lru_order.retain(|k| k != &cache_key);
            self.query_lru_order.push_back(cache_key);
            self.online_tracks = cached;
            cx.notify();
            return;
        }

        let tube = Arc::clone(&self.app_state.tube);
        cx.spawn(async move |this, cx| {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let still_valid = this
                .read_with(cx, |cp, _| {
                    cp.is_open && cp.search_seq == seq && cp.query.trim() == trimmed
                })
                .unwrap_or(false);
            if !still_valid {
                return;
            }

            let rows = tube.search_songs(&trimmed, 6).await.unwrap_or_default();
            let mapped: Vec<TrackSummary> = rows
                .iter()
                .map(|r| {
                    let mut s = TrackSummary::from(r);
                    s.codec = "OPUS".to_string();
                    s.bitrate_kbps = 256;
                    s
                })
                .collect();

            let _ = this.update(cx, |cp, cx| {
                if cp.is_open && cp.search_seq == seq && cp.query.trim() == trimmed {
                    cp.query_lru_order.retain(|k| k != &cache_key);
                    cp.query_lru.insert(cache_key.clone(), mapped.clone());
                    cp.query_lru_order.push_back(cache_key);
                    while cp.query_lru.len() > QUERY_LRU_CAP {
                        if let Some(oldest) = cp.query_lru_order.pop_front() {
                            cp.query_lru.remove(&oldest);
                        } else {
                            break;
                        }
                    }
                    cp.online_tracks = mapped;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn quick_actions(&self) -> Vec<(&'static str, WaveIcon, PaletteActionKind)> {
        vec![
            (
                "Go to Home",
                WaveIcon::Home,
                PaletteActionKind::Navigate(Route::Home),
            ),
            (
                "Go to Search",
                WaveIcon::Search,
                PaletteActionKind::Navigate(Route::Search),
            ),
            (
                "Go to Library",
                WaveIcon::Library,
                PaletteActionKind::Navigate(Route::Library),
            ),
            (
                "Go to Playlists",
                WaveIcon::Playlists,
                PaletteActionKind::Navigate(Route::Collections),
            ),
            (
                "Go to Podcasts",
                WaveIcon::Podcast,
                PaletteActionKind::Navigate(Route::Podcasts),
            ),
            (
                "Go to Genres",
                WaveIcon::Genres,
                PaletteActionKind::Navigate(Route::Genres),
            ),
            (
                "Go to Moods",
                WaveIcon::Sparkles,
                PaletteActionKind::Navigate(Route::Moods),
            ),
            (
                "Open Now Playing",
                WaveIcon::Play,
                PaletteActionKind::Navigate(Route::NowPlaying),
            ),
            (
                "Open Karaoke Lyrics",
                WaveIcon::Lyrics,
                PaletteActionKind::Navigate(Route::Karaoke),
            ),
            (
                "Open Queue Page",
                WaveIcon::Queue,
                PaletteActionKind::Navigate(Route::Queue),
            ),
            (
                "Open Stats",
                WaveIcon::Stats,
                PaletteActionKind::Navigate(Route::Stats),
            ),
            (
                "Open Plugins & Themes",
                WaveIcon::Store,
                PaletteActionKind::Navigate(Route::Store),
            ),
            (
                "Open Jam",
                WaveIcon::Jam,
                PaletteActionKind::Navigate(Route::Jam),
            ),
            (
                "Open Account / Auth",
                WaveIcon::Contact,
                PaletteActionKind::Navigate(Route::Auth),
            ),
            (
                "Check for Updates",
                WaveIcon::Download,
                PaletteActionKind::Navigate(Route::Updates),
            ),
            (
                "Open Help & Shortcuts",
                WaveIcon::Info,
                PaletteActionKind::Navigate(Route::Misc),
            ),
            (
                "Open Settings",
                WaveIcon::Settings,
                PaletteActionKind::Navigate(Route::Settings),
            ),
            (
                "Toggle Queue Panel",
                WaveIcon::Queue,
                PaletteActionKind::TogglePanel(RightPanelKind::Queue),
            ),
            (
                "Toggle Equalizer Panel",
                WaveIcon::Eq,
                PaletteActionKind::TogglePanel(RightPanelKind::Equalizer),
            ),
            (
                "Toggle Audio Output Panel",
                WaveIcon::Speaker,
                PaletteActionKind::TogglePanel(RightPanelKind::OutputPath),
            ),
            (
                "Toggle Play / Pause",
                WaveIcon::Play,
                PaletteActionKind::TogglePlay,
            ),
            ("Next Track", WaveIcon::Next, PaletteActionKind::Next),
            (
                "Previous Track",
                WaveIcon::Prev,
                PaletteActionKind::Previous,
            ),
            (
                "Toggle Shuffle",
                WaveIcon::Shuffle,
                PaletteActionKind::ToggleShuffle,
            ),
            (
                "Cycle Repeat Mode",
                WaveIcon::Repeat,
                PaletteActionKind::CycleRepeat,
            ),
            (
                "Toggle Mute",
                WaveIcon::VolumeMute,
                PaletteActionKind::ToggleMute,
            ),
            (
                "Toggle Equalizer DSP",
                WaveIcon::Eq,
                PaletteActionKind::ToggleEqDsp,
            ),
            (
                "Toggle Mini Player",
                WaveIcon::MiniPlayer,
                PaletteActionKind::ToggleMiniPlayer,
            ),
            (
                "Toggle Fullscreen",
                WaveIcon::Expand,
                PaletteActionKind::ToggleFullscreen,
            ),
        ]
    }

    fn build_entries(&self) -> Vec<PaletteEntry> {
        let q = self.query.trim().to_lowercase();
        let all_actions = self.quick_actions();

        let matched_actions: Vec<_> = if q.is_empty() {
            all_actions.into_iter().take(8).collect()
        } else {
            all_actions
                .into_iter()
                .filter(|(label, _, _)| label.to_lowercase().contains(&q))
                .collect()
        };

        let mut entries: Vec<PaletteEntry> = matched_actions
            .into_iter()
            .enumerate()
            .map(|(i, (label, icon, kind))| {
                let glyph = match &kind {
                    PaletteActionKind::Navigate(route) => {
                        self.theme.icon_for_key(route.key(), route.icon())
                    }
                    _ => self.theme.icon(icon),
                };
                PaletteEntry {
                    id: format!("cmd-{i}-{label}"),
                    group: "Commands",
                    label: label.to_string(),
                    subtitle: None,
                    icon: glyph,
                    art: None,
                    kind,
                }
            })
            .collect();

        let mut matched_tracks: Vec<TrackSummary> = Vec::new();
        if q.is_empty() {
            matched_tracks.extend(self.local_tracks.iter().take(4).cloned());
        } else {
            let mut seen: HashSet<String> = HashSet::new();
            for t in &self.local_tracks {
                if t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
                {
                    if seen.insert(t.queue_key()) {
                        matched_tracks.push(t.clone());
                        if matched_tracks.len() >= 8 {
                            break;
                        }
                    }
                }
            }
            for t in &self.online_tracks {
                if seen.insert(t.queue_key()) {
                    matched_tracks.push(t.clone());
                    if matched_tracks.len() >= 10 {
                        break;
                    }
                }
            }
        }

        for (i, t) in matched_tracks.into_iter().enumerate() {
            let sub = if t.codec.is_empty() {
                t.artist.clone()
            } else if t.artist.is_empty() {
                t.codec.clone()
            } else {
                format!("{} · {}", t.artist, t.codec)
            };
            entries.push(PaletteEntry {
                id: format!("trk-{i}-{}", t.id),
                group: "Tracks",
                label: t.title.clone(),
                subtitle: if sub.is_empty() { None } else { Some(sub) },
                icon: self.theme.icon(WaveIcon::Music),
                art: t.artwork_url.clone(),
                kind: PaletteActionKind::PlayTrack(t),
            });
        }

        entries
    }

    fn execute_entry(&mut self, entry: PaletteEntry, window: &mut Window, cx: &mut Context<Self>) {
        match entry.kind {
            PaletteActionKind::Navigate(route) => {
                self.app_handle.navigate(route, cx);
            }
            PaletteActionKind::TogglePanel(panel) => {
                self.app_handle.toggle_right_panel(panel, cx);
            }
            PaletteActionKind::TogglePlay => {
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move { pb.toggle().await });
            }
            PaletteActionKind::Next => {
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move { pb.next().await });
            }
            PaletteActionKind::Previous => {
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move { pb.previous().await });
            }
            PaletteActionKind::ToggleShuffle => {
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move { pb.toggle_shuffle().await });
            }
            PaletteActionKind::CycleRepeat => {
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move { pb.cycle_repeat().await });
            }
            PaletteActionKind::ToggleMute => {
                let audio = Arc::clone(&self.app_state.audio_output);
                tokio::spawn(async move { audio.toggle_mute().await });
            }
            PaletteActionKind::ToggleEqDsp => {
                self.app_state.equalizer.toggle_enabled();
                let enabled = self.app_state.equalizer.state().enabled;
                self.app_handle.show_toast(
                    ToastSeverity::Info,
                    if enabled {
                        "Equalizer enabled"
                    } else {
                        "Equalizer disabled"
                    },
                    None,
                    cx,
                );
            }
            PaletteActionKind::ToggleMiniPlayer => {
                self.app_handle.toggle_mini_player(window, cx);
            }
            PaletteActionKind::ToggleFullscreen => {
                window.toggle_fullscreen();
            }
            PaletteActionKind::PlayTrack(track) => {
                let playable = track.to_playable();
                let pb = Arc::clone(&self.app_state.playback);
                tokio::spawn(async move {
                    pb.play(playable, "command-palette", false).await;
                });
            }
        }
        self.close(cx);
    }

    fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.build_entries();
        if let Some(entry) = entries.get(self.selected_index).cloned() {
            self.execute_entry(entry, window, cx);
        }
    }

    /// Moves the palette selection for Up/Down/Home/End. Returns whether the
    /// key was consumed, so both the key-down handler and the global
    /// keystroke interceptor can share it.
    fn handle_nav_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.is_open {
            return false;
        }
        let len = self.build_entries().len();
        if len == 0 {
            return false;
        }
        match key {
            "down" => self.selected_index = (self.selected_index + 1) % len,
            "up" => self.selected_index = (self.selected_index + len - 1) % len,
            "home" => self.selected_index = 0,
            "end" => self.selected_index = len - 1,
            _ => return false,
        }
        cx.notify();
        true
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        if event.keystroke.key.as_str() == "escape" {
            cx.stop_propagation();
            self.close(cx);
            return;
        }
        if self.handle_nav_key(event.keystroke.key.as_str(), cx) {
            cx.stop_propagation();
        }
    }
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_open {
            return div().into_any_element();
        }

        if self.pending_focus {
            self.pending_focus = false;
            self.search_input.update(cx, |inp, cx| {
                inp.set_value("", window, cx);
                inp.focus(window, cx);
            });
        }

        let entries = self.build_entries();
        if !entries.is_empty() && self.selected_index >= entries.len() {
            self.selected_index = entries.len().saturating_sub(1);
        }

        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let accent = theme.accent;

        let mut list = div()
            .id("command-palette-list")
            .max_h(px(340.0))
            .min_h_0().scroll_y("scroll:app_shell/mod.rs:2304")
            .px_1p5()
            .py_1p5()
            .flex()
            .flex_col()
            .gap_0p5();

        if entries.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_6()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme.text_tertiary)
                    .child("No matching commands or tracks."),
            );
        } else {
            let mut prev_group: Option<&'static str> = None;
            for (i, entry) in entries.into_iter().enumerate() {
                if prev_group != Some(entry.group) {
                    prev_group = Some(entry.group);
                    list = list.child(
                        div()
                            .px_2p5()
                            .pt_2()
                            .pb_1()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_tertiary)
                            .child(entry.group.to_uppercase()),
                    );
                }

                let active = i == self.selected_index;
                let entry_for_click = entry.clone();
                let is_track = matches!(entry.kind, PaletteActionKind::PlayTrack(_));

                let leading: AnyElement = if is_track {
                    artwork_tile(
                        &self.artwork,
                        entry.art.as_deref(),
                        &entry.label,
                        30.0,
                        6.0,
                        theme,
                        cx,
                    )
                } else {
                    div()
                        .w(px(24.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(if active { accent } else { theme.text_tertiary })
                        .child(icon_box(
                            entry.icon,
                            IconSize::Sm,
                            if active { accent } else { theme.text_tertiary },
                        ))
                        .into_any_element()
                };

                list = list.child(
                    div()
                        .id(SharedString::from(format!("cmd-entry-{i}-{}", entry.id)))
                        .w_full()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(active, |el| el.bg(hover_bg))
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if this.selected_index != i {
                                this.selected_index = i;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.execute_entry(entry_for_click.clone(), window, cx);
                            }),
                        )
                        .child(
                            div()
                                .w(px(2.5))
                                .h(px(14.0))
                                .rounded_full()
                                .when(active, |el| el.bg(accent)),
                        )
                        .child(leading)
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_primary)
                                        .child(entry.label),
                                )
                                .when_some(entry.subtitle, |col, sub| {
                                    col.child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_tertiary)
                                            .child(sub),
                                    )
                                }),
                        ),
                );
            }
        }

        div()
            .id("command-palette-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(with_alpha(gpui::rgb(0x000000).into(), 0.56))
            .flex()
            .items_center()
            .justify_center()
            .px_4()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                div()
                    .id("command-palette-dialog")
                    .w_full()
                    .max_w(px(460.0))
                    .rounded(px(theme.radius_menu))
                    .bg(theme.surface_raised)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_xl()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(theme.border_soft)
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(icon_box_px(
                                theme.icon(WaveIcon::Search),
                                15.0,
                                theme.text_tertiary,
                            ))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextInput::new(&self.search_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false),
                                ),
                            )
                            .child(
                                div()
                                    .id("cmd-close")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_tertiary)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| this.close(cx)),
                                    )
                                    .child("ESC"),
                            ),
                    )
                    .child(list),
            )
            .with_animation(
                ("cmd-palette-open", self.open_seq as usize),
                // Off: a zero-length animation lands on its final frame at once.
                gpui::Animation::new(crate::components::motion::dur(140).unwrap_or_default())
                    .with_easing(gpui::ease_out_quint()),
                |el, t| el.opacity(t),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[gpui::test]
    fn titlebar_popover_and_command_palette_occlude_behind(cx: &mut gpui::TestAppContext) {
        struct Shell {
            title_bar: Entity<TitleBar>,
            palette: Entity<CommandPalette>,
            behind_hovered: Rc<Cell<bool>>,
            behind_clicks: Rc<Cell<usize>>,
        }

        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let behind_hovered = self.behind_hovered.clone();
                let behind_clicks = self.behind_clicks.clone();
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.title_bar.clone())
                    .child(
                        div()
                            .id("behind-shell-target")
                            .flex_1()
                            .w_full()
                            .on_hover(move |hovered, _, _| behind_hovered.set(*hovered))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                behind_clicks.set(behind_clicks.get() + 1);
                            }),
                    )
                    .child(self.palette.clone())
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let root = std::env::temp_dir().join(format!(
            "lw_shell_occlude_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let behind_hovered = Rc::new(Cell::new(false));
        let behind_clicks = Rc::new(Cell::new(0));
        let (shell, cx) = cx.add_window_view(|window, cx| {
            gpui_component::init(cx);
            let state = Arc::new(AppState::new(root.clone()));
            let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
            let title_bar = cx.new(|cx| {
                TitleBar::new(
                    AppTheme::midnight(),
                    Arc::clone(&state),
                    AppHandle::default(),
                    artwork.clone(),
                    |_, _| {},
                    |_, _| {},
                    |_, _, _| {},
                    window,
                    cx,
                )
            });
            let palette = cx.new(|cx| {
                CommandPalette::new(
                    AppTheme::midnight(),
                    state,
                    AppHandle::default(),
                    artwork,
                    window,
                    cx,
                )
            });
            let shell = cx.new(|_| Shell {
                title_bar,
                palette,
                behind_hovered: behind_hovered.clone(),
                behind_clicks: behind_clicks.clone(),
            });
            gpui_component::Root::new(shell.into(), window, cx)
        });
        let shell = shell.read_with(cx, |root, _| {
            root.view().clone().downcast::<Shell>().unwrap()
        });
        cx.simulate_resize(gpui::size(px(900.0), px(600.0)));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Open the titlebar app menu popover (216px wide, right-aligned under the bar).
        let title_bar = shell.read_with(cx, |s, _| s.title_bar.clone());
        title_bar.update(cx, |tb, cx| {
            tb.app_menu_open = true;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let under_popover = cx
            .debug_bounds("titlebar-app-menu-popover")
            .expect("app menu popover bounds");
        cx.simulate_mouse_move(under_popover.center(), None, Default::default());
        assert!(!behind_hovered.get());
        // Click inside the popover's padding edge so no menu row handles it.
        cx.simulate_click(
            under_popover.origin + gpui::point(px(2.0), px(2.0)),
            Default::default(),
        );
        assert_eq!(behind_clicks.get(), 0);

        // Open the command palette and verify its backdrop/dialog block behind it.
        title_bar.update(cx, |tb, cx| {
            tb.app_menu_open = false;
            cx.notify();
        });
        let palette = shell.read_with(cx, |s, _| s.palette.clone());
        palette.update(cx, |cp, cx| cp.open(cx));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_move(gpui::point(px(200.0), px(200.0)), None, Default::default());
        assert!(!behind_hovered.get());
        cx.simulate_click(gpui::point(px(200.0), px(200.0)), Default::default());
        assert_eq!(behind_clicks.get(), 0);
        assert!(!palette.read_with(cx, |cp, _| cp.is_open));

        let _ = std::fs::remove_dir_all(root);
    }
}

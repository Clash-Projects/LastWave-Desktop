// GUI app: without this Windows opens a console window next to it.
#![windows_subsystem = "windows"]

mod app_shell;
mod assets;
mod bridge;
mod components;
mod dock;
mod features;
mod l10n;
mod shutdown;
mod state;
mod theme;
#[cfg(feature = "ui-tour")]
mod tour;
mod tray;
mod views;

use std::path::PathBuf;
use std::sync::Arc;

use app_shell::{CommandPalette, TitleBar};
use components::{ambient::shell_backdrop, ArtworkCache, ContextMenuOverlay, ModalHost, ToastHost};
use dock::player_dock::PlayerDock;
use features::{EqualizerPanel, OutputPathSheet};
use gpui::{
    AnimationExt as _,
    div, point, prelude::*, px, size, App, Application, Bounds, Context, Entity, ExternalPaths,
    FocusHandle, KeyDownEvent, MouseButton, NavigationDirection, Pixels, Point, Window, WindowBounds, WindowOptions,
};
use gpui_component::Root;
use lastwave_core::{
    audio::taskbar_controls::format_window_title,
    plugins::ui_schema::{spawn_preset_watcher, DockPosition, NavPosition, UiThemeLayout},
    state::AppState,
    storage::local_music_library::LocalMusicLibrary,
    EventBus,
};
use state::{
    AppHandle, ContextMenuOrigin, ContextMenuState, ModalKind, PlayerUiState, RightPanelKind,
    RouteTarget, ToastSeverity, TrackSummary,
};
use theme::AppTheme;
use views::{
    auth::AuthView,
    collections::CollectionsView,
    genres::GenresView,
    home::HomeView,
    jam::JamView,
    karaoke::KaraokeView,
    library::LibraryView,
    mini_player::MiniPlayerView,
    misc::MiscView,
    moods::MoodsView,
    navigation::{NavRail, Route},
    now_playing::NowPlayingView,
    podcasts::PodcastsView,
    queue::QueueView,
    search::SearchView,
    settings::SettingsView,
    stats::StatsView,
    store::StoreView,
    updates::UpdatesView,
};

pub struct LastWaveApp {
    pub focus_handle: FocusHandle,
    pub app_state: Arc<AppState>,
    pub event_bus: EventBus,
    pub theme: AppTheme,
    pub route: Route,
    /// Last route pushed into `NavRail.active`; guards against re-entrant updates
    /// when navigation originates from a NavRail click (the rail is mid-update).
    pub nav_active: Route,
    /// Window bounds saved when entering mini-player mode, restored on exit.
    pub restore_bounds: Option<Bounds<Pixels>>,
    pub route_target: RouteTarget,
    pub history: Vec<(Route, RouteTarget)>,
    pub history_index: usize,
    swipe: components::swipe::SwipeNavigator,
    pub right_panel: RightPanelKind,
    pub mini_player_mode: bool,
    pub player_state: PlayerUiState,
    pub pending_window_title: Option<String>,
    pub artwork_cache: Entity<ArtworkCache>,
    pub toast_host: Entity<ToastHost>,
    pub modal_host: Entity<ModalHost>,
    pub context_menu: Entity<ContextMenuOverlay>,
    pub command_palette: Entity<CommandPalette>,
    pub title_bar: Entity<TitleBar>,
    pub nav_rail: Entity<NavRail>,
    pub player_dock: Entity<PlayerDock>,
    pub home_view: Entity<HomeView>,
    pub search_view: Entity<SearchView>,
    pub library_view: Entity<LibraryView>,
    pub collections_view: Entity<CollectionsView>,
    pub genres_view: Entity<GenresView>,
    pub moods_view: Entity<MoodsView>,
    pub podcasts_view: Entity<PodcastsView>,
    pub now_playing_view: Entity<NowPlayingView>,
    pub karaoke_view: Entity<KaraokeView>,
    pub queue_view: Entity<QueueView>,
    pub jam_view: Entity<JamView>,
    pub stats_view: Entity<StatsView>,
    pub store_view: Entity<StoreView>,
    pub auth_view: Entity<AuthView>,
    pub updates_view: Entity<UpdatesView>,
    pub misc_view: Entity<MiscView>,
    pub mini_player_view: Entity<MiniPlayerView>,
    pub settings_view: Entity<SettingsView>,
    pub equalizer_panel: Entity<EqualizerPanel>,
    pub output_path_panel: Entity<OutputPathSheet>,
    /// Kept alive for the lifetime of the app so the tray icon stays visible.
    _tray: Option<tray_icon::TrayIcon>,
}

impl LastWaveApp {
    pub fn new(
        app_state: Arc<AppState>,
        initial_theme: AppTheme,
        startup_theme_error: Option<String>,
        theme_watch_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let event_bus = app_state.event_bus.clone();
        bridge::attach_core_listeners(&app_state);
        bridge::spawn_event_bridge(event_bus.clone(), cx);
        spawn_preset_watcher(theme_watch_path, event_bus.clone());

        // The reference stylesheet roots typography at 13px (html { font-size: 13px }),
        // so every rem-based size resolves from the same base here.
        window.set_rem_size(px(initial_theme.font_size_base));

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        // Re-render the shell when the window is resized, maximized or enters
        // full screen: immersive Now Playing hides the title bar and rail.
        cx.observe_window_bounds(window, |_, _, cx| cx.notify())
            .detach();

        // Persist the last window state (maximized/fullscreen/windowed and the
        // restore bounds) so the next launch reopens exactly where the user left
        // off. Registered before any early-return path can skip it.
        let state_for_close = Arc::clone(&app_state);
        let app_for_close = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            prepare_window_close(&state_for_close, Some(&app_for_close), window, cx)
        });

        let initial_snap = app_state.playback.snapshot();
        window.set_window_title(&format_window_title(&initial_snap));
        let player_state = PlayerUiState::from_snapshot(&initial_snap);

        let app_handle = AppHandle::new(cx.entity().downgrade());
        let http = app_state.http.clone();
        let support_dir = app_state.app_support_dir.clone();
        let artwork_cache = cx.new(|_| ArtworkCache::new(http, support_dir));
        cx.observe(&artwork_cache, |_, _, cx| cx.notify()).detach();

        let toast_host = cx.new(|cx| ToastHost::new(initial_theme.clone(), app_handle.clone(), cx));
        if let Some(err) = startup_theme_error {
            let _ = toast_host.update(cx, |th, cx| {
                th.push_toast(
                    ToastSeverity::Error,
                    "Theme JSON error".to_string(),
                    Some(err),
                    cx,
                );
            });
        }
        if let Some(pb_err) = initial_snap.error.clone() {
            let _ = toast_host.update(cx, |th, cx| {
                th.set_playback_error(Some(pb_err), cx);
            });
        }

        let modal_host = cx.new(|cx| {
            ModalHost::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let context_menu = cx.new(|cx| {
            ContextMenuOverlay::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                cx,
            )
        });
        let command_palette = cx.new(|cx| {
            CommandPalette::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });

        let nav_handle = cx.entity().downgrade();
        let nav_rail = cx.new(|_| {
            NavRail::new(
                Route::Home,
                initial_theme.clone(),
                move |route, _window, cx| {
                    if let Some(app) = nav_handle.upgrade() {
                        let _ = app.update(cx, |this, cx| {
                            // NavRail already set its own active route before invoking
                            // this callback; record it so sync_nav_state does not
                            // re-enter the rail while it is being updated.
                            this.nav_active = route;
                            this.navigate_to(route, cx);
                        });
                    }
                },
            )
        });

        let tb_handle_back = cx.entity().downgrade();
        let tb_handle_fwd = cx.entity().downgrade();
        let tb_handle_search = cx.entity().downgrade();
        let title_bar = cx.new(|cx| {
            TitleBar::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                move |_window, cx| {
                    if let Some(app) = tb_handle_back.upgrade() {
                        let _ = app.update(cx, |this, cx| this.go_back(cx));
                    }
                },
                move |_window, cx| {
                    if let Some(app) = tb_handle_fwd.upgrade() {
                        let _ = app.update(cx, |this, cx| this.go_forward(cx));
                    }
                },
                move |q, _window, cx| {
                    let query = q.to_string();
                    if let Some(app) = tb_handle_search.upgrade() {
                        let _ = app.update(cx, |this, cx| this.open_search(query, cx));
                    }
                },
                window,
                cx,
            )
        });

        let player_dock = cx.new(|cx| {
            PlayerDock::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let home_view = cx.new(|cx| {
            HomeView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let search_view = cx.new(|cx| {
            SearchView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let library_view = cx.new(|cx| {
            LibraryView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let collections_view = cx.new(|cx| {
            CollectionsView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let genres_view = cx.new(|cx| {
            GenresView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let moods_view = cx.new(|cx| {
            MoodsView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let podcasts_view = cx.new(|cx| {
            PodcastsView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let now_playing_view = cx.new(|cx| {
            NowPlayingView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let karaoke_view = cx.new(|cx| {
            KaraokeView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let queue_view = cx.new(|cx| {
            QueueView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let jam_view = cx.new(|cx| {
            JamView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let stats_view = cx.new(|cx| {
            StatsView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let store_view = cx.new(|cx| {
            StoreView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let auth_view = cx.new(|cx| {
            AuthView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let updates_view = cx.new(|cx| {
            UpdatesView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let misc_view = cx.new(|cx| {
            MiscView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let mini_player_view = cx.new(|cx| {
            MiniPlayerView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let settings_view = cx.new(|cx| {
            SettingsView::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let equalizer_panel = cx.new(|cx| {
            EqualizerPanel::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle.clone(),
                artwork_cache.clone(),
                window,
                cx,
            )
        });
        let output_path_panel = cx.new(|cx| {
            OutputPathSheet::new(
                initial_theme.clone(),
                Arc::clone(&app_state),
                app_handle,
                artwork_cache.clone(),
                window,
                cx,
            )
        });

        // Tray icon (Show / Quit). Harmless `None` on platforms without one.
        let tray = tray::install(window, Arc::clone(&app_state), cx);

        Self {
            focus_handle,
            app_state,
            event_bus,
            theme: initial_theme,
            route: Route::Home,
            nav_active: Route::Home,
            restore_bounds: None,
            route_target: RouteTarget::None,
            history: vec![(Route::Home, RouteTarget::None)],
            history_index: 0,
            swipe: Default::default(),
            right_panel: RightPanelKind::None,
            mini_player_mode: false,
            player_state,
            pending_window_title: None,
            artwork_cache,
            toast_host,
            modal_host,
            context_menu,
            command_palette,
            title_bar,
            nav_rail,
            player_dock,
            home_view,
            search_view,
            library_view,
            collections_view,
            genres_view,
            moods_view,
            podcasts_view,
            now_playing_view,
            karaoke_view,
            queue_view,
            jam_view,
            stats_view,
            store_view,
            auth_view,
            updates_view,
            misc_view,
            mini_player_view,
            settings_view,
            equalizer_panel,
            output_path_panel,
            _tray: tray,
        }
    }

    pub fn propagate_theme(&mut self, theme: AppTheme, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        theme.sync_gpui_component_theme(cx);

        // Deferred: propagate_theme can run from inside a TitleBar listener
        // (rail toggle, theme chips), and updating an entity while it is
        // already being updated panics in GPUI's entity map.
        let title_bar = self.title_bar.clone();
        let tb_theme = theme.clone();
        cx.defer(move |cx| {
            let _ = title_bar.update(cx, |v, cx| {
                v.theme = tb_theme;
                cx.notify();
            });
        });
        let _ = self.nav_rail.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.player_dock.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.home_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.search_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.library_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.collections_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.genres_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.moods_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.podcasts_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.now_playing_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.karaoke_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.queue_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.jam_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.stats_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.store_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.auth_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.updates_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.misc_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.mini_player_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.settings_view.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.equalizer_panel.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.output_path_panel.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.command_palette.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.toast_host.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.modal_host.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });
        let _ = self.context_menu.update(cx, |v, cx| {
            v.theme = theme.clone();
            cx.notify();
        });

        cx.notify();
    }

    pub fn navigate_to(&mut self, route: Route, cx: &mut Context<Self>) {
        self.open_route_target(route, RouteTarget::None, cx);
    }

    pub fn open_route_target(&mut self, route: Route, target: RouteTarget, cx: &mut Context<Self>) {
        if self.route == route && self.route_target == target {
            return;
        }
        self.history.truncate(self.history_index + 1);
        self.history.push((route, target.clone()));
        self.history_index = self.history.len().saturating_sub(1);
        self.route = route;
        self.route_target = target.clone();
        self.apply_route_target(route, target, cx);
        self.sync_nav_state(cx);
        cx.notify();
    }

    pub fn open_search(&mut self, query: String, cx: &mut Context<Self>) {
        let trimmed = query.trim().to_string();
        let target = if trimmed.is_empty() {
            RouteTarget::None
        } else {
            RouteTarget::SearchQuery(trimmed)
        };
        self.open_route_target(Route::Search, target, cx);
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.history_index > 0 {
            self.history_index -= 1;
            if let Some((route, target)) = self.history.get(self.history_index).cloned() {
                self.route = route;
                self.route_target = target.clone();
                self.apply_route_target(route, target, cx);
                self.sync_nav_state(cx);
                cx.notify();
            }
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.history_index + 1 < self.history.len() {
            self.history_index += 1;
            if let Some((route, target)) = self.history.get(self.history_index).cloned() {
                self.route = route;
                self.route_target = target.clone();
                self.apply_route_target(route, target, cx);
                self.sync_nav_state(cx);
                cx.notify();
            }
        }
    }

    fn apply_route_target(&mut self, route: Route, target: RouteTarget, cx: &mut Context<Self>) {
        if route != Route::NowPlaying {
            let _ = self.now_playing_view.update(cx, |v, cx| v.on_hidden(cx));
        }
        let _ = self
            .jam_view
            .update(cx, |v, cx| v.set_visible(route == Route::Jam, cx));
        // Hydrate a tab's data the first time it is actually opened instead of
        // paying for every tab at startup.
        match route {
            Route::Library => {
                let _ = self.library_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            Route::Podcasts => {
                let _ = self.podcasts_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            Route::Stats => {
                let _ = self.stats_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            Route::Store => {
                let _ = self.store_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            Route::Collections => {
                let _ = self.collections_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            Route::Search => {
                let _ = self.search_view.update(cx, |v, cx| v.ensure_loaded(cx));
            }
            _ => {}
        }
        match (route, target) {
            (Route::Collections, t) => {
                let _ = self
                    .collections_view
                    .update(cx, |v, cx| v.open_target(t, cx));
            }
            (Route::Moods, t) => {
                let _ = self.moods_view.update(cx, |v, cx| v.open_target(t, cx));
            }
            (Route::Genres, t) => {
                let _ = self.genres_view.update(cx, |v, cx| v.open_target(t, cx));
            }
            (Route::Search, RouteTarget::SearchQuery(q)) => {
                let q_tb = q.clone();
                // Deferred: search submission runs inside the TitleBar.
                let title_bar = self.title_bar.clone();
                cx.defer(move |cx| {
                    let _ = title_bar.update(cx, |tb, cx| {
                        tb.set_search_query_deferred(q_tb, cx);
                    });
                });
                let _ = self.search_view.update(cx, |v, cx| {
                    v.query = q;
                    cx.notify();
                });
            }
            (Route::Search, RouteTarget::None) => {
                let title_bar = self.title_bar.clone();
                cx.defer(move |cx| {
                    let _ = title_bar.update(cx, |tb, cx| {
                        tb.set_search_query_deferred(String::new(), cx);
                    });
                });
            }
            _ => {}
        }
    }

    fn sync_nav_state(&mut self, cx: &mut Context<Self>) {
        let can_back = self.history_index > 0;
        let can_fwd = self.history_index + 1 < self.history.len();
        // Deferred: navigation can originate from a TitleBar button listener.
        let title_bar = self.title_bar.clone();
        cx.defer(move |cx| {
            let _ = title_bar.update(cx, |tb, cx| {
                tb.can_go_back = can_back;
                tb.can_go_forward = can_fwd;
                cx.notify();
            });
        });
        let route = self.route;
        if self.nav_active != route {
            self.nav_active = route;
            let _ = self.nav_rail.update(cx, |nr, cx| {
                nr.active = route;
                cx.notify();
            });
        }
    }

    pub fn toggle_right_panel(&mut self, panel: RightPanelKind, cx: &mut Context<Self>) {
        self.right_panel = if self.right_panel == panel {
            RightPanelKind::None
        } else {
            panel
        };
        cx.notify();
    }

    pub fn toggle_mini_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mini_player_mode = !self.mini_player_mode;
        let _ = self.now_playing_view.update(cx, |v, cx| v.on_hidden(cx));
        if self.mini_player_mode {
            // Match the reference mini-player window for the active style.
            let (w, h) = crate::views::mini_player::mini_player_bounds(
                self.app_state.prefs.mini_player_style().as_str(),
            );
            self.restore_bounds = Some(window.bounds());
            window.resize(size(px(w), px(h)));
        } else {
            let restore = self
                .restore_bounds
                .take()
                .map(|bounds| bounds.size)
                .unwrap_or_else(|| size(px(1280.0), px(800.0)));
            window.resize(restore);
        }
        cx.notify();
    }

    /// Imports files dropped onto the window into the local library.
    pub fn import_dropped_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return;
        }
        let app_state = Arc::clone(&self.app_state);
        let toast_host = self.toast_host.clone();
        let home_view = self.home_view.clone();
        let collections_view = self.collections_view.clone();
        cx.spawn(async move |_this, cx| {
            let count = cx
                .background_executor()
                .spawn(async move {
                    let library =
                        LocalMusicLibrary::new(&app_state.db, app_state.app_support_dir.clone());
                    library.add_files(&files, &app_state.playlists, |_| {})
                })
                .await;
            let _ = toast_host.update(cx, |th, cx| {
                th.push_toast(
                    ToastSeverity::Success,
                    format!("Imported {count} local songs"),
                    Some("Library → Local songs".to_string()),
                    cx,
                );
            });
            let _ = home_view.update(cx, |v, cx| v.refresh(cx));
            let _ = collections_view.update(cx, |_v, cx| cx.notify());
        })
        .detach();
    }

    pub fn toggle_nav_collapsed(&mut self, cx: &mut Context<Self>) {
        let mut next = self.theme.schema.clone();
        next.layout.nav_collapsed = !next.layout.nav_collapsed;
        let next = AppTheme::from_schema_with_prefs(next, &self.app_state.prefs);
        self.propagate_theme(next, cx);
    }

    pub fn open_context_menu(
        &mut self,
        track: TrackSummary,
        position: Point<Pixels>,
        origin: ContextMenuOrigin,
        cx: &mut Context<Self>,
    ) {
        let _ = self.context_menu.update(cx, |menu, cx| {
            menu.open(
                ContextMenuState {
                    track,
                    position,
                    origin,
                },
                cx,
            );
        });
    }

    pub fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        let _ = self.context_menu.update(cx, |menu, cx| menu.close(cx));
    }

    pub fn push_toast(
        &mut self,
        severity: ToastSeverity,
        title: String,
        subtitle: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let _ = self.toast_host.update(cx, |th, cx| {
            th.push_toast(severity, title, subtitle, cx);
        });
    }

    pub fn open_modal(&mut self, modal: ModalKind, cx: &mut Context<Self>) {
        let _ = self.modal_host.update(cx, |mh, cx| mh.open(modal, cx));
    }

    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        let _ = self.modal_host.update(cx, |mh, cx| mh.close(cx));
    }

    pub fn open_command_palette(&mut self, cx: &mut Context<Self>) {
        let _ = self.command_palette.update(cx, |cp, cx| cp.toggle(cx));
    }

    pub fn dismiss_playback_error(&mut self, cx: &mut Context<Self>) {
        let _ = self
            .toast_host
            .update(cx, |th, cx| th.dismiss_playback_error(cx));
    }

    fn is_typing_focused(&self, window: &Window, cx: &App) -> bool {
        let in_input_context = window.context_stack().iter().any(|ctx| {
            ctx.contains("Input") || ctx.contains("NumberInput") || ctx.contains("SearchPanel")
        });
        in_input_context || self.title_bar.read(cx).is_search_focused(window, cx)
    }

    /// True while anything GPUI draws could sit above a native child window.
    pub fn overlay_open(&self, cx: &App) -> bool {
        self.has_blocking_modal(cx)
            || self.title_bar.read(cx).has_open_popover()
            || self.right_panel != RightPanelKind::None
    }

    fn has_blocking_modal(&self, cx: &App) -> bool {
        self.modal_host.read(cx).active_modal.is_some()
            || self.command_palette.read(cx).is_open
            || self.context_menu.read(cx).state.is_some()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();

        // Ctrl+Alt+P/N/B transport works even while typing in inputs.
        if mods.control && mods.alt && !mods.platform {
            if event.is_held {
                return;
            }
            match key {
                "p" | "P" => {
                    cx.stop_propagation();
                    let pb = Arc::clone(&self.app_state.playback);
                    tokio::spawn(async move { pb.toggle().await });
                    return;
                }
                "n" | "N" => {
                    cx.stop_propagation();
                    let pb = Arc::clone(&self.app_state.playback);
                    tokio::spawn(async move { pb.next().await });
                    return;
                }
                "b" | "B" => {
                    cx.stop_propagation();
                    let pb = Arc::clone(&self.app_state.playback);
                    tokio::spawn(async move { pb.previous().await });
                    return;
                }
                _ => {}
            }
        }

        if matches!(key, "up" | "down" | "enter") {
            let handled = self
                .context_menu
                .update(cx, |menu, cx| menu.handle_key(key, window, cx));
            if handled {
                cx.stop_propagation();
                return;
            }
        }

        let is_typing = self.is_typing_focused(window, cx);
        let has_modal = self.has_blocking_modal(cx);

        // Ctrl/Cmd shortcuts
        if mods.secondary() && !mods.alt {
            if !mods.shift && (key == "k" || key == "K") {
                cx.stop_propagation();
                let was_open = self.command_palette.read(cx).is_open;
                let _ = self
                    .command_palette
                    .update(cx, |cp, cx| cp.toggle_with_window(window, cx));
                if was_open {
                    window.focus(&self.focus_handle);
                }
                return;
            }
            if !mods.shift && (key == "f" || key == "F") {
                cx.stop_propagation();
                let _ = self
                    .title_bar
                    .update(cx, |tb, cx| tb.focus_search(window, cx));
                return;
            }
            if !mods.shift
                && !is_typing
                && !has_modal
                && !event.is_held
                && (key == "left" || key == "right")
            {
                cx.stop_propagation();
                let pb = Arc::clone(&self.app_state.playback);
                if key == "right" {
                    tokio::spawn(async move { pb.next().await });
                } else {
                    tokio::spawn(async move { pb.previous().await });
                }
                return;
            }
        }

        if key == "escape" && !mods.control && !mods.alt && !mods.platform {
            if event.is_held {
                return;
            }
            if self.context_menu.read(cx).state.is_some() {
                cx.stop_propagation();
                self.close_context_menu(cx);
                return;
            }
            if self.modal_host.read(cx).active_modal.is_some() {
                cx.stop_propagation();
                self.close_modal(cx);
                window.focus(&self.focus_handle);
                return;
            }
            if self.command_palette.read(cx).is_open {
                cx.stop_propagation();
                let _ = self.command_palette.update(cx, |cp, cx| cp.close(cx));
                window.focus(&self.focus_handle);
                return;
            }
            let closed_tb = self.title_bar.update(cx, |tb, cx| tb.close_popovers(cx));
            if closed_tb {
                cx.stop_propagation();
                window.focus(&self.focus_handle);
                return;
            }
            if self.right_panel != RightPanelKind::None {
                cx.stop_propagation();
                self.right_panel = RightPanelKind::None;
                cx.notify();
                return;
            }
            if window.is_fullscreen() {
                cx.stop_propagation();
                window.toggle_fullscreen();
                let _ = self
                    .now_playing_view
                    .update(cx, |v, cx| v.on_fullscreen_changed(cx));
                return;
            }
            if self.route == Route::NowPlaying {
                cx.stop_propagation();
                self.go_back(cx);
                return;
            }
            return;
        }

        if key == "f11" && !mods.control && !mods.alt && !mods.platform {
            if event.is_held {
                return;
            }
            cx.stop_propagation();
            if self.route != Route::NowPlaying {
                self.navigate_to(Route::NowPlaying, cx);
                if !window.is_fullscreen() {
                    window.toggle_fullscreen();
                }
            } else {
                window.toggle_fullscreen();
            }
            let _ = self
                .now_playing_view
                .update(cx, |v, cx| v.on_fullscreen_changed(cx));
            return;
        }

        if is_typing || has_modal {
            return;
        }

        if mods.alt && !mods.control && !mods.platform && !mods.shift {
            match key {
                "left" => {
                    cx.stop_propagation();
                    self.go_back(cx);
                    return;
                }
                "right" => {
                    cx.stop_propagation();
                    self.go_forward(cx);
                    return;
                }
                _ => {}
            }
        }

        if mods.control || mods.alt || mods.platform {
            return;
        }

        match key {
            "space" => {
                if self.player_state.current_track.is_some() && !event.is_held {
                    cx.stop_propagation();
                    let pb = Arc::clone(&self.app_state.playback);
                    tokio::spawn(async move { pb.toggle().await });
                }
            }
            "left" | "right" => {
                if self.player_state.current_track.is_some() {
                    cx.stop_propagation();
                    let step_ms: i64 = if mods.shift { 15_000 } else { 5_000 };
                    let delta_ms = if key == "right" { step_ms } else { -step_ms };
                    let pb = Arc::clone(&self.app_state.playback);
                    let snap = pb.snapshot();
                    let dur_ms = snap.duration_ms as i64;
                    let target_ms = (snap.position_ms as i64 + delta_ms)
                        .clamp(0, if dur_ms > 0 { dur_ms } else { i64::MAX })
                        as u64;
                    tokio::spawn(async move {
                        pb.seek(std::time::Duration::from_millis(target_ms)).await;
                    });
                }
            }
            "m" | "M" if !mods.shift && !event.is_held => {
                cx.stop_propagation();
                let audio = Arc::clone(&self.app_state.audio_output);
                tokio::spawn(async move { audio.toggle_mute().await });
            }
            "q" | "Q" if !mods.shift && !event.is_held => {
                cx.stop_propagation();
                self.toggle_right_panel(RightPanelKind::Queue, cx);
            }
            "l" | "L" if !mods.shift && !event.is_held => {
                cx.stop_propagation();
                if self.route == Route::Karaoke {
                    self.go_back(cx);
                } else {
                    self.navigate_to(Route::Karaoke, cx);
                }
            }
            _ => {}
        }
    }

    /// The page view for the current route.
    pub(crate) fn active_page(&self) -> gpui::AnyView {
        match self.route {
            Route::Home => self.home_view.clone().into(),
            Route::Search => self.search_view.clone().into(),
            Route::Library => self.library_view.clone().into(),
            Route::Collections => self.collections_view.clone().into(),
            Route::Genres => self.genres_view.clone().into(),
            Route::Moods => self.moods_view.clone().into(),
            Route::Podcasts => self.podcasts_view.clone().into(),
            Route::NowPlaying => self.now_playing_view.clone().into(),
            Route::Karaoke => self.karaoke_view.clone().into(),
            Route::Queue => self.queue_view.clone().into(),
            Route::Jam => self.jam_view.clone().into(),
            Route::Stats => self.stats_view.clone().into(),
            Route::Store => self.store_view.clone().into(),
            Route::Auth => self.auth_view.clone().into(),
            Route::Updates => self.updates_view.clone().into(),
            Route::Misc => self.misc_view.clone().into(),
            Route::Settings => self.settings_view.clone().into(),
        }
    }

    /// Baked frosted backdrop: the current cover decoded at 40px and blurred
    /// once per track, upscaled behind the translucent chrome.
    fn glass_backdrop_layer(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.theme.glass_backdrop {
            return None;
        }
        // Reference GlassStage: hidden on Now Playing (it has its own stage).
        if self.route == Route::NowPlaying {
            return None;
        }
        let light = self.theme.is_light();
        let fill = || div().absolute().top_0().left_0().right_0().bottom_0();
        let url = self
            .player_state
            .current_track
            .as_ref()
            .and_then(|t| t.artwork_url.clone())
            .filter(|u| !u.trim().is_empty());
        let image = url.and_then(|url| {
            self.artwork_cache.update(cx, |c, cx| {
                c.get_or_load(&url, components::artwork::BACKDROP_EDGE, cx)
            })
        });
        let veil = self.theme.bg_base;
        let mut stage = fill().overflow_hidden().bg(veil);
        stage = match image {
            // Cover (pre-blurred at decode), then the theme veil at the
            // reference tint: 0.22 dark (midnight flavor), 0.74 light.
            Some(image) => stage
                .child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover))
                // GlassStage dims the cover with brightness(glassDim * flavor):
                // ~0.57 for the default palette. GPUI can't filter an image, so
                // the same darkening is a flat black layer.
                .when(!light, |el| el.child(fill().bg(gpui::rgba(0x0000006e))))
                .child(fill().bg(theme::with_alpha(veil, if light { 0.74 } else { 0.22 }))),
            // No cover yet: accent glow fading into the veil.
            None => stage.child(fill().bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(theme::with_alpha(self.theme.accent, 0.28), 0.0),
                gpui::linear_color_stop(theme::with_alpha(veil, 0.0), 1.0),
            ))),
        };
        if !light {
            // Dock shade: darken 6% at the top to 40% at the bottom.
            stage = stage.child(fill().bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(gpui::rgba(0x0000000f), 0.0),
                gpui::linear_color_stop(gpui::rgba(0x00000066), 1.0),
            )));
        }
        // GlassStage's sheen: a white diagonal highlight, 3% on dark and 35%
        // on light, gone 60% along the diagonal.
        let sheen = if light { 0.35 } else { 0.03 };
        let sheen_color = theme::with_alpha(gpui::rgb(0xffffff).into(), sheen);
        stage = stage.child(fill().bg(gpui::linear_gradient(
            135.0,
            gpui::linear_color_stop(sheen_color, 0.0),
            gpui::linear_color_stop(theme::with_alpha(sheen_color, 0.0), 0.6),
        )));
        // Fine grain to break 8-bit banding (GlassStage's .dither at 3.5%).
        let noise = self
            .artwork_cache
            .update(cx, |cache, _| cache.noise_texture());
        stage = stage.child(
            crate::components::painter::tiled_image(noise, 128.0).opacity(0.035),
        );
        Some(stage.into_any_element())
    }

    /// Ambient wash element for the current Appearance prefs, or `None`
    /// when it is off / in Performance Mode.
    fn ambient_layer(&self) -> Option<gpui::AnyElement> {
        // The glass stage replaces the wash (as in the reference); stacking both
        // left two corners untinted and a second dark band over the bottom.
        if self.theme.glass_backdrop {
            return None;
        }
        let intensity = AppTheme::ambient_intensity(&self.app_state.prefs);
        (intensity > 0.0).then(|| shell_backdrop(&self.theme, intensity))
    }
}

/// Paints `color` everywhere except `hole` (window coordinates; the root sits
/// at the window origin).
fn hole_frame(hole: gpui::Bounds<Pixels>, color: gpui::Rgba) -> gpui::AnyElement {
    let band = || div().absolute().bg(color);
    div()
        .absolute()
        .inset_0()
        .child(band().top_0().left_0().right_0().h(hole.top()))
        .child(band().top(hole.bottom()).left_0().right_0().bottom_0())
        .child(band().top(hole.top()).h(hole.size.height).left_0().w(hole.left()))
        .child(band().top(hole.top()).h(hole.size.height).left(hole.right()).right_0())
        .into_any_element()
}

impl Render for LastWaveApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(title) = self.pending_window_title.take() {
            window.set_window_title(&title);
        }

        if self.mini_player_mode {
            self.player_dock.update(cx, |dock, cx| dock.set_progress_visible(false, cx));
            return div()
                .id("lastwave-mini-root")
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key_down))
                .relative()
                .size_full()
                .bg(self.theme.bg_base)
                .text_color(self.theme.text_primary)
                .font_family(self.theme.font_family.clone())
                .line_height(gpui::DefiniteLength::Fraction(
                    self.theme.line_height / self.theme.font_size_base,
                ))
                .on_drop({
                    let app_handle = AppHandle::new(cx.entity().downgrade());
                    move |paths: &ExternalPaths, _window, cx| {
                        app_handle.import_files(paths.paths().to_vec(), cx);
                    }
                })
                .when_some(self.glass_backdrop_layer(cx), |el, layer| el.child(layer))
                .when_some(self.ambient_layer(), |el, ambient| el.child(ambient))
                .child(self.mini_player_view.clone())
                .child(self.toast_host.clone())
                .child(self.modal_host.clone())
                .child(self.command_palette.clone())
                .child(self.context_menu.clone())
                .into_any_element();
        }

        // Cached views: a notify from one view (dock seek tick, lyric frame,
        // hover fade) re-renders only that view, not every view in the window.
        let page_style = || gpui::StyleRefinement::default().size_full();
        let active_view = self.active_page().cached(page_style()).into_any_element();

        // Reference panel widths: Equalizer 390, Queue/Output 360.
        let drawer_w = if self.right_panel == RightPanelKind::Equalizer {
            390.0
        } else {
            360.0
        };
        let right_drawer = match self.right_panel {
            RightPanelKind::None => None,
            RightPanelKind::Queue => Some(gpui::AnyView::from(self.queue_view.clone()).cached(page_style()).into_any_element()),
            RightPanelKind::Equalizer => {
                Some(gpui::AnyView::from(self.equalizer_panel.clone()).cached(page_style()).into_any_element())
            }
            RightPanelKind::OutputPath => Some(
                gpui::AnyView::from(self.output_path_panel.clone()).cached(page_style()).into_any_element(),
            ),
        };

        let center_pane = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .overflow_hidden()
            .child({
                let page = div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .overflow_hidden()
                    .child(active_view);
                let reduce_motion = self
                    .app_state
                    .prefs
                    .get_bool("lw_performance_mode")
                    .unwrap_or(false);
                let page = if let (false, Some(d)) =
                    (reduce_motion, crate::components::motion::dur(180))
                {
                    // One-shot fade + 8px rise per route; the id changes with the
                    // route so each switch restarts it, and a finished animation
                    // requests no further frames.
                    page.with_animation(
                        ("route-enter", self.route as usize),
                        gpui::Animation::new(d).with_easing(gpui::ease_out_quint()),
                        |el, t| el.opacity(t).top(px(8.0 * (1.0 - t))),
                    )
                    .into_any_element()
                } else {
                    page.into_any_element()
                };
                div().flex_1().min_w_0().overflow_hidden().child(page)
            })
            .when_some(right_drawer, |el, panel_view| {
                let on_mouse_down = cx.listener(|this, _, _, cx| {
                    let _ = this.title_bar.update(cx, |tb, cx| {
                        tb.close_popovers(cx);
                    });
                });
                el.child(render_right_drawer_shell(
                    &self.theme,
                    drawer_w,
                    panel_view,
                    on_mouse_down,
                ))
            });

        let layout = &self.theme.schema.layout;
        // Immersive Now Playing: fullscreen on the player hides the shell
        // chrome (title bar and rail), like the reference immersive mode.
        let immersive = self.route == Route::NowPlaying && window.is_fullscreen();
        self.player_dock.update(cx, |dock, cx| dock.set_progress_visible(!immersive, cx));
        let rail_w = if layout.nav_collapsed { 60.0 } else { layout.nav_width.max(60.0) };
        let side_rail = || {
            gpui::AnyView::from(self.nav_rail.clone())
                .cached(gpui::StyleRefinement::default().w(px(rail_w)).h_full().flex_shrink_0())
        };
        let body = match layout.nav_position {
            NavPosition::Left => div()
                .flex_1()
                .min_h_0()
                .flex()
                .overflow_hidden()
                .when(!immersive, |el| el.child(side_rail()))
                .child(center_pane),
            NavPosition::Right => div()
                .flex_1()
                .min_h_0()
                .flex()
                .overflow_hidden()
                .child(center_pane)
                .when(!immersive, |el| el.child(side_rail())),
            NavPosition::Top => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .when(!immersive, |el| el.child(self.nav_rail.clone()))
                .child(center_pane),
            NavPosition::Hidden => div()
                .flex_1()
                .min_h_0()
                .flex()
                .overflow_hidden()
                .child(center_pane),
        };

        // Now Playing's video plays in a child window under GPUI's surface;
        // the root leaves its rect unpainted so it shows through.
        let video_hole = if self.route == Route::NowPlaying {
            self.now_playing_view.read(cx).video_hole()
        } else {
            None
        };
        let mut root = div()
            .id("lastwave-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            )
            .on_scroll_wheel(cx.listener(|this, ev, _, cx| {
                match this.swipe.feed(ev, std::time::Instant::now()) {
                    Some(components::swipe::Swipe::Back) => this.go_back(cx),
                    Some(components::swipe::Swipe::Forward) => this.go_forward(cx),
                    None => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let _ = this.title_bar.update(cx, |tb, cx| {
                        tb.close_popovers(cx);
                    });
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .when(video_hole.is_none(), |el| el.bg(self.theme.bg_base))
            .when_some(video_hole, |el, hole| el.child(hole_frame(hole, self.theme.bg_base)))
            .text_color(self.theme.text_primary)
            .font_family(self.theme.font_family.clone())
            .line_height(gpui::DefiniteLength::Fraction(
                self.theme.line_height / self.theme.font_size_base,
            ))
            .on_drop({
                let app_handle = AppHandle::new(cx.entity().downgrade());
                move |paths: &ExternalPaths, _window, cx| {
                    app_handle.import_files(paths.paths().to_vec(), cx);
                }
            })
            .when_some(self.glass_backdrop_layer(cx), |el, layer| el.child(layer))
            .when(video_hole.is_none(), |el| {
                el.when_some(self.ambient_layer(), |el, ambient| el.child(ambient))
            })
            .when(!immersive, |el| {
                el.child(
                    gpui::AnyView::from(self.title_bar.clone()).cached(
                        gpui::StyleRefinement::default().w_full().h(px(44.0)).flex_shrink_0(),
                    ),
                )
            });

        // Keep floating margins outside the cached dock so progress frames can
        // reuse its static widgets in every dock position.
        let dock = gpui::AnyView::from(self.player_dock.clone()).cached(
            gpui::StyleRefinement::default()
                .w_full()
                .h(px(layout.dock_height))
                .flex_shrink_0(),
        );
        let dock = if layout.dock_position == DockPosition::Floating {
            div().mx_4().mb_3().flex_shrink_0().child(dock).into_any_element()
        } else {
            dock.into_any_element()
        };
        match layout.dock_position {
            DockPosition::Top => {
                if !immersive {
                    root = root.child(dock).child(body);
                } else {
                    root = root.child(body);
                }
            }
            DockPosition::Bottom | DockPosition::Floating => {
                if !immersive {
                    root = root.child(body).child(dock);
                } else {
                    root = root.child(body);
                }
            }
        }

        root.when(!immersive, |root| {
            root.child(self.player_dock.read(cx).progress_overlay())
        })
        .child(self.toast_host.clone())
        .child(self.modal_host.clone())
        .child(self.command_palette.clone())
        .child(self.context_menu.clone())
        .into_any_element()
    }
}

fn render_right_drawer_shell(
    theme: &AppTheme,
    drawer_w: f32,
    panel_view: gpui::AnyElement,
    on_mouse_down: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    // Overlay drawer, matching the reference shell-panel:
    // min(360px, 100vw), left divider, panel fill, panel shadow.
    // Each panel draws its own header (title + close), exactly
    // like the reference components.
    div()
        .id("right-drawer")
        .occlude()
        .absolute()
        .right_0()
        .top_0()
        .bottom_0()
        .w(px(drawer_w))
        .flex_shrink_0()
        .bg(theme.panel_translucent)
        .border_l_1()
        .border_color(theme.divider)
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, on_mouse_down)
        .child(div().flex_1().min_h_0().overflow_hidden().child(panel_view))
}

fn resolve_theme_path(app_support_dir: &std::path::Path) -> PathBuf {
    let primary = app_support_dir.join("ui_theme_layout.json");
    let cwd_fallback = PathBuf::from("ui_theme_layout.json");
    if primary.exists() {
        primary
    } else if cwd_fallback.exists() {
        cwd_fallback
    } else {
        primary
    }
}

const WINDOW_STATE_KEY: &str = "lw_window_state";
const WINDOW_X_KEY: &str = "lw_window_x";
const WINDOW_Y_KEY: &str = "lw_window_y";
const WINDOW_W_KEY: &str = "lw_window_w";
const WINDOW_H_KEY: &str = "lw_window_h";
/// Same minimum as the reference Tauri window (600x330).
const MIN_WINDOW_W: f32 = 600.0;
const MIN_WINDOW_H: f32 = 330.0;

fn saved_restore_bounds(app_state: &AppState, cx: &App) -> Bounds<Pixels> {
    let prefs = &app_state.prefs;
    // Reference Tauri config: 1100x660, centered.
    let fallback = || Bounds::centered(None, size(px(1100.0), px(660.0)), cx);
    let (Some(x), Some(y), Some(w), Some(h)) = (
        prefs.get_double(WINDOW_X_KEY),
        prefs.get_double(WINDOW_Y_KEY),
        prefs.get_double(WINDOW_W_KEY),
        prefs.get_double(WINDOW_H_KEY),
    ) else {
        return fallback();
    };
    if w < f64::from(MIN_WINDOW_W) || h < f64::from(MIN_WINDOW_H) {
        return fallback();
    }
    let restore = Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(w as f32), px(h as f32)),
    );
    // Don't restore onto a monitor that is no longer connected.
    let visible = cx.displays().iter().any(|display| {
        let area = display.bounds();
        restore.origin.x < area.origin.x + area.size.width
            && restore.origin.x + restore.size.width > area.origin.x
            && restore.origin.y < area.origin.y + area.size.height
            && restore.origin.y + restore.size.height > area.origin.y
    });
    if visible {
        restore
    } else {
        fallback()
    }
}

fn initial_window_bounds(app_state: &AppState, cx: &App) -> WindowBounds {
    let restore = saved_restore_bounds(app_state, cx);
    match app_state.prefs.get_string(WINDOW_STATE_KEY).as_deref() {
        Some("windowed") => WindowBounds::Windowed(restore),
        // Never relaunch into full screen (F11 state): it hides the taskbar and
        // leaves the window buttons nothing to restore to.
        Some("fullscreen") => WindowBounds::Maximized(restore),
        // Fresh launch opens maximized, matching `"maximized": true` in the
        // reference tauri.conf.json instead of the cramped Windows default.
        _ => WindowBounds::Maximized(restore),
    }
}

/// Shared by native close requests and the custom title bar's close button.
fn prepare_window_close(
    state: &AppState,
    app: Option<&gpui::WeakEntity<LastWaveApp>>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    persist_window_state(&state.prefs, window);
    // Stop native children before hiding or closing their parent window.
    if let Some(app) = app.and_then(gpui::WeakEntity::upgrade) {
        let (modal_host, now_playing) = {
            let app = app.read(cx);
            (app.modal_host.clone(), app.now_playing_view.clone())
        };
        let _ = modal_host.update(cx, |mh, cx| mh.close(cx));
        let _ = now_playing.update(cx, |v, cx| v.on_hidden(cx));
    }
    if state.prefs.close_to_tray() {
        if let Some(hwnd) = components::video_surface::window_hwnd(window) {
            lastwave_core::audio::video_window::set_window_visible(hwnd, false);
        } else {
            window.minimize_window();
        }
        return false;
    }
    true
}

fn persist_window_state(prefs: &lastwave_core::storage::prefs::Prefs, window: &Window) {
    let (state, bounds) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => ("windowed", bounds),
        WindowBounds::Maximized(bounds) => ("maximized", bounds),
        WindowBounds::Fullscreen(bounds) => ("fullscreen", bounds),
    };
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    // The mini player shrinks the window to 480x148; never let that become
    // the restored main-window size.
    if w < MIN_WINDOW_W || h < MIN_WINDOW_H {
        return;
    }
    prefs.set_string(WINDOW_STATE_KEY, state);
    prefs.set_double(WINDOW_X_KEY, f64::from(f32::from(bounds.origin.x)));
    prefs.set_double(WINDOW_Y_KEY, f64::from(f32::from(bounds.origin.y)));
    prefs.set_double(WINDOW_W_KEY, f64::from(w));
    prefs.set_double(WINDOW_H_KEY, f64::from(h));
}

fn load_startup_theme(
    path: &std::path::Path,
    prefs: &lastwave_core::storage::prefs::Prefs,
) -> (AppTheme, Option<String>) {
    if !path.exists() {
        return (AppTheme::startup_default(prefs), None);
    }
    match std::fs::read_to_string(path) {
        Ok(raw) => match UiThemeLayout::from_json_str(&raw) {
            Ok(layout) => (AppTheme::from_schema(layout), None),
            Err(err) => (
                AppTheme::dark(),
                Some(format!("Invalid {}: {err}", path.display())),
            ),
        },
        Err(err) => (
            AppTheme::dark(),
            Some(format!("Failed to read {}: {err}", path.display())),
        ),
    }
}

fn main() {
    // GPUI's debug-build layout/render tree is deep enough to overflow the
    // default Windows main-thread stack. Run the app on a thread with a
    // generous stack; release builds behave the same.
    #[cfg(windows)]
    {
        match std::thread::Builder::new()
            .name("lastwave-main".to_string())
            .stack_size(64 * 1024 * 1024)
            .spawn(run_app)
        {
            Ok(handle) => {
                let _ = handle.join();
            }
            Err(_) => run_app(),
        }
        return;
    }
    #[cfg(not(windows))]
    run_app();
}

fn run_app() {
    // GTK otherwise adopts the environment's locale during WebView initialization.
    // libmpv requires LC_NUMERIC="C". Keep the process's default C locale,
    // configuring GTK before either initialization or worker threads start.
    #[cfg(target_os = "linux")]
    gtk::disable_setlocale();

    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        eprintln!("failed to build tokio runtime");
        return;
    };
    let _guard = rt.enter();

    let app_support_dir = AppState::default_app_support_dir();
    let theme_path = resolve_theme_path(&app_support_dir);
    let app_state = Arc::new(AppState::new(app_support_dir));
    #[cfg(feature = "ui-tour")]
    tour::seed(&app_state);
    // Apply the saved Appearance prefs (glass / haze / performance) on top of
    // the persisted theme JSON, exactly like the reference CSS attributes.
    let (base_theme, startup_theme_error) = load_startup_theme(&theme_path, &app_state.prefs);
    crate::components::motion::set_speed_key(
        &app_state
            .prefs
            .get_string("lw_animation_speed")
            .unwrap_or_else(|| "normal".to_string()),
    );
    let initial_theme = AppTheme::from_schema_with_prefs(base_theme.into_schema(), &app_state.prefs);

    Application::new()
        .with_assets(assets::IconAssets)
        .run(move |cx: &mut App| {
        gpui_component::init(cx);
        initial_theme.sync_gpui_component_theme(cx);
        shutdown::install(Arc::clone(&app_state), cx);

        // Restore the previous window state; fresh installs open maximized.
        let window_bounds = initial_window_bounds(&app_state, cx);
        let state = Arc::clone(&app_state);
        l10n::sync_from_prefs(&app_state.prefs);
        // `frameless` is the top-bar mode switch: modern custom title bar when
        // true, legacy native title bar when false.
        let frameless = initial_theme.schema.layout.frameless
            && app_state.prefs.get_bool("lw_modern_titlebar").unwrap_or(true);
        let theme_for_win = initial_theme.clone();
        let err_for_win = startup_theme_error.clone();
        let path_for_win = theme_path.clone();

        if let Err(err) = cx.open_window(
            WindowOptions {
                app_id: Some("com.lastwave.lastwave-desktop".into()),
                window_bounds: Some(window_bounds),
                // The mini player shrinks the window per style (down to
                // 320x56), so the OS minimum must stay small; full-window
                // bounds are still clamped to MIN_WINDOW_W/H when restored.
                window_min_size: Some(size(px(240.0), px(48.0))),
                // The custom title bar supplies the controls in frameless mode.
                titlebar: (!frameless).then_some(gpui::TitlebarOptions {
                    title: Some("LastWave".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                window_decorations: Some(if frameless {
                    gpui::WindowDecorations::Client
                } else {
                    gpui::WindowDecorations::Server
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| {
                    LastWaveApp::new(state, theme_for_win, err_for_win, path_for_win, window, cx)
                });
                #[cfg(feature = "ui-tour")]
                tour::start(view.clone(), cx);
                cx.new(|cx| Root::new(view.into(), window, cx))
            },
        ) {
            eprintln!("failed to open main window: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[gpui::test]
    fn right_drawer_blocks_hover_and_clicks_behind_it(cx: &mut gpui::TestAppContext) {
        struct Shell {
            drawer_open: bool,
            behind_hovered: Rc<Cell<bool>>,
            behind_clicks: Rc<Cell<usize>>,
            drawer_mouse_downs: Rc<Cell<usize>>,
        }

        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let behind_hovered = self.behind_hovered.clone();
                let behind_clicks = self.behind_clicks.clone();
                let drawer_mouse_downs = self.drawer_mouse_downs.clone();
                let theme = AppTheme::midnight();
                div()
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("behind-target")
                            .size_full()
                            .on_hover(move |hovered, _, _| behind_hovered.set(*hovered))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                behind_clicks.set(behind_clicks.get() + 1);
                            }),
                    )
                    .when(self.drawer_open, |el| {
                        el.child(render_right_drawer_shell(
                            &theme,
                            360.0,
                            div().size_full().into_any_element(),
                            move |_, _, _| {
                                drawer_mouse_downs.set(drawer_mouse_downs.get() + 1);
                            },
                        ))
                    })
            }
        }

        let behind_hovered = Rc::new(Cell::new(false));
        let behind_clicks = Rc::new(Cell::new(0));
        let drawer_mouse_downs = Rc::new(Cell::new(0));
        let (view, cx) = cx.add_window_view(|_, _| Shell {
            drawer_open: false,
            behind_hovered: behind_hovered.clone(),
            behind_clicks: behind_clicks.clone(),
            drawer_mouse_downs: drawer_mouse_downs.clone(),
        });
        cx.simulate_resize(size(px(900.0), px(600.0)));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let covered_point = point(px(760.0), px(300.0));
        cx.simulate_mouse_move(covered_point, None, Default::default());
        assert!(behind_hovered.get());
        cx.simulate_click(covered_point, Default::default());
        assert_eq!(behind_clicks.get(), 1);

        view.update(cx, |s, cx| {
            s.drawer_open = true;
            cx.notify();
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Moving inside the open right drawer clears hover behind it and blocks clicks.
        cx.simulate_mouse_move(point(px(761.0), px(300.0)), None, Default::default());
        assert!(!behind_hovered.get());
        cx.simulate_click(covered_point, Default::default());
        assert_eq!(behind_clicks.get(), 1);
        assert_eq!(drawer_mouse_downs.get(), 1);

        // Uncovered area to the left of the 360px drawer remains interactive.
        let open_point = point(px(200.0), px(300.0));
        cx.simulate_mouse_move(open_point, None, Default::default());
        assert!(behind_hovered.get());
        cx.simulate_click(open_point, Default::default());
        assert_eq!(behind_clicks.get(), 2);
    }
}

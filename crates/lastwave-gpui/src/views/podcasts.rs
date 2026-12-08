use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString,
    Subscription, Window,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    input::{InputEvent, InputState, TextInput},
};
use lastwave_core::{
    extractor::innertube_api::{InnerTubeError, InnerTubeMusicApi},
    integrations::podcasts::podcast_repository::{
        BoxFuture, PodcastApiError, PodcastRepository, PodcastTubeClient,
    },
    models::{
        podcast_models::{
            PodcastEpisode, PodcastEpisodePage, PodcastShelf, PodcastShow, PodcastShowPage,
        },
        stream_models::PlayableTrack,
    },
    state::AppState,
    storage::app_database::PodcastProgressRow,
};

use crate::{
    components::artwork::{artwork_tile, ArtworkCache},
    state::{format_ms, AppHandle},
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

struct TubePodcastClient(Arc<InnerTubeMusicApi>);

impl PodcastTubeClient for TubePodcastClient {
    fn fetch_podcast_home(&self) -> BoxFuture<'_, Result<Vec<PodcastShelf>, PodcastApiError>> {
        Box::pin(async move {
            self.0.fetch_podcast_home().await.map_err(|e| {
                let code = match e {
                    InnerTubeError::Http(c) => Some(c),
                    _ => None,
                };
                PodcastApiError::new(code, e.to_string())
            })
        })
    }

    fn search_podcast_episodes<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<PodcastEpisode>, PodcastApiError>> {
        Box::pin(async move { Ok(self.0.search_podcast_episodes(query, limit).await) })
    }

    fn fetch_podcast_show<'a>(
        &'a self,
        show_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<PodcastShowPage>, PodcastApiError>> {
        Box::pin(async move {
            self.0.fetch_podcast_show(show_id).await.map_err(|e| {
                let code = match e {
                    InnerTubeError::Http(c) => Some(c),
                    _ => None,
                };
                PodcastApiError::new(code, e.to_string())
            })
        })
    }

    fn fetch_podcast_show_continuation<'a>(
        &'a self,
        show_id: &'a str,
        continuation: &'a str,
        show_title: Option<&'a str>,
    ) -> BoxFuture<'a, Result<PodcastEpisodePage, PodcastApiError>> {
        Box::pin(async move {
            self.0
                .fetch_podcast_show_continuation(show_id, continuation, show_title)
                .await
                .map_err(|e| {
                    let code = match e {
                        InnerTubeError::Http(c) => Some(c),
                        _ => None,
                    };
                    PodcastApiError::new(code, e.to_string())
                })
        })
    }
}

/// Podcasts view (1:1 port of `src/ui/podcasts/PodcastsPage.svelte`).
pub struct PodcastsView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    repo: Arc<PodcastRepository>,
    shelves: Vec<PodcastShelf>,
    loading_home: bool,
    home_error: Option<String>,
    selected_show: Option<PodcastShow>,
    show_episodes: HashMap<String, Vec<PodcastEpisode>>,
    show_continuation: HashMap<String, Option<String>>,
    loading_show: bool,
    loading_more: bool,
    search_input: Entity<InputState>,
    search_query: String,
    search_results: Vec<PodcastEpisode>,
    searching: bool,
    has_searched: bool,
    search_seq: u64,
    progress_map: HashMap<String, PodcastProgressRow>,
    /// Deferred until the Podcasts route is first opened.
    initialized: bool,
    _subscriptions: Vec<Subscription>,
}

impl PodcastsView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let repo = Arc::new(PodcastRepository::new(
            Arc::new(TubePodcastClient(Arc::clone(&app_state.tube))),
            Arc::clone(&app_state.db),
            Arc::clone(&app_state.prefs),
        ));

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search podcasts and episodes..."));

        let sub = cx.subscribe_in(
            &search_input,
            window,
            |this, inp, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    let val = inp.read(cx).value().to_string();
                    this.search_query = val.clone();
                    let trimmed = val.trim().to_string();
                    if trimmed.is_empty() {
                        this.search_seq = this.search_seq.wrapping_add(1);
                        this.search_results.clear();
                        this.searching = false;
                        this.has_searched = false;
                        cx.notify();
                    } else {
                        this.trigger_search(trimmed, true, cx);
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let trimmed = this.search_query.trim().to_string();
                    if !trimmed.is_empty() {
                        this.trigger_search(trimmed, false, cx);
                    }
                }
                _ => {}
            },
        );

        let view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            repo,
            shelves: Vec::new(),
            loading_home: false,
            home_error: None,
            selected_show: None,
            show_episodes: HashMap::new(),
            show_continuation: HashMap::new(),
            loading_show: false,
            loading_more: false,
            search_input,
            search_query: String::new(),
            search_results: Vec::new(),
            searching: false,
            has_searched: false,
            search_seq: 0,
            progress_map: HashMap::new(),
            initialized: false,
            _subscriptions: vec![sub],
        };
        // Lazy: the podcast home feed loads on first activation.
        view
    }

    /// Loads the podcast home feed on first activation instead of at startup.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.load_home(false, cx);
    }

    pub fn load_home(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.repo.enabled() {
            self.shelves.clear();
            self.loading_home = false;
            self.home_error = Some("Podcasts are disabled in Settings.".to_string());
            cx.notify();
            return;
        }

        self.loading_home = true;
        self.home_error = None;
        if force {
            self.show_episodes.clear();
            self.show_continuation.clear();
        }
        cx.notify();

        let repo = Arc::clone(&self.repo);
        cx.spawn(async move |this, cx| {
            let result = repo.home(force).await;
            match result {
                Ok(shelves) => {
                    let ids: Vec<String> = shelves
                        .iter()
                        .flat_map(|s| s.episodes.iter().map(|e| e.video_id.clone()))
                        .collect();
                    let progress_repo = Arc::clone(&repo);
                    let progress =
                        tokio::task::spawn_blocking(move || progress_repo.progress_for(&ids))
                            .await
                            .unwrap_or_default();

                    let _ = this.update(cx, |view, cx| {
                        view.shelves = shelves;
                        view.progress_map.extend(progress);
                        view.loading_home = false;
                        view.home_error = None;
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |view, cx| {
                        view.loading_home = false;
                        view.home_error = Some(err.to_string());
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn trigger_search(&mut self, query: String, debounce: bool, cx: &mut Context<Self>) {
        let q = query.trim().to_string();
        if q.is_empty() {
            self.search_results.clear();
            self.searching = false;
            self.has_searched = false;
            cx.notify();
            return;
        }

        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        self.searching = true;
        cx.notify();

        let repo = Arc::clone(&self.repo);
        cx.spawn(async move |this, cx| {
            if debounce {
                tokio::time::sleep(Duration::from_millis(180)).await;
                let still_valid = this
                    .read_with(cx, |view, _| view.search_seq == seq)
                    .unwrap_or(false);
                if !still_valid {
                    return;
                }
            }

            let res = repo.search(&q).await.unwrap_or_default();
            let ids: Vec<String> = res.iter().map(|e| e.video_id.clone()).collect();
            let progress_repo = Arc::clone(&repo);
            let progress = tokio::task::spawn_blocking(move || progress_repo.progress_for(&ids))
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |view, cx| {
                if view.search_seq != seq {
                    return;
                }
                view.searching = false;
                view.has_searched = true;
                view.search_results = res;
                view.progress_map.extend(progress);
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_seq = self.search_seq.wrapping_add(1);
        self.search_query.clear();
        self.search_results.clear();
        self.searching = false;
        self.has_searched = false;
        self.search_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        cx.notify();
    }

    fn open_show(&mut self, show: PodcastShow, cx: &mut Context<Self>) {
        let show_id = show.show_id.clone();
        self.selected_show = Some(show);
        if self.show_episodes.contains_key(&show_id) {
            self.loading_show = false;
            cx.notify();
            return;
        }
        self.loading_show = true;
        cx.notify();

        let repo = Arc::clone(&self.repo);
        cx.spawn(async move |this, cx| {
            let page_res = repo.show(&show_id, false).await;
            match page_res {
                Ok(Some(page)) => {
                    let ids: Vec<String> =
                        page.episodes.iter().map(|e| e.video_id.clone()).collect();
                    let progress_repo = Arc::clone(&repo);
                    let progress =
                        tokio::task::spawn_blocking(move || progress_repo.progress_for(&ids))
                            .await
                            .unwrap_or_default();

                    let _ = this.update(cx, |view, cx| {
                        if view
                            .selected_show
                            .as_ref()
                            .is_some_and(|s| s.show_id == show_id)
                        {
                            view.loading_show = false;
                            let mut merged_show = page.show.clone();
                            if merged_show.artwork_url.is_empty() {
                                if let Some(ref cur) = view.selected_show {
                                    merged_show.artwork_url = cur.artwork_url.clone();
                                }
                            }
                            if merged_show.publisher.is_empty() {
                                if let Some(ref cur) = view.selected_show {
                                    merged_show.publisher = cur.publisher.clone();
                                }
                            }
                            view.selected_show = Some(merged_show);
                        }
                        view.show_episodes.insert(show_id.clone(), page.episodes);
                        view.show_continuation
                            .insert(show_id.clone(), page.continuation);
                        view.progress_map.extend(progress);
                        cx.notify();
                    });
                }
                _ => {
                    let _ = this.update(cx, |view, cx| {
                        if view
                            .selected_show
                            .as_ref()
                            .is_some_and(|s| s.show_id == show_id)
                        {
                            view.loading_show = false;
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn load_more_episodes(&mut self, cx: &mut Context<Self>) {
        let Some(ref show) = self.selected_show else {
            return;
        };
        let show_id = show.show_id.clone();
        let cont = self.show_continuation.get(&show_id).and_then(|c| c.clone());
        let Some(cont) = cont.filter(|c| !c.is_empty()) else {
            return;
        };
        if self.loading_more {
            return;
        }
        self.loading_more = true;
        cx.notify();

        let repo = Arc::clone(&self.repo);
        cx.spawn(async move |this, cx| {
            let page_res = repo.more(&show_id, Some(cont.as_str())).await;
            match page_res {
                Ok(page) => {
                    let ids: Vec<String> =
                        page.episodes.iter().map(|e| e.video_id.clone()).collect();
                    let progress_repo = Arc::clone(&repo);
                    let progress =
                        tokio::task::spawn_blocking(move || progress_repo.progress_for(&ids))
                            .await
                            .unwrap_or_default();

                    let _ = this.update(cx, |view, cx| {
                        view.loading_more = false;
                        let existing = view.show_episodes.entry(show_id.clone()).or_default();
                        let mut seen: HashSet<String> =
                            existing.iter().map(|e| e.video_id.clone()).collect();
                        for ep in page.episodes {
                            if seen.insert(ep.video_id.clone()) {
                                existing.push(ep);
                            }
                        }
                        view.show_continuation
                            .insert(show_id.clone(), page.continuation);
                        view.progress_map.extend(progress);
                        cx.notify();
                    });
                }
                Err(_) => {
                    let _ = this.update(cx, |view, cx| {
                        view.loading_more = false;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn play_episode(
        &mut self,
        ep: &PodcastEpisode,
        list: &[PodcastEpisode],
        cx: &mut Context<Self>,
    ) {
        let show_fallback = self
            .selected_show
            .as_ref()
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let publisher_fallback = self
            .selected_show
            .as_ref()
            .map(|s| s.publisher.clone())
            .unwrap_or_default();
        let show_art_fallback = self
            .selected_show
            .as_ref()
            .map(|s| s.artwork_url.clone())
            .unwrap_or_default();

        let source_list: Vec<PodcastEpisode> = if list.is_empty() {
            vec![ep.clone()]
        } else {
            list.to_vec()
        };
        let start_idx = source_list
            .iter()
            .position(|item| item.video_id == ep.video_id)
            .unwrap_or(0);

        let tracks: Vec<PlayableTrack> = source_list
            .iter()
            .map(|item| {
                let show_name = if !item.show_title.trim().is_empty() {
                    item.show_title.clone()
                } else if !show_fallback.is_empty() {
                    show_fallback.clone()
                } else {
                    "Podcast".to_string()
                };
                let artist = if !publisher_fallback.is_empty() {
                    publisher_fallback.clone()
                } else {
                    show_name.clone()
                };
                let art = if !item.artwork_url.is_empty() {
                    item.artwork_url.clone()
                } else {
                    show_art_fallback.clone()
                };
                PlayableTrack {
                    title: item.title.clone(),
                    artist,
                    album: show_name,
                    artwork_url: art,
                    video_id: item.video_id.clone(),
                    duration_ms: item.duration_ms.max(0),
                    is_podcast: true,
                    ..Default::default()
                }
            })
            .collect();

        let repo = Arc::clone(&self.repo);
        let pb = Arc::clone(&self.app_state.playback);
        let ep_clone = ep.clone();
        let vid = ep.video_id.clone();

        cx.spawn(async move |this, cx| {
            let (resume_ms, row) = tokio::task::spawn_blocking(move || {
                repo.remember(&ep_clone);
                let resume = repo.resume_ms(&vid);
                let prog = repo.progress_for(&[vid]);
                (resume, prog)
            })
            .await
            .unwrap_or_default();

            pb.play_queue(tracks, start_idx, "Podcast", false, false)
                .await;
            if resume_ms > 0 {
                pb.seek(Duration::from_millis(resume_ms as u64)).await;
            }

            let _ = this.update(cx, |view, cx| {
                view.progress_map.extend(row);
                cx.notify();
            });
        })
        .detach();
    }

    fn episode_resume_info(&self, ep: &PodcastEpisode) -> (i64, bool) {
        let Some(row) = self.progress_map.get(&ep.video_id) else {
            return (0, false);
        };
        if row.completed {
            return (0, true);
        }
        if row.duration_ms > 0 && row.position_ms > row.duration_ms - 15_000 {
            return (0, true);
        }
        (row.position_ms.max(0), false)
    }

    fn render_episode_row(
        &self,
        id_prefix: &str,
        idx: usize,
        ep: &PodcastEpisode,
        list: &[PodcastEpisode],
        show_art_fallback: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let art_src = if !ep.artwork_url.is_empty() {
            Some(ep.artwork_url.as_str())
        } else {
            show_art_fallback
        };
        let art = artwork_tile(&self.artwork, art_src, &ep.title, 56.0, 10.0, theme, cx);

        let (resume_ms, completed) = self.episode_resume_info(ep);
        let dur_ms = ep.duration_ms.max(0) as u64;
        let resume_ratio = if dur_ms > 0 && resume_ms > 0 {
            ((resume_ms as f32) / (dur_ms as f32)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let subtitle = if !ep.description.trim().is_empty() {
            ep.description.trim().to_string()
        } else {
            ep.show_title.trim().to_string()
        };

        let ep_for_play = ep.clone();
        let list_for_play = list.to_vec();

        div()
            .id(SharedString::from(format!("{id_prefix}-{idx}")))
            .w_full()
            .p_3p5()
            .rounded(px(12.0))
            .bg(theme.bg_elevated)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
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
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(ep.title.clone()),
                            )
                            .when(!subtitle.is_empty(), |el| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.text_secondary)
                                        .child(subtitle),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_tertiary)
                                    .when(!ep.published_label.is_empty(), |row| {
                                        row.child(ep.published_label.clone())
                                    })
                                    .when(dur_ms > 0, |row| row.child(format_ms(dur_ms)))
                                    .when(completed, |row| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(theme.surface_overlay)
                                                .text_color(theme.success)
                                                .child("Played"),
                                        )
                                    })
                                    .when(!completed && resume_ms > 0, |row| {
                                        row.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(theme.accent_soft)
                                                .text_color(theme.accent)
                                                .child(format!(
                                                    "Resume {}",
                                                    format_ms(resume_ms as u64)
                                                )),
                                        )
                                    }),
                            )
                            .when(!completed && resume_ratio > 0.0, |el| {
                                el.child(
                                    div()
                                        .mt_1()
                                        .w_full()
                                        .max_w(px(220.0))
                                        .h(px(3.0))
                                        .rounded_full()
                                        .bg(theme.surface_overlay)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(resume_ratio))
                                                .bg(theme.accent),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("{id_prefix}-play-{idx}")))
                    .primary()
                    .child(icon_box(
                        theme.icon(WaveIcon::Play),
                        IconSize::Md,
                        theme.on_accent,
                    ))
                    .child(if !completed && resume_ms > 0 {
                        "Resume"
                    } else {
                        "Play"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.play_episode(&ep_for_play, &list_for_play, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_show_detail(&self, show: &PodcastShow, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_fg = theme.text_primary;
        let episodes: Vec<PodcastEpisode> = self
            .show_episodes
            .get(&show.show_id)
            .cloned()
            .unwrap_or_default();
        let continuation = self
            .show_continuation
            .get(&show.show_id)
            .and_then(|c| c.clone());

        let show_art = artwork_tile(
            &self.artwork,
            (!show.artwork_url.is_empty()).then_some(show.artwork_url.as_str()),
            &show.title,
            84.0,
            12.0,
            theme,
            cx,
        );

        let mut root = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .id("podcast-back-home")
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.text_color(hover_fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.selected_show = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon_box(
                                theme.icon(WaveIcon::ArrowLeft),
                                IconSize::Xs,
                                theme.text_secondary,
                            ))
                            .child("Back to Podcasts"),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .rounded(px(12.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(show_art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .truncate()
                                    .child(show.title.clone()),
                            )
                            .when(!show.publisher.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.text_secondary)
                                        .child(show.publisher.clone()),
                                )
                            })
                            .when(!show.description.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.text_tertiary)
                                        .child(show.description.clone()),
                                )
                            }),
                    ),
            );

        if self.loading_show && episodes.is_empty() {
            root = root.child(
                div()
                    .py_8()
                    .text_center()
                    .text_sm()
                    .text_color(theme.text_secondary)
                    .child("Loading episodes..."),
            );
        } else if episodes.is_empty() {
            root = root.child(
                div()
                    .py_8()
                    .text_center()
                    .text_sm()
                    .text_color(theme.text_secondary)
                    .child("No episodes found for this show."),
            );
        } else {
            let show_art_opt = (!show.artwork_url.is_empty()).then_some(show.artwork_url.as_str());
            root = root.child(div().flex().flex_col().gap_2().children(
                episodes.iter().enumerate().map(|(idx, ep)| {
                    self.render_episode_row("podcast-show-ep", idx, ep, &episodes, show_art_opt, cx)
                }),
            ));

            if continuation.as_deref().is_some_and(|c| !c.is_empty()) {
                root = root.child(
                    div().pt_2().flex().justify_center().child(
                        Button::new("podcast-load-more")
                            .ghost()
                            .label(if self.loading_more {
                                "Loading more..."
                            } else {
                                "Load more episodes"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_more_episodes(cx);
                            })),
                    ),
                );
            }
        }

        root.into_any_element()
    }

    fn render_home_shelves(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;

        if self.loading_home && self.shelves.is_empty() {
            return div()
                .p_8()
                .rounded(px(12.0))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .text_center()
                .text_sm()
                .text_color(theme.text_secondary)
                .child("Loading YouTube Music podcasts...")
                .into_any_element();
        }

        if self.shelves.is_empty() {
            return div()
                .p_8()
                .rounded(px(12.0))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child("No podcasts available"),
                )
                .child(div().text_sm().text_color(theme.text_secondary).child(
                    self.home_error.clone().unwrap_or_else(|| {
                        "YouTube Music podcast shelves did not return any shows or episodes."
                            .to_string()
                    }),
                ))
                .child(
                    Button::new("podcast-retry-home")
                        .ghost()
                        .label("Retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_home(true, cx);
                        })),
                )
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap_7()
            .children(self.shelves.iter().enumerate().map(|(s_idx, shelf)| {
                let mut sec = div().flex().flex_col().gap_2p5().child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .child(shelf.title.clone()),
                );

                if !shelf.shows.is_empty() {
                    sec = sec.child(
                        div()
                            .id(("podcast-shelf-shows", s_idx))
                            .min_w_0().scroll_x(format!("podcast-shelf-shows-{s_idx}"))
                            .py_1()
                            .flex()
                            .gap_3p5()
                            .children(shelf.shows.iter().enumerate().map(|(idx, show)| {
                                let art = artwork_tile(
                                    &self.artwork,
                                    (!show.artwork_url.is_empty())
                                        .then_some(show.artwork_url.as_str()),
                                    &show.title,
                                    172.0,
                                    12.0,
                                    theme,
                                    cx,
                                );
                                let show_click = show.clone();
                                div()
                                    .id(SharedString::from(format!("podcast-show-{s_idx}-{idx}")))
                                    .w(px(184.0))
                                    .flex_shrink_0()
                                    .p_1p5()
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
                                            this.open_show(show_click.clone(), cx);
                                        }),
                                    )
                                    .child(art)
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(show.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.text_secondary)
                                            .child(if show.publisher.is_empty() {
                                                "Podcast".to_string()
                                            } else {
                                                show.publisher.clone()
                                            }),
                                    )
                            })),
                    );
                }

                if !shelf.episodes.is_empty() {
                    let shelf_eps = shelf.episodes.clone();
                    sec = sec.child(
                        div()
                            .id(("podcast-shelf-eps", s_idx))
                            .min_w_0().scroll_x(format!("podcast-shelf-eps-{s_idx}"))
                            .py_1()
                            .flex()
                            .gap_3p5()
                            .children(shelf.episodes.iter().enumerate().map(|(idx, ep)| {
                                let art = artwork_tile(
                                    &self.artwork,
                                    (!ep.artwork_url.is_empty()).then_some(ep.artwork_url.as_str()),
                                    &ep.title,
                                    216.0,
                                    12.0,
                                    theme,
                                    cx,
                                );
                                let (resume_ms, completed) = self.episode_resume_info(ep);
                                let dur_ms = ep.duration_ms.max(0) as u64;
                                let ratio = if dur_ms > 0 && resume_ms > 0 {
                                    ((resume_ms as f32) / (dur_ms as f32)).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let sub = if !ep.show_title.is_empty() {
                                    ep.show_title.clone()
                                } else if !ep.published_label.is_empty() {
                                    ep.published_label.clone()
                                } else if dur_ms > 0 {
                                    format_ms(dur_ms)
                                } else {
                                    "Episode".to_string()
                                };
                                let ep_click = ep.clone();
                                let list_click = shelf_eps.clone();

                                div()
                                    .id(SharedString::from(format!("podcast-ep-{s_idx}-{idx}")))
                                    .w(px(228.0))
                                    .flex_shrink_0()
                                    .p_1p5()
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
                                            this.play_episode(&ep_click, &list_click, cx);
                                        }),
                                    )
                                    .child(div().relative().child(art).when(
                                        !completed && resume_ms > 0,
                                        |el| {
                                            el.child(
                                                div()
                                                    .absolute()
                                                    .left_2()
                                                    .bottom_2()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded(px(4.0))
                                                    .bg(with_alpha(theme.bg_base, 0.85))
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme.accent)
                                                    .child(format!(
                                                        "Resume {}",
                                                        format_ms(resume_ms as u64)
                                                    )),
                                            )
                                        },
                                    ))
                                    .when(!completed && ratio > 0.0, |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .h(px(3.0))
                                                .rounded_full()
                                                .bg(theme.surface_overlay)
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(gpui::relative(ratio))
                                                        .bg(theme.accent),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(ep.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.text_secondary)
                                            .child(sub),
                                    )
                            })),
                    );
                }

                sec
            }))
            .into_any_element()
    }
}

impl Render for PodcastsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let hover_fg = theme.text_primary;
        let side_pad = if f32::from(window.viewport_size().width) >= 768.0 {
            32.0
        } else {
            24.0
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(22.0))
                            .line_height(gpui::DefiniteLength::Fraction(1.15))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Podcasts"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_secondary)
                            .child("YouTube Music shows & episodes"),
                    ),
            )
            .child(
                Button::new("podcasts-refresh")
                    .ghost()
                    .label(if self.loading_home {
                        "Loading..."
                    } else {
                        "Refresh"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_show = None;
                        this.load_home(true, cx);
                    })),
            );

        let search_bar = div()
            .flex()
            .items_center()
            .gap_2()
            .max_w(px(500.0))
            .child(
                div()
                    .flex_1()
                    .h(px(38.0))
                    .px_3()
                    .rounded(px(10.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon_box(
                        theme.icon(WaveIcon::Search),
                        IconSize::Sm,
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
                    .when(!self.search_query.is_empty(), |el| {
                        el.child(
                            div()
                                .id("podcasts-search-clear-x")
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(theme.text_secondary)
                                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.clear_search(window, cx);
                                    }),
                                )
                                .child(icon_box(
                                    theme.icon(WaveIcon::Close),
                                    IconSize::Xs,
                                    theme.text_secondary,
                                )),
                        )
                    }),
            )
            .child(
                Button::new("podcasts-search-btn")
                    .ghost()
                    .label(if self.searching { "..." } else { "Search" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let q = this.search_query.trim().to_string();
                        if !q.is_empty() {
                            this.trigger_search(q, false, cx);
                        }
                    })),
            );

        let show_search_section = !self.search_results.is_empty()
            || (self.has_searched && !self.search_query.trim().is_empty());

        let content: AnyElement = if show_search_section {
            let mut box_el = div().flex().flex_col().gap_3().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Search Results"),
                    )
                    .child(
                        div()
                            .id("podcasts-results-clear")
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .hover(move |s| s.text_color(hover_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.clear_search(window, cx);
                                }),
                            )
                            .child("Clear"),
                    ),
            );
            if self.search_results.is_empty() {
                box_el = box_el.child(
                    div()
                        .p_6()
                        .rounded(px(12.0))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(theme.text_secondary)
                        .child("No podcast episodes found for this query."),
                );
            } else {
                box_el = box_el.child(div().flex().flex_col().gap_2().children(
                    self.search_results.iter().enumerate().map(|(idx, ep)| {
                        self.render_episode_row(
                            "podcast-search-ep",
                            idx,
                            ep,
                            &self.search_results,
                            None,
                            cx,
                        )
                    }),
                ));
            }
            box_el.into_any_element()
        } else if let Some(ref show) = self.selected_show {
            self.render_show_detail(show, cx)
        } else {
            self.render_home_shelves(cx)
        };

        div()
            .id("podcasts-view-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/podcasts.rs:1269")
            .px(px(side_pad))
            .py_6()
            .pb_12()
            .flex()
            .flex_col()
            .gap_6()
            .child(header)
            .child(search_bar)
            .child(content)
    }
}

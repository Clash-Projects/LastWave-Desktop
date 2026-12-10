use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, MouseDownEvent,
    SharedString, Window,
};
use lastwave_core::{
    extractor::innertube_api::{YouTubeEntityKind, YouTubeMusicEntity, YtHomeShelf, YtMoodChip},
    models::stream_models::PlayableTrack,
    state::AppState,
};

use crate::{
    components::{
        artwork::{artwork_tile, ArtworkCache},
        track_row::TrackRow,
    },
    state::{non_empty_opt, AppHandle, PlaylistSource, RouteTarget, ToastSeverity, TrackSummary},
    theme::{icon_box, lerp_rgba, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

const MOOD_TILE_COUNT: usize = 10;

// Exact palette from `src/ui/moods/moods.ts`.
const MOOD_TINTS: [u32; 10] = [
    0xC4466E, 0xC48A1A, 0x3A8A8A, 0xC45A2A, 0x4A5AC4, 0xC43A3A, 0x5A4AA8, 0x2E8A5A, 0x3A6AA8,
    0x7A4FC4,
];

fn mood_tint(index: usize) -> gpui::Rgba {
    gpui::rgb(MOOD_TINTS[index % MOOD_TINTS.len()]).into()
}

/// Moods explorer view (1:1 port of `src/ui/moods/{MoodPage.svelte,MoodTile.svelte,moods.ts}`).
pub struct MoodsView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub route_target: RouteTarget,
    chips: Vec<YtMoodChip>,
    chips_loading: bool,
    chips_loaded: bool,
    chips_seq: u64,
    shelves_cache: HashMap<String, Vec<YtHomeShelf>>,
    detail_loading: bool,
    detail_seq: u64,
}

impl MoodsView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            route_target: RouteTarget::None,
            chips: Vec::new(),
            chips_loading: false,
            chips_loaded: false,
            chips_seq: 0,
            shelves_cache: HashMap::new(),
            detail_loading: false,
            detail_seq: 0,
        }
        // Lazy: mood chips load when the Moods route is first opened
        // (`open_target` already handles the initial fetch).
    }

    pub fn open_target(&mut self, target: RouteTarget, cx: &mut Context<Self>) {
        self.route_target = target.clone();
        match target {
            RouteTarget::MoodDetail {
                browse_id, params, ..
            } => {
                self.load_mood_shelves(&browse_id, &params, false, cx);
            }
            _ => {
                if !self.chips_loaded && !self.chips_loading {
                    self.load_chips(false, cx);
                }
            }
        }
        cx.notify();
    }

    fn load_chips(&mut self, force: bool, cx: &mut Context<Self>) {
        if !force && (self.chips_loading || (self.chips_loaded && !self.chips.is_empty())) {
            return;
        }
        self.chips_seq = self.chips_seq.wrapping_add(1);
        let seq = self.chips_seq;
        self.chips_loading = true;
        let tube = Arc::clone(&self.app_state.tube);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let raw = tube.fetch_mood_chips().await.unwrap_or_default();
            let filtered: Vec<YtMoodChip> = raw
                .into_iter()
                .filter(|c| {
                    let t = c.title.trim();
                    !t.is_empty()
                        && !t.eq_ignore_ascii_case("podcast")
                        && !t.eq_ignore_ascii_case("podcasts")
                })
                .take(MOOD_TILE_COUNT)
                .collect();

            let _ = this.update(cx, |view, cx| {
                if view.chips_seq != seq {
                    return;
                }
                view.chips = filtered;
                view.chips_loading = false;
                view.chips_loaded = true;
                cx.notify();
            });
        })
        .detach();
    }

    fn load_mood_shelves(
        &mut self,
        browse_id: &str,
        params: &str,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let key = mood_cache_key(browse_id, params);
        if !force && self.shelves_cache.contains_key(&key) {
            self.detail_loading = false;
            return;
        }
        if browse_id.trim().is_empty() {
            self.shelves_cache.insert(key, Vec::new());
            self.detail_loading = false;
            return;
        }

        self.detail_seq = self.detail_seq.wrapping_add(1);
        let seq = self.detail_seq;
        self.detail_loading = true;

        let tube = Arc::clone(&self.app_state.tube);
        let bid = browse_id.to_string();
        let params_opt = if params.trim().is_empty() {
            None
        } else {
            Some(params.to_string())
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = tube
                .browse_shelves(&bid, params_opt.as_deref(), 20, 24)
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                if view.detail_seq != seq {
                    return;
                }
                view.shelves_cache.insert(key, fetched);
                view.detail_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn play_tracks_now(&self, tracks: &[TrackSummary], start_index: usize, label: &str) {
        if tracks.is_empty() {
            return;
        }
        let pb = Arc::clone(&self.app_state.playback);
        let playables: Vec<PlayableTrack> = tracks.iter().map(TrackSummary::to_playable).collect();
        let label_owned = label.to_string();
        tokio::spawn(async move {
            pb.play_queue(playables, start_index, &label_owned, false, true)
                .await;
        });
    }

    fn toggle_like(&self, track: &TrackSummary, cx: &mut gpui::App) {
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
        self.app_handle.show_toast(
            if now_liked {
                ToastSeverity::Success
            } else {
                ToastSeverity::Info
            },
            if now_liked {
                "Added to Liked Songs".to_string()
            } else {
                "Removed from Liked Songs".to_string()
            },
            Some(track.title.clone()),
            cx,
        );
        // Deferred: this runs inside the view's own update, so refreshing
        // playlist-backed views immediately would re-enter the entity map.
        let handle = self.app_handle.clone();
        cx.defer(move |cx| handle.refresh_playlist_views(cx));
    }

    fn open_entity(&self, entity: &YouTubeMusicEntity, cx: &mut gpui::App) {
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

    fn render_chips_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let white: gpui::Rgba = gpui::rgb(0xffffff).into();
        let dark_base: gpui::Rgba = gpui::rgb(0x0b0b0f).into();

        let mut page = div()
            .id("moods-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/moods.rs:291")
            .px_7()
            .py_5()
            .pb_12()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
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
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child("Moods & Activities"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_secondary)
                                    .child("Chill, Focus, Workout, Party, and Sleep mixes from YouTube Music"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("moods-open-genres", theme)
                                    .ghost()
                                    .label(format!(
                                        "Genres {}",
                                        theme.icon(WaveIcon::ArrowRight)
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.app_handle.navigate(Route::Genres, cx);
                                    })),
                            )
                            .child(
                                LwButton::new("moods-refresh", theme)
                                    .ghost()
                                    .label(if self.chips_loading { "Loading..." } else { "Refresh" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_chips(true, cx);
                                    })),
                            ),
                    ),
            );

        if self.chips_loading && self.chips.is_empty() {
            let skel = with_alpha(theme.border, 0.55);
            page = page.child(div().flex().flex_wrap().gap_3p5().children(
                (0..10).map(|_| div().w(px(220.0)).h(px(118.0)).rounded(px(12.0)).bg(skel)),
            ));
            return page.into_any_element();
        }

        if self.chips.is_empty() {
            page = page.child(
                div()
                    .p_6()
                    .rounded(px(theme.radius))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Could not load mood chips"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .child("Check your internet connection and click Refresh to fetch YouTube Music moods & activities."),
                    ),
            );
            return page.into_any_element();
        }

        page = page.child(div().flex().flex_wrap().gap_3p5().children(
            self.chips.iter().enumerate().map(|(idx, chip)| {
                let tint = mood_tint(idx);
                let card_bg = lerp_rgba(tint, dark_base, 0.25);
                let hover_border = with_alpha(white, 0.45);
                let bid = chip.browse_id.clone();
                let prm = chip.params.clone();
                let title = chip.title.clone();

                div()
                    .id(SharedString::from(format!("mood-chip-{idx}")))
                    .relative()
                    .overflow_hidden()
                    .w(px(220.0))
                    .h(px(118.0))
                    .p_3p5()
                    .rounded(px(12.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(with_alpha(white, 0.14))
                    .hover(move |s| s.border_color(hover_border))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.app_handle.0.is_some() {
                                this.app_handle.open_mood(
                                    idx,
                                    bid.clone(),
                                    prm.clone(),
                                    title.clone(),
                                    cx,
                                );
                            } else {
                                this.open_target(
                                    RouteTarget::MoodDetail {
                                        index: idx,
                                        browse_id: bid.clone(),
                                        params: prm.clone(),
                                        title: title.clone(),
                                    },
                                    cx,
                                );
                            }
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-28.0))
                            .left(px(-24.0))
                            .size(px(140.0))
                            .rounded_full()
                            .bg(with_alpha(tint, 0.60)),
                    )
                    .child(
                        div()
                            .relative()
                            .line_clamp(2)
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(white)
                            .child(chip.title.clone()),
                    )
            }),
        ));

        page.into_any_element()
    }

    fn render_detail(
        &self,
        index: usize,
        browse_id: &str,
        params: &str,
        title: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let tint = mood_tint(index);
        let white: gpui::Rgba = gpui::rgb(0xffffff).into();
        let hero_bg = lerp_rgba(tint, gpui::rgb(0x000000).into(), 0.42);
        let hover_bg = theme.surface_hover;

        let cache_key = mood_cache_key(browse_id, params);
        let shelves_opt = self.shelves_cache.get(&cache_key);

        let all_songs: Vec<TrackSummary> = shelves_opt
            .map(|shelves| {
                shelves
                    .iter()
                    .flat_map(|s| {
                        s.tracks
                            .iter()
                            .chain(s.track_cards.iter())
                            .map(TrackSummary::from)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let bid_refresh = browse_id.to_string();
        let prm_refresh = params.to_string();
        let all_play = all_songs.clone();
        let title_play = title.to_string();

        let mut page = div()
            .id("moods-scroll")
            .size_full()
            .min_h_0()
            .scroll_y("scroll:views/moods.rs:499")
            .px_7()
            .py_6()
            .pb_12()
            .flex()
            .flex_col()
            .gap_7()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        LwButton::new("mood-back", theme)
                            .ghost()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::ArrowLeft),
                                        IconSize::Xs,
                                        theme.text_primary,
                                    ))
                                    .child("All Moods"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.app_handle.0.is_some() {
                                    this.app_handle.navigate(Route::Moods, cx);
                                } else {
                                    this.open_target(RouteTarget::None, cx);
                                }
                            })),
                    )
                    .child(
                        LwButton::new("mood-detail-refresh", theme)
                            .ghost()
                            .label(if self.detail_loading {
                                "Loading..."
                            } else {
                                "Refresh"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_mood_shelves(&bid_refresh, &prm_refresh, true, cx);
                            })),
                    ),
            )
            .child(
                // Tinted gradient-style hero header seeded by mood index
                div()
                    .relative()
                    .overflow_hidden()
                    .w_full()
                    .px(px(26.0))
                    .pt(px(28.0))
                    .pb(px(24.0))
                    .rounded(px(18.0))
                    .bg(hero_bg)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .absolute()
                            .top(px(-48.0))
                            .left(px(-30.0))
                            .size(px(260.0))
                            .rounded_full()
                            .bg(with_alpha(tint, 0.55)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .right(px(0.0))
                            .h(px(64.0))
                            .bg(with_alpha(white, 0.08)),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(with_alpha(white, 0.75))
                            .child("MOOD"),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(32.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(white)
                            .child(title.to_string()),
                    )
                    .when(!all_songs.is_empty(), |el| {
                        el.child(
                            div().relative().pt_2().flex().items_center().gap_2().child(
                                LwButton::new("mood-play-all", theme)
                                    .primary()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(icon_box(
                                                theme.icon(WaveIcon::Play),
                                                IconSize::Sm,
                                                theme.on_accent,
                                            ))
                                            .child("Play"),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.play_tracks_now(&all_play, 0, &title_play);
                                        cx.notify();
                                    })),
                            ),
                        )
                    }),
            );

        if shelves_opt.is_none() || (self.detail_loading && shelves_opt.is_some_and(Vec::is_empty))
        {
            let skel = with_alpha(theme.border, 0.55);
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().h(px(18.0)).w(px(180.0)).rounded(px(6.0)).bg(skel))
                    .child(div().flex().flex_wrap().gap_3p5().children(
                        (0..6).map(|_| div().w(px(156.0)).h(px(156.0)).rounded(px(12.0)).bg(skel)),
                    )),
            );
            return page.into_any_element();
        }

        let shelves = shelves_opt.map(Vec::as_slice).unwrap_or(&[]);
        if shelves.is_empty() {
            page = page.child(
                div()
                    .p_6()
                    .rounded(px(theme.radius))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("Couldn't load {title}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.text_secondary)
                            .child("YouTube Music didn't return this page. Check your connection and try again."),
                    ),
            );
            return page.into_any_element();
        }

        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(PlayableTrack::media_id);
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();
        let view_entity = cx.entity().downgrade();

        for (s_idx, shelf) in shelves.iter().enumerate() {
            let mut section = div().flex().flex_col().gap_2p5();
            if !shelf.title.trim().is_empty() || !shelf.subtitle.trim().is_empty() {
                section = section.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .when(!shelf.subtitle.trim().is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_tertiary)
                                    .child(shelf.subtitle.to_uppercase()),
                            )
                        })
                        .when(!shelf.title.trim().is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(shelf.title.clone()),
                            )
                        }),
                );
            }

            if !shelf.tracks.is_empty() {
                let shelf_tracks: Vec<TrackSummary> =
                    shelf.tracks.iter().map(TrackSummary::from).collect();
                let shelf_label = if shelf.title.trim().is_empty() {
                    title.to_string()
                } else {
                    shelf.title.clone()
                };
                let table_list = Rc::new(shelf_tracks);
                let row_theme = theme.clone();
                let artwork = self.artwork.clone();
                let app_handle = self.app_handle.clone();
                let current_id = current_id.clone();
                let liked_keys = liked_keys.clone();
                let view_entity = view_entity.clone();
                section = section.child(crate::components::virtual_rows::virtual_rows(
                    table_list.len(),
                    54.0,
                    gpui::rems(0.125),
                    move |range, _, _| {
                        range
                            .map(|t_idx| {
                                let track = table_list[t_idx].clone();
                                let is_cur = current_id.as_deref() == Some(track.id.as_str());
                                let is_liked = liked_keys.contains(&track.queue_key());
                                let play_list = table_list.clone();
                                let play_label = shelf_label.clone();
                                let view_play = view_entity.clone();
                                let view_like = view_entity.clone();

                                TrackRow::new(
                                    format!("mood-shelf-{s_idx}"),
                                    t_idx,
                                    track,
                                    row_theme.clone(),
                                    artwork.clone(),
                                    app_handle.clone(),
                                )
                                .is_current(is_cur)
                                .is_playing(is_cur && is_playing)
                                .is_liked(is_liked)
                                .on_play(move |_, _, cx| {
                                    if let Some(ent) = view_play.upgrade() {
                                        let _ = ent.update(cx, |v, cx| {
                                            v.play_tracks_now(&play_list, t_idx, &play_label);
                                            cx.notify();
                                        });
                                    }
                                })
                                .on_toggle_like(move |t, _, cx| {
                                    if let Some(ent) = view_like.upgrade() {
                                        let track_owned = t.clone();
                                        let _ = ent.update(cx, |v, cx| {
                                            v.toggle_like(&track_owned, cx);
                                            cx.notify();
                                        });
                                    }
                                })
                                .into_any_element()
                            })
                            .collect()
                    },
                ));
            }

            if !shelf.track_cards.is_empty() || !shelf.entities.is_empty() {
                let card_tracks: Rc<Vec<TrackSummary>> =
                    Rc::new(shelf.track_cards.iter().map(TrackSummary::from).collect());
                let card_label = if shelf.title.trim().is_empty() {
                    title.to_string()
                } else {
                    shelf.title.clone()
                };

                let mut grid = div().flex().flex_wrap().gap_3p5();

                for (tc_idx, track) in card_tracks.iter().enumerate() {
                    let art = artwork_tile(
                        &self.artwork,
                        track.artwork_url.as_deref(),
                        &track.title,
                        148.0,
                        10.0,
                        theme,
                        cx,
                    );
                    let list_play = card_tracks.clone();
                    let label_play = card_label.clone();
                    let t_ctx = track.clone();

                    grid = grid.child(
                        div()
                            .id(SharedString::from(format!("mood-s{s_idx}-tc-{tc_idx}")))
                            .w(px(160.0))
                            .p_1p5()
                            .rounded(px(12.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .flex_col()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.play_tracks_now(&list_play, tc_idx, &label_play);
                                    cx.notify();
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
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(track.artist.clone()),
                            ),
                    );
                }

                for (e_idx, entity) in shelf.entities.iter().enumerate() {
                    let is_artist = entity.kind == YouTubeEntityKind::Artist;
                    let art = artwork_tile(
                        &self.artwork,
                        non_empty_opt(&entity.artwork_url).as_deref(),
                        &entity.name,
                        148.0,
                        if is_artist { 74.0 } else { 10.0 },
                        theme,
                        cx,
                    );
                    let ent_click = entity.clone();

                    grid = grid.child(
                        div()
                            .id(SharedString::from(format!("mood-s{s_idx}-ent-{e_idx}")))
                            .w(px(160.0))
                            .p_1p5()
                            .rounded(px(12.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .flex_col()
                            .when(is_artist, |el| el.items_center())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_entity(&ent_click, cx);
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
                                    .child(entity.name.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .when(is_artist, |el| el.text_center())
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(entity.subtitle.clone()),
                            ),
                    );
                }

                section = section.child(grid);
            }

            page = page.child(section);
        }

        page.into_any_element()
    }
}

impl Render for MoodsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.route_target.clone() {
            RouteTarget::MoodDetail {
                index,
                browse_id,
                params,
                title,
            } => self.render_detail(index, &browse_id, &params, &title, cx),
            _ => self.render_chips_overview(cx),
        }
    }
}

fn mood_cache_key(browse_id: &str, params: &str) -> String {
    format!("{browse_id}|{params}")
}


use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString, Window,
};
use lastwave_core::{
    integrations::feed::genre_browse::fetch_genre_tracks, models::stream_models::PlayableTrack,
    state::AppState,
};

use crate::{
    components::{artwork::ArtworkCache, track_row::TrackRow},
    state::{AppHandle, RouteTarget, ToastSeverity, TrackSummary},
    theme::{icon_box, lerp_rgba, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

#[derive(Clone, Copy, Debug)]
struct GenreDef {
    id: &'static str,
    name: &'static str,
    tag_query: &'static str,
    subtitle: &'static str,
    color_hex: u32,
}

const CURATED_GENRES: &[GenreDef] = &[
    GenreDef {
        id: "pop",
        name: "Pop",
        tag_query: "pop",
        subtitle: "Modern chart hits & anthems",
        color_hex: 0xC4466E,
    },
    GenreDef {
        id: "hip-hop",
        name: "Hip-Hop",
        tag_query: "hip hop",
        subtitle: "Beats, bars & modern rap",
        color_hex: 0xC45A2A,
    },
    GenreDef {
        id: "rock",
        name: "Rock",
        tag_query: "rock",
        subtitle: "Guitars, alt & classic rock",
        color_hex: 0xB83232,
    },
    GenreDef {
        id: "rnb",
        name: "R&B",
        tag_query: "r&b",
        subtitle: "Smooth vocals & late-night grooves",
        color_hex: 0x6A42B8,
    },
    GenreDef {
        id: "electronic",
        name: "Electronic",
        tag_query: "electronic",
        subtitle: "House, synth, bass & club cuts",
        color_hex: 0x247BA0,
    },
    GenreDef {
        id: "lofi",
        name: "Lo-Fi",
        tag_query: "lo-fi",
        subtitle: "Dusty beats to study & unwind",
        color_hex: 0x3A8A8A,
    },
    GenreDef {
        id: "indie",
        name: "Indie",
        tag_query: "indie",
        subtitle: "Dream pop, alt & underground picks",
        color_hex: 0x4A5AC4,
    },
    GenreDef {
        id: "jazz",
        name: "Jazz",
        tag_query: "jazz",
        subtitle: "Blue notes, brass & smoky quartets",
        color_hex: 0xA6751A,
    },
    GenreDef {
        id: "classical",
        name: "Classical",
        tag_query: "classical",
        subtitle: "Orchestral, chamber & solo piano",
        color_hex: 0x5A4AA8,
    },
    GenreDef {
        id: "metal",
        name: "Metal",
        tag_query: "metal",
        subtitle: "Heavy riffs & high-energy anthems",
        color_hex: 0x5E2B2B,
    },
    GenreDef {
        id: "soul",
        name: "Soul & Funk",
        tag_query: "soul",
        subtitle: "Warm horns, grooves & Motown classics",
        color_hex: 0xB5651D,
    },
    GenreDef {
        id: "ambient",
        name: "Ambient",
        tag_query: "ambient",
        subtitle: "Atmospheric soundscapes & deep focus",
        color_hex: 0x2E8A5A,
    },
    GenreDef {
        id: "folk",
        name: "Folk & Acoustic",
        tag_query: "folk",
        subtitle: "Warm strings & intimate storytelling",
        color_hex: 0x4E7A4E,
    },
    GenreDef {
        id: "latin",
        name: "Latin",
        tag_query: "latin",
        subtitle: "Reggaeton, salsa & Latin pop",
        color_hex: 0xC4492A,
    },
    GenreDef {
        id: "kpop",
        name: "K-Pop",
        tag_query: "k-pop",
        subtitle: "Seoul pop, choreography & hooks",
        color_hex: 0x9E4296,
    },
];

/// Genres explorer view (1:1 port of `src/ui/genres/{GenresPage,GenreDetailPage}.svelte`).
pub struct GenresView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub route_target: RouteTarget,
    tracks_by_genre: HashMap<String, Vec<TrackSummary>>,
    loading: bool,
    load_seq: u64,
}

impl GenresView {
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
            tracks_by_genre: HashMap::new(),
            loading: false,
            load_seq: 0,
        }
    }

    pub fn open_target(&mut self, target: RouteTarget, cx: &mut Context<Self>) {
        self.route_target = target.clone();
        if let RouteTarget::GenreDetail { id, title } = target {
            if !self.tracks_by_genre.contains_key(&id) {
                self.load_genre(&id, &title, false, cx);
            } else {
                self.loading = false;
            }
        } else {
            self.loading = false;
        }
        cx.notify();
    }

    fn load_genre(&mut self, genre_id: &str, title: &str, force: bool, cx: &mut Context<Self>) {
        if !force && self.tracks_by_genre.contains_key(genre_id) {
            return;
        }

        self.load_seq = self.load_seq.wrapping_add(1);
        let seq = self.load_seq;
        self.loading = true;

        let tag_query = find_genre_def(genre_id)
            .map(|g| g.tag_query.to_string())
            .unwrap_or_else(|| {
                if !title.trim().is_empty() {
                    title.trim().to_string()
                } else {
                    genre_id.to_string()
                }
            });

        let id_owned = genre_id.to_string();
        let feed_repo = Arc::clone(&self.app_state.feed_repo);
        let tube = Arc::clone(&self.app_state.tube);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let generated = feed_repo.generate_for_tag(&tag_query, 25).await;
            let mut list: Vec<TrackSummary> = generated.iter().map(TrackSummary::from).collect();

            if list.is_empty() {
                let browsed = fetch_genre_tracks(&tube, &tag_query).await;
                list = browsed.iter().map(TrackSummary::from).collect();
            }

            let _ = this.update(cx, |view, cx| {
                if view.load_seq != seq {
                    return;
                }
                view.tracks_by_genre.insert(id_owned, list);
                view.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn play_genre_tracks(
        &self,
        tracks: &[TrackSummary],
        start_index: usize,
        label: &str,
        shuffled: bool,
    ) {
        if tracks.is_empty() {
            return;
        }
        let pb = Arc::clone(&self.app_state.playback);
        let playables: Vec<PlayableTrack> = tracks.iter().map(TrackSummary::to_playable).collect();
        let label_owned = label.to_string();
        tokio::spawn(async move {
            pb.play_queue(playables, start_index, &label_owned, shuffled, true)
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

    fn render_grid(&self, viewport_w: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let radius = (theme.radius + 4.0).max(12.0);
        let white: gpui::Rgba = gpui::rgb(0xffffff).into();
        let dark_base: gpui::Rgba = gpui::rgb(0x111111).into();
        let side_pad = if viewport_w >= 768.0 { 32.0 } else { 24.0 };
        let cols = if viewport_w >= 1024.0 {
            3
        } else if viewport_w >= 640.0 {
            2
        } else {
            1
        };

        div()
            .id("genres-scroll")
            .size_full()
            .min_h_0().scroll_y("scroll:views/genres.rs:290")
            .px(px(side_pad))
            .pt(px(16.0))
            .pb(px(40.0))
            .flex()
            .flex_col()
            .gap_5()
            .child(
                crate::components::typography::PageHeader::new(theme, "Moods & Genres")
                    .subtitle("Browse curated radio stations and soundscapes")
                    .actions(
                        crate::components::controls::LwButton::new("genres-open-moods", theme)
                            .ghost()
                            .small()
                            .label("Moods & Activities")
                            .child(icon_box(
                                theme.icon(WaveIcon::ArrowRight),
                                IconSize::Sm,
                                theme.text_secondary,
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Moods, cx);
                            })),
                    ),
            )
            .child(div().grid().grid_cols(cols).gap_4().children(
                CURATED_GENRES.iter().enumerate().map(|(idx, genre)| {
                    let base_tint: gpui::Rgba = gpui::rgb(genre.color_hex).into();
                    let card_bg = gpui::linear_gradient(
                        135.0,
                        gpui::linear_color_stop(base_tint, 0.0),
                        gpui::linear_color_stop(dark_base, 1.0),
                    );
                    let cached_count = self
                        .tracks_by_genre
                        .get(genre.id)
                        .map(Vec::len)
                        .unwrap_or(0);
                    let subtitle_text = if cached_count > 0 {
                        format!("{} · {} tracks", genre.subtitle, cached_count)
                    } else {
                        genre.subtitle.to_string()
                    };
                    let g_id = genre.id.to_string();
                    let g_name = genre.name.to_string();
                    let hover_border = with_alpha(white, 0.45);

                    div()
                        .id(SharedString::from(format!("genre-card-{idx}")))
                        .relative()
                        .overflow_hidden()
                        .h(px(128.0))
                        .p_5()
                        .rounded(px(radius))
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
                                    this.app_handle.open_genre(g_id.clone(), g_name.clone(), cx);
                                } else {
                                    this.open_target(
                                        RouteTarget::GenreDetail {
                                            id: g_id.clone(),
                                            title: g_name.clone(),
                                        },
                                        cx,
                                    );
                                }
                            }),
                        )
                        .child(
                            // Soft top-left highlight wash
                            div()
                                .absolute()
                                .top(px(-30.0))
                                .left(px(-30.0))
                                .size(px(160.0))
                                .rounded_full()
                                .bg(with_alpha(base_tint, 0.55)),
                        )
                        .child(
                            div()
                                .relative()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(white)
                                .child(genre.name),
                        )
                        .child(
                            div()
                                .relative()
                                .line_clamp(2)
                                .text_size(px(12.5))
                                .text_color(with_alpha(white, 0.80))
                                .child(subtitle_text),
                        )
                }),
            ))
            .into_any_element()
    }

    fn render_detail(&self, id: &str, title: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let def = find_genre_def(id);
        let display_title = def
            .map(|d| d.name.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if title.trim().is_empty() {
                    id.to_string()
                } else {
                    title.to_string()
                }
            });
        let subtitle = def
            .map(|d| d.subtitle)
            .unwrap_or("Curated genre radio station");
        let tint_hex = def.map(|d| d.color_hex).unwrap_or(0x6D28D9);
        let tint: gpui::Rgba = gpui::rgb(tint_hex).into();
        let white: gpui::Rgba = gpui::rgb(0xffffff).into();
        let hero_bg = lerp_rgba(tint, gpui::rgb(0x111116).into(), 0.42);

        let tracks = self.tracks_by_genre.get(id).cloned().unwrap_or_default();

        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(PlayableTrack::media_id);
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();

        let tracks_play_all = tracks.clone();
        let tracks_shuffle = tracks.clone();
        let title_play = display_title.clone();
        let title_shuf = display_title.clone();
        let id_refresh = id.to_string();
        let title_refresh = display_title.clone();

        let mut page = div()
            .id("genres-scroll")
            .size_full()
            .min_h_0()
            .scroll_y("scroll:views/genres.rs:454")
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
                    .child(
                        LwButton::new("genre-back", theme)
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
                                    .child("All Genres"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.app_handle.0.is_some() {
                                    this.app_handle.navigate(Route::Genres, cx);
                                } else {
                                    this.open_target(RouteTarget::None, cx);
                                }
                            })),
                    )
                    .child(
                        LwButton::new("genre-refresh", theme)
                            .ghost()
                            .label(if self.loading {
                                "Loading..."
                            } else {
                                "Refresh"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_genre(&id_refresh, &title_refresh, true, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .w_full()
                    .p_6()
                    .rounded(px((theme.radius + 6.0).max(16.0)))
                    .bg(hero_bg)
                    .border_1()
                    .border_color(with_alpha(white, 0.14))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .absolute()
                            .top(px(-50.0))
                            .left(px(-30.0))
                            .size(px(240.0))
                            .rounded_full()
                            .bg(with_alpha(tint, 0.45)),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(with_alpha(white, 0.80))
                            .child("GENRE RADIO"),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(30.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(white)
                            .child(display_title.clone()),
                    )
                    .child(
                        div()
                            .relative()
                            .text_size(px(13.0))
                            .text_color(with_alpha(white, 0.82))
                            .child(if tracks.is_empty() && self.loading {
                                format!("{subtitle} · Loading station…")
                            } else {
                                format!("{subtitle} · {} tracks", tracks.len())
                            }),
                    )
                    .when(!tracks.is_empty(), |el| {
                        el.child(
                            div()
                                .relative()
                                .pt_2()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(
                                    LwButton::new("genre-play-all", theme)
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
                                                .child("Play All"),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.play_genre_tracks(
                                                &tracks_play_all,
                                                0,
                                                &title_play,
                                                false,
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    LwButton::new("genre-shuffle", theme)
                                        .ghost()
                                        .label("Shuffle")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.play_genre_tracks(
                                                &tracks_shuffle,
                                                0,
                                                &title_shuf,
                                                true,
                                            );
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            );

        if self.loading && tracks.is_empty() {
            let skel = with_alpha(theme.border, 0.55);
            page = page.child(div().flex().flex_col().gap_2().children((0..8).map(|_| {
                div()
                    .h(px(52.0))
                    .w_full()
                    .rounded(px(theme.radius))
                    .bg(skel)
            })));
            return page.into_any_element();
        }

        if tracks.is_empty() {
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
                            .child(format!("No tracks found for {display_title}")),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Check your internet connection and click Refresh to load this genre station."),
                    ),
            );
            return page.into_any_element();
        }

        let view_entity = cx.entity().downgrade();
        let all_tracks = Rc::new(tracks);
        let station_label = display_title;
        let row_theme = theme.clone();
        let artwork = self.artwork.clone();
        let app_handle = self.app_handle.clone();
        page = page.child(crate::components::virtual_rows::virtual_rows(
            all_tracks.len(),
            54.0,
            gpui::rems(0.125),
            move |range, _, _| {
                range
                    .map(|idx| {
                        let track = all_tracks[idx].clone();
                        let is_cur = current_id.as_deref() == Some(track.id.as_str());
                        let is_liked = liked_keys.contains(&track.queue_key());
                        let list_for_play = all_tracks.clone();
                        let label_for_play = station_label.clone();
                        let view_for_play = view_entity.clone();
                        let view_for_like = view_entity.clone();

                        TrackRow::new(
                            "genre-track",
                            idx,
                            track,
                            row_theme.clone(),
                            artwork.clone(),
                            app_handle.clone(),
                        )
                        .is_current(is_cur)
                        .is_playing(is_cur && is_playing)
                        .is_liked(is_liked)
                        .on_play(move |_, _, cx| {
                            if let Some(ent) = view_for_play.upgrade() {
                                let _ = ent.update(cx, |v, cx| {
                                    v.play_genre_tracks(
                                        &list_for_play,
                                        idx,
                                        &label_for_play,
                                        false,
                                    );
                                    cx.notify();
                                });
                            }
                        })
                        .on_toggle_like(move |t, _, cx| {
                            if let Some(ent) = view_for_like.upgrade() {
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

        page.into_any_element()
    }
}

impl Render for GenresView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.route_target.clone() {
            RouteTarget::GenreDetail { id, title } => self.render_detail(&id, &title, cx),
            _ => self.render_grid(f32::from(window.viewport_size().width), cx),
        }
    }
}

fn find_genre_def(id: &str) -> Option<&'static GenreDef> {
    let clean = id.trim();
    CURATED_GENRES.iter().find(|g| {
        g.id.eq_ignore_ascii_case(clean)
            || g.name.eq_ignore_ascii_case(clean)
            || g.tag_query.eq_ignore_ascii_case(clean)
    })
}

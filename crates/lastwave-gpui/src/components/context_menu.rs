use crate::components::ScrollSurface as _;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, Context, Entity, FontWeight, MouseButton, Pixels, Point, Window,
};
use lastwave_core::{
    extractor::innertube_api::YouTubePlaylistSummary,
    state::AppState,
    storage::{download_manager::DownloadTrackRequest, playlists::SavedPlaylist},
};

use crate::{
    bridge::AppDownloadStreamResolver,
    components::artwork::ArtworkCache,
    state::{AppHandle, ContextMenuOrigin, ContextMenuState, ModalKind, ToastSeverity},
    theme::{AppTheme, GlassElevation, WaveIcon},
};

pub struct ContextMenuOverlay {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub state: Option<ContextMenuState>,
    pub show_playlist_submenu: bool,
    pub remote_playlists: Vec<YouTubePlaylistSummary>,
    /// Keyboard-highlighted row (Up/Down/Enter), in render order.
    selected: Option<usize>,
    open_seq: u64,
    /// Row actions collected during the last render, so Enter can run the
    /// highlighted one.
    actions: RefCell<Vec<MenuAction>>,
}

type MenuAction = Rc<dyn Fn(&mut ContextMenuOverlay, &mut Window, &mut Context<ContextMenuOverlay>)>;

impl ContextMenuOverlay {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            theme,
            app_state,
            app_handle,
            artwork,
            state: None,
            show_playlist_submenu: false,
            remote_playlists: Vec::new(),
            selected: None,
            open_seq: 0,
            actions: RefCell::new(Vec::new()),
        }
    }

    /// Up/Down move the highlight, Enter runs it. Returns whether the key
    /// was consumed.
    pub fn handle_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.state.is_none() {
            return false;
        }
        let count = self.actions.borrow().len();
        if count == 0 {
            return false;
        }
        match key {
            "down" => {
                self.selected = Some(self.selected.map_or(0, |i| (i + 1) % count));
            }
            "up" => {
                self.selected = Some(self.selected.map_or(count - 1, |i| (i + count - 1) % count));
            }
            "enter" => {
                let action = self
                    .selected
                    .and_then(|i| self.actions.borrow().get(i).cloned());
                if let Some(action) = action {
                    action(self, window, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub fn open(&mut self, next: ContextMenuState, cx: &mut Context<Self>) {
        self.state = Some(next);
        self.show_playlist_submenu = false;
        self.selected = None;
        self.open_seq = self.open_seq.wrapping_add(1);
        if self.app_state.tube.connection().connected && self.remote_playlists.is_empty() {
            let tube = Arc::clone(&self.app_state.tube);
            cx.spawn(async move |this, cx| {
                let lists = tube.fetch_account_playlists().await;
                let _ = this.update(cx, |menu, cx| {
                    menu.remote_playlists = lists;
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.state.is_some() {
            self.state = None;
            self.show_playlist_submenu = false;
            cx.notify();
        }
    }

    fn menu_item(
        &self,
        id: &'static str,
        label: &str,
        accent_color: Option<gpui::Rgba>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let text_color = accent_color.unwrap_or(theme.text_primary);
        let on_click: MenuAction = Rc::new(on_click);
        let index = {
            let mut actions = self.actions.borrow_mut();
            actions.push(Rc::clone(&on_click));
            actions.len() - 1
        };
        let highlighted = self.selected == Some(index);
        // .lw-menu-row: min-height 32, 6/10/6/12 padding, 10px radius, 14px.
        div()
            .id(id)
            .w_full()
            .min_h(px(32.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .py(px(6.0))
            .rounded(px((theme.radius_menu - 4.0).max(0.0)))
            .cursor_pointer()
            .when(highlighted, |el| el.bg(hover_bg))
            .hover(move |s| s.bg(hover_bg))
            .text_size(px(14.0))
            .line_height(gpui::DefiniteLength::Fraction(1.3))
            .text_color(text_color)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
            .child(label.to_string())
    }
}

impl Render for ContextMenuOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(menu) = self.state.clone() else {
            return div().into_any_element();
        };
        self.actions.borrow_mut().clear();

        let theme = &self.theme;
        let track = menu.track.clone();
        let track_key = track.queue_key();
        let is_liked = self.app_state.playlists.liked_key_set().contains(&track_key);
        let is_downloaded = self
            .app_state
            .downloads
            .is_downloaded(&track.title, &track.artist);
        let dl_key = lastwave_core::storage::download_manager::DownloadManager::key_of(
            &track.title,
            &track.artist,
        );

        let viewport = window.viewport_size();
        let menu_w = px(264.0);
        let menu_h = px(360.0);
        let pos: Point<Pixels> = menu.position;
        let left = if pos.x + menu_w + px(12.0) > viewport.width {
            (viewport.width - menu_w - px(12.0)).max(px(8.0))
        } else {
            pos.x.max(px(8.0))
        };
        let top = if pos.y + menu_h + px(12.0) > viewport.height {
            (viewport.height - menu_h - px(12.0)).max(px(8.0))
        } else {
            pos.y.max(px(8.0))
        };

        let local_playlists: Vec<SavedPlaylist> = self
            .app_state
            .playlists
            .all()
            .into_iter()
            .filter(|p| p.mode == "custom" || p.mode == "library")
            .collect();

        let t_play = track.clone();
        let t_next = track.clone();
        let t_queue = track.clone();
        let t_radio = track.clone();
        let t_like = track.clone();
        let t_dl = track.clone();
        let t_album = track.clone();
        let t_artist = track.clone();
        let t_props = track.clone();
        let t_new_pl = track.clone();

        let origin = menu.origin.clone();

        // .lw-flyout-surface: 264px wide, 4px padding, 14px radius, acrylic edge.
        let mut panel = div()
            .id("context-menu-panel")
            .occlude()
            .absolute()
            .left(left)
            .top(top)
            .w(menu_w)
            .p(px(4.0))
            .rounded(px(theme.radius_menu))
            .bg(theme.glass(GlassElevation::Popover).fill)
            .border_1()
            .border_color(theme.glass(GlassElevation::Popover).border)
            .shadow_md()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(self.menu_item(
                "ctx-play-now",
                "Play now",
                None,
                move |this, _, cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    let playable = t_play.to_playable();
                    tokio::spawn(async move {
                        pb.play(playable, "Track", false).await;
                    });
                    this.close(cx);
                },
                cx,
            ))
            .child(self.menu_item(
                "ctx-play-next",
                "Play next",
                None,
                move |this, _, cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    let playable = t_next.to_playable();
                    tokio::spawn(async move {
                        pb.play_next(playable).await;
                    });
                    this.app_handle.show_toast(
                        ToastSeverity::Info,
                        format!("Playing \"{}\" next", t_next.title),
                        None,
                        cx,
                    );
                    this.close(cx);
                },
                cx,
            ))
            .child(self.menu_item(
                "ctx-add-queue",
                "Add to queue",
                None,
                move |this, _, cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    let playable = t_queue.to_playable();
                    tokio::spawn(async move {
                        pb.add_to_queue(playable).await;
                    });
                    this.app_handle.show_toast(
                        ToastSeverity::Info,
                        format!("Added \"{}\" to queue", t_queue.title),
                        None,
                        cx,
                    );
                    this.close(cx);
                },
                cx,
            ))
            .child(self.menu_item(
                "ctx-start-radio",
                "Start radio",
                None,
                move |this, _, cx| {
                    let pb = Arc::clone(&this.app_state.playback);
                    let playable = t_radio.to_playable();
                    tokio::spawn(async move {
                        pb.play(playable, "Radio", true).await;
                    });
                    this.close(cx);
                },
                cx,
            ))
            .child(div().h(px(1.0)).my_1().bg(theme.border))
            .child(self.menu_item(
                "ctx-toggle-like",
                if is_liked {
                    "Remove from Liked"
                } else {
                    "Add to Liked Songs"
                },
                if is_liked { Some(theme.accent) } else { None },
                move |this, _, cx| {
                    let now_liked = this.app_state.playlists.toggle_liked(t_like.to_stored());
                    this.app_handle.refresh_playlist_views(cx);
                    if !t_like.video_id.is_empty() && this.app_state.tube.connection().connected {
                        let tube = Arc::clone(&this.app_state.tube);
                        let vid = t_like.video_id.clone();
                        tokio::spawn(async move {
                            if now_liked {
                                let _ = tube.like_video(&vid).await;
                            } else {
                                let _ = tube.remove_video_like(&vid).await;
                            }
                        });
                    }
                    this.app_handle.show_toast(
                        ToastSeverity::Success,
                        if now_liked {
                            "Added to Liked Songs"
                        } else {
                            "Removed from Liked Songs"
                        },
                        None,
                        cx,
                    );
                    this.close(cx);
                },
                cx,
            ))
            .child(self.menu_item(
                "ctx-add-playlist",
                &format!(
                    "Add to playlist {}",
                    theme.icon(if self.show_playlist_submenu {
                        WaveIcon::ChevronDown
                    } else {
                        WaveIcon::ChevronRight
                    })
                ),
                None,
                |this, _, cx| {
                    this.show_playlist_submenu = !this.show_playlist_submenu;
                    cx.notify();
                },
                cx,
            ));

        if self.show_playlist_submenu {
            let hover_bg = theme.surface_hover;
            let mut sub = div()
                .mx_2()
                .mb_1()
                .p_1()
                .rounded(px(6.0))
                .bg(theme.bg_base)
                .border_1()
                .border_color(theme.border)
                .max_h(px(180.0))
                .id("ctx-playlist-submenu")
                .min_h_0().scroll_y("scroll:components/context_menu.rs:320")
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .id("ctx-pl-new")
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.app_handle.open_modal(
                                    ModalKind::CreatePlaylist {
                                        initial_track: Some(t_new_pl.clone()),
                                    },
                                    cx,
                                );
                                this.close(cx);
                            }),
                        )
                        .child("+ Create new playlist…"),
                );

            for pl in local_playlists {
                let pl_id = pl.id;
                let pl_title = pl.title.clone();
                let t_add = track.clone();
                sub = sub.child(
                    div()
                        .id(("ctx-pl-local", pl_id as usize))
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .text_xs()
                        .text_color(theme.text_primary)
                        .truncate()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.app_state.playlists.add_track(pl_id, t_add.to_stored());
                                this.app_handle.refresh_playlist_views(cx);
                                this.app_handle.show_toast(
                                    ToastSeverity::Success,
                                    format!("Added to \"{pl_title}\""),
                                    None,
                                    cx,
                                );
                                this.close(cx);
                            }),
                        )
                        .child(pl.title),
                );
            }

            for (idx, rpl) in self.remote_playlists.iter().enumerate() {
                if rpl.id.is_empty() || rpl.id == "LM" {
                    continue;
                }
                let rid = rpl.id.clone();
                let rtitle = rpl.title.clone();
                let vid = track.video_id.clone();
                sub = sub.child(
                    div()
                        .id(("ctx-pl-yt", idx))
                        .px_2()
                        .py_1()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .text_xs()
                        .text_color(theme.text_secondary)
                        .truncate()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if vid.is_empty() {
                                    this.app_handle.show_toast(
                                        ToastSeverity::Warning,
                                        "Only YouTube tracks can be added to YT playlists",
                                        None,
                                        cx,
                                    );
                                    this.close(cx);
                                    return;
                                }
                                let tube = Arc::clone(&this.app_state.tube);
                                let rid_c = rid.clone();
                                let vid_c = vid.clone();
                                let rtitle_c = rtitle.clone();
                                let handle = this.app_handle.clone();
                                cx.spawn(async move |_this, cx| {
                                    let ok =
                                        tube.add_videos_to_remote_playlist(&rid_c, &[vid_c]).await;
                                    let _ = cx.update(|cx| {
                                        if ok {
                                            handle.show_toast(
                                                ToastSeverity::Success,
                                                format!("Added to \"{rtitle_c}\" (YT)"),
                                                None,
                                                cx,
                                            );
                                        } else {
                                            handle.show_toast(
                                                ToastSeverity::Error,
                                                format!("Could not add to \"{rtitle_c}\" (YT)"),
                                                Some(
                                                    "Check your YouTube Music connection"
                                                        .to_string(),
                                                ),
                                                cx,
                                            );
                                        }
                                    });
                                })
                                .detach();
                                this.close(cx);
                            }),
                        )
                        .child(format!("YT · {}", rpl.title)),
                );
            }

            panel = panel.child(sub);
        }

        panel = panel
            .child(self.menu_item(
                "ctx-download",
                if is_downloaded {
                    "Delete offline copy"
                } else {
                    "Download offline"
                },
                None,
                move |this, _, cx| {
                    if is_downloaded {
                        this.app_state.downloads.delete(&dl_key);
                        this.app_handle.show_toast(
                            ToastSeverity::Info,
                            "Deleted offline copy",
                            None,
                            cx,
                        );
                    } else {
                        let resolver = AppDownloadStreamResolver::from_state(&this.app_state);
                        let downloads = Arc::clone(&this.app_state.downloads);
                        let req = DownloadTrackRequest {
                            title: t_dl.title.clone(),
                            artist: t_dl.artist.clone(),
                            album: t_dl.album.clone(),
                            artwork_url: t_dl.artwork_url.clone().unwrap_or_default(),
                            year: String::new(),
                            video_id: t_dl.video_id.clone(),
                        };
                        tokio::spawn(async move {
                            downloads.download_track(&resolver, req).await;
                        });
                        this.app_handle.show_toast(
                            ToastSeverity::Info,
                            format!("Downloading \"{}\"", t_dl.title),
                            None,
                            cx,
                        );
                    }
                    this.close(cx);
                },
                cx,
            ))
            .child(div().h(px(1.0)).my_1().bg(theme.border))
            .when(!track.album.is_empty() || track.album_id.is_some(), |el| {
                el.child(self.menu_item(
                    "ctx-go-album",
                    "Go to Album",
                    None,
                    move |this, _, cx| {
                        let id = t_album.album_id.clone().unwrap_or_default();
                        let title = t_album.album.clone();
                        let artist = t_album.artist.clone();
                        let art = t_album.artwork_url.clone();
                        if !id.is_empty() {
                            this.app_handle.open_album(id, title, artist, art, cx);
                        } else {
                            let query = format!("{} {}", t_album.album, t_album.artist);
                            this.app_handle.open_search(query.trim(), cx);
                        }
                        this.close(cx);
                    },
                    cx,
                ))
            })
            .when(!track.artist.is_empty(), |el| {
                el.child(self.menu_item(
                    "ctx-go-artist",
                    "Go to Artist",
                    None,
                    move |this, _, cx| {
                        let name = t_artist.artist.trim().to_string();
                        this.app_handle
                            .open_artist(format!("name:{name}"), name, None, cx);
                        this.close(cx);
                    },
                    cx,
                ))
            })
            .child(self.menu_item(
                "ctx-properties",
                "Track Properties",
                None,
                move |this, _, cx| {
                    this.app_handle
                        .open_modal(ModalKind::TrackProperties(t_props.clone()), cx);
                    this.close(cx);
                },
                cx,
            ));

        match origin {
            ContextMenuOrigin::Queue { index } => {
                panel =
                    panel
                        .child(div().h(px(1.0)).my_1().bg(theme.border))
                        .child(self.menu_item(
                            "ctx-remove-queue",
                            "Remove from queue",
                            Some(theme.danger),
                            move |this, _, cx| {
                                let pb = Arc::clone(&this.app_state.playback);
                                tokio::spawn(async move {
                                    pb.remove_at(index).await;
                                });
                                this.close(cx);
                            },
                            cx,
                        ));
            }
            ContextMenuOrigin::Playlist {
                playlist_id,
                remote_id,
                index: _,
            } => {
                let rm_key = track.to_stored().key();
                let vid = track.video_id.clone();
                panel = panel
                    .child(div().h(px(1.0)).my_1().bg(theme.border))
                    .child(self.menu_item(
                        "ctx-remove-playlist",
                        "Remove from playlist",
                        Some(theme.danger),
                        move |this, _, cx| {
                            if let Some(rid) = remote_id.clone() {
                                if !vid.is_empty() {
                                    let tube = Arc::clone(&this.app_state.tube);
                                    let vid_c = vid.clone();
                                    let handle = this.app_handle.clone();
                                    cx.spawn(async move |_this, cx| {
                                        // Resolve the playlist's setVideoId for this track;
                                        // YouTube needs it to remove the entry.
                                        let owned = tube
                                            .fetch_owned_playlist_items(&rid, false)
                                            .await;
                                        let set_id = owned
                                            .items
                                            .iter()
                                            .find(|item| item.video_id == vid_c)
                                            .map(|item| item.set_video_id.clone())
                                            .unwrap_or_default();
                                        let ok = if set_id.is_empty() {
                                            false
                                        } else {
                                            tube.remove_videos_from_remote_playlist(
                                                &rid,
                                                &[(set_id, vid_c)],
                                            )
                                            .await
                                        };
                                        let _ = cx.update(|cx| {
                                            if ok {
                                                handle.show_toast(
                                                    ToastSeverity::Success,
                                                    "Removed from YouTube playlist",
                                                    None,
                                                    cx,
                                                );
                                            } else {
                                                handle.show_toast(
                                                    ToastSeverity::Error,
                                                    "Could not remove from YouTube playlist",
                                                    Some(
                                                        "The track was not found in the remote playlist"
                                                            .to_string(),
                                                    ),
                                                    cx,
                                                );
                                            }
                                        });
                                    })
                                    .detach();
                                }
                            } else {
                                this.app_state.playlists.remove_track(playlist_id, &rm_key);
                                this.app_handle.refresh_playlist_views(cx);
                            }
                            this.close(cx);
                        },
                        cx,
                    ));
            }
            ContextMenuOrigin::General => {}
        }

        div()
            .id("context-menu-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(menu_enter(panel, ("ctx-menu-open", self.open_seq as usize), top))
            .into_any_element()
    }
}

/// Menu open motion: a quick fade with a 6px settle, finished in 140ms so it
/// reads as responsive; no frames are requested once it completes.
pub fn menu_enter(
    panel: impl IntoElement + gpui::Styled + 'static,
    id: impl Into<gpui::ElementId>,
    top: Pixels,
) -> gpui::AnyElement {
    use gpui::AnimationExt as _;
    let Some(d) = crate::components::motion::dur(140) else {
        return panel.into_any_element();
    };
    panel
        .with_animation(
            id,
            gpui::Animation::new(d).with_easing(gpui::ease_out_quint()),
            move |el, t| el.opacity(t).top(top - px(6.0 * (1.0 - t))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrackSummary;
    use std::cell::Cell;
    use std::rc::Rc;

    #[gpui::test]
    fn open_context_menu_blocks_hover_and_clicks_behind_it(cx: &mut gpui::TestAppContext) {
        struct Shell {
            menu: Entity<ContextMenuOverlay>,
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
                    .child(
                        div()
                            .id("behind-ctx-target")
                            .size_full()
                            .on_hover(move |hovered, _, _| behind_hovered.set(*hovered))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                behind_clicks.set(behind_clicks.get() + 1);
                            }),
                    )
                    .child(self.menu.clone())
            }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let root = std::env::temp_dir().join(format!(
            "lw_ctx_occlude_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let behind_hovered = Rc::new(Cell::new(false));
        let behind_clicks = Rc::new(Cell::new(0));
        let (shell, cx) = cx.add_window_view(|_, cx| {
            gpui_component::init(cx);
            let state = Arc::new(AppState::new(root.clone()));
            let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
            let menu = cx.new(|cx| {
                ContextMenuOverlay::new(
                    AppTheme::midnight(),
                    state,
                    AppHandle::default(),
                    artwork,
                    cx,
                )
            });
            Shell {
                menu,
                behind_hovered: behind_hovered.clone(),
                behind_clicks: behind_clicks.clone(),
            }
        });
        cx.simulate_resize(gpui::size(px(900.0), px(600.0)));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let menu_pos = gpui::point(px(120.0), px(120.0));
        cx.simulate_mouse_move(menu_pos, None, Default::default());
        assert!(behind_hovered.get());

        let menu = shell.read_with(cx, |s, _| s.menu.clone());
        menu.update(cx, |m, cx| {
            m.open(
                ContextMenuState {
                    track: TrackSummary {
                        id: "k1".into(),
                        video_id: "v1".into(),
                        title: "Song".into(),
                        artist: "Artist".into(),
                        ..Default::default()
                    },
                    position: menu_pos,
                    origin: ContextMenuOrigin::General,
                },
                cx,
            );
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        // Hovering or clicking inside the context menu panel must not reach behind.
        cx.simulate_mouse_move(gpui::point(px(140.0), px(130.0)), None, Default::default());
        assert!(!behind_hovered.get());
        cx.simulate_click(gpui::point(px(124.0), px(124.0)), Default::default());
        assert_eq!(behind_clicks.get(), 0);

        // Clicking outside on the backdrop dismisses the menu without clicking behind.
        cx.simulate_click(gpui::point(px(800.0), px(500.0)), Default::default());
        assert_eq!(behind_clicks.get(), 0);
        assert!(menu.read_with(cx, |m, _| m.state.is_none()));

        let _ = std::fs::remove_dir_all(root);
    }
}

use crate::components::controls::LwButton;
use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Entity, FontWeight, MouseButton,
    SharedString, Subscription, UniformListScrollHandle, Window,
};
use gpui_component::input::{InputEvent, InputState, TextInput};
use lastwave_core::{
    models::stream_models::PlayableTrack,
    state::AppState,
    storage::{
        download_manager::{DownloadSnapshot, DownloadStatus, DownloadTrackRequest},
        library_index::{
            group_library_albums, group_library_artists, merge_library_tracks, LibraryAlbum,
            LibraryArtist,
        },
        local_music_library::LocalMusicLibrary,
        playlists::{SavedPlaylist, StoredTrack},
    },
};

use crate::{
    bridge::AppDownloadStreamResolver,
    components::{
        artwork::{artwork_tile, ArtworkCache},
        media_card::MediaCard,
        painter::{font_with, tracked_text},
        track_row::TrackRow,
    },
    state::{AppHandle, ModalKind, PlaylistSource, ToastSeverity, TrackSummary},
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
    views::navigation::Route,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibraryTab {
    Songs,
    Albums,
    Artists,
    Playlists,
    Downloads,
    Folders,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
enum LibrarySort {
    Default,
    Title,
    Artist,
    Album,
    Duration,
}

#[allow(dead_code)]
impl LibrarySort {
    fn label(self) -> &'static str {
        match self {
            Self::Default => "Added / Default",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Duration => "Duration",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Default => Self::Title,
            Self::Title => Self::Artist,
            Self::Artist => Self::Album,
            Self::Album => Self::Duration,
            Self::Duration => Self::Default,
        }
    }
}

/// Library view (1:1 port of `src/ui/library/{LibraryPage,LibraryFolders}.svelte`).
pub struct LibraryView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub tab: LibraryTab,
    _filter_input: Entity<InputState>,
    folder_input: Entity<InputState>,
    filter_query: String,
    sort_by: LibrarySort,
    sort_asc: bool,
    tracks: Vec<TrackSummary>,
    albums: Vec<LibraryAlbum<StoredTrack>>,
    artists: Vec<LibraryArtist<StoredTrack>>,
    playlists: Vec<SavedPlaylist>,
    downloads: Arc<DownloadSnapshot>,
    index_request: u64,
    download_sizes: HashMap<String, u64>,
    folders: Vec<String>,
    loading_index: bool,
    scanning_folders: bool,
    scan_status: Option<String>,
    /// Deferred until the Library route is first opened.
    initialized: bool,
    /// Rows and the shared play queue for the virtualized Songs list,
    /// rebuilt once per render instead of once per row.
    songs_rows: Arc<Vec<TrackSummary>>,
    songs_queue: Arc<Vec<PlayableTrack>>,
    songs_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl LibraryView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Filter songs, albums, artists..."));
        let folder_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste folder path (e.g. C:\\Music)...")
        });

        let sub_filter = cx.subscribe_in(
            &filter_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.filter_query = inp.read(cx).value().to_string();
                    cx.notify();
                }
            },
        );
        let sub_folder = cx.subscribe_in(
            &folder_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_folder_from_input(window, cx);
                }
            },
        );

        let downloads = app_state.downloads.snapshot();
        let playlists = app_state.playlists.all();

        let view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            tab: LibraryTab::Songs,
            _filter_input: filter_input,
            folder_input,
            filter_query: String::new(),
            sort_by: LibrarySort::Default,
            sort_asc: true,
            tracks: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            playlists,
            downloads,
            index_request: 0,
            download_sizes: HashMap::new(),
            folders: Vec::new(),
            loading_index: true,
            scanning_folders: false,
            scan_status: None,
            initialized: false,
            songs_rows: Arc::new(Vec::new()),
            songs_queue: Arc::new(Vec::new()),
            songs_scroll: UniformListScrollHandle::new(),
            _subscriptions: vec![sub_filter, sub_folder],
        };
        // Lazy: the index is loaded the first time the Library route opens.
        view
    }

    /// Loads the library index on first activation instead of at startup.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.refresh_library(cx);
    }

    pub fn on_download_progress(
        &mut self,
        snapshot: Arc<DownloadSnapshot>,
        cx: &mut Context<Self>,
    ) {
        if Arc::ptr_eq(&self.downloads, &snapshot) {
            return;
        }
        let reindex = self.downloads.library_revision != snapshot.library_revision;
        self.downloads = snapshot;
        if reindex && self.initialized {
            self.refresh_library(cx);
        }
        if self.tab == LibraryTab::Downloads {
            cx.notify();
        }
    }

    fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.loading_index = true;
        self.index_request = self.index_request.wrapping_add(1);
        let request = self.index_request;
        let state = Arc::clone(&self.app_state);

        cx.spawn(async move |this, cx| {
            let computed = tokio::task::spawn_blocking(move || {
                let all_playlists = state.playlists.all();
                let local_tracks: Vec<StoredTrack> = all_playlists
                    .iter()
                    .filter(|p| p.is_local())
                    .flat_map(|p| p.tracks.iter().cloned())
                    .collect();
                let snapshot = state.downloads.snapshot();
                let downloads = &snapshot.entries;
                let merged = merge_library_tracks(&local_tracks, downloads);
                let albums = group_library_albums(&merged);
                let artists = group_library_artists(&merged);
                let folders = state.db.local_folders();

                let dl_paths: HashSet<String> = downloads
                    .iter()
                    .filter(|d| d.status == DownloadStatus::Done)
                    .filter_map(|d| d.file_path.as_deref())
                    .map(|p| p.replace('\\', "/").to_lowercase())
                    .collect();

                let mut dl_sizes = HashMap::new();
                for d in downloads {
                    if d.status == DownloadStatus::Done {
                        if let Some(ref p) = d.file_path {
                            if let Ok(meta) = std::fs::metadata(p) {
                                dl_sizes.insert(d.key.clone(), meta.len());
                            }
                        }
                    }
                }

                let summaries: Vec<TrackSummary> = merged
                    .iter()
                    .map(|t| {
                        let mut s = TrackSummary::from(t);
                        let norm = t.playback_url.replace('\\', "/").to_lowercase();
                        if !norm.is_empty() && dl_paths.contains(&norm) {
                            s.is_downloaded = true;
                        }
                        s
                    })
                    .collect();

                (summaries, albums, artists, all_playlists, dl_sizes, folders)
            })
            .await;

            if let Ok((summaries, albums, artists, playlists, dl_sizes, folders)) = computed {
                let _ = this.update(cx, |view, cx| {
                    if view.index_request != request {
                        return;
                    }
                    view.tracks = summaries;
                    view.albums = albums;
                    view.artists = artists;
                    view.playlists = playlists;
                    view.download_sizes = dl_sizes;
                    view.folders = folders;
                    view.loading_index = false;
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |view, cx| {
                    if view.index_request != request {
                        return;
                    }
                    view.loading_index = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_folder_native(&mut self, cx: &mut Context<Self>) {
        if self.scanning_folders {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = pick_directory_dialog().await;
            let Some(path) = picked else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.add_folder_path(path, cx);
            });
        })
        .detach();
    }

    fn add_folder_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.folder_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            return;
        }
        self.folder_input.update(cx, |inp, cx| {
            inp.set_value(String::new(), window, cx);
        });
        self.add_folder_path(PathBuf::from(raw), cx);
    }

    fn add_folder_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.scanning_folders {
            return;
        }
        self.scanning_folders = true;
        self.scan_status = Some(format!("Scanning {}…", path.display()));
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        let display_path = path.to_string_lossy().into_owned();

        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                if !path.is_dir() {
                    return Err(format!("Folder does not exist: {}", path.display()));
                }
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                let count = lib.add_folder(&path, &state.playlists, |_| {});
                Ok(count)
            })
            .await;

            match res {
                Ok(Ok(count)) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Success,
                            "Folder added",
                            Some(format!("{count} local tracks indexed")),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.scanning_folders = false;
                        view.scan_status = Some(format!("{count} local songs indexed"));
                        view.refresh_library(cx);
                    });
                }
                Ok(Err(msg)) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Warning,
                            "Could not add folder",
                            Some(msg),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.scanning_folders = false;
                        view.scan_status = None;
                        cx.notify();
                    });
                }
                Err(_) => {
                    let _ = cx.update(|cx| {
                        handle.show_toast(
                            ToastSeverity::Error,
                            "Folder scan failed",
                            Some(display_path),
                            cx,
                        );
                    });
                    let _ = this.update(cx, |view, cx| {
                        view.scanning_folders = false;
                        view.scan_status = None;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn rescan_folders(&mut self, cx: &mut Context<Self>) {
        if self.scanning_folders {
            return;
        }
        self.scanning_folders = true;
        self.scan_status = Some("Scanning local folders…".to_string());
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let count = tokio::task::spawn_blocking(move || {
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                lib.rescan(&state.playlists, |_| {})
            })
            .await
            .unwrap_or(0);

            let _ = cx.update(|cx| {
                handle.show_toast(
                    ToastSeverity::Success,
                    "Library rescanned",
                    Some(format!("{count} local tracks indexed")),
                    cx,
                );
            });
            let _ = this.update(cx, |view, cx| {
                view.scanning_folders = false;
                view.scan_status = Some(format!("{count} local songs"));
                view.refresh_library(cx);
            });
        })
        .detach();
    }

    fn forget_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.scanning_folders {
            return;
        }
        self.scanning_folders = true;
        self.scan_status = Some(format!("Removing {folder}…"));
        cx.notify();

        let state = Arc::clone(&self.app_state);
        let handle = self.app_handle.clone();
        cx.spawn(async move |this, cx| {
            let count = tokio::task::spawn_blocking(move || {
                let lib = LocalMusicLibrary::new(&state.db, &state.app_support_dir);
                lib.forget_folder(&folder, &state.playlists, |_| {})
            })
            .await
            .unwrap_or(0);

            let _ = cx.update(|cx| {
                handle.show_toast(
                    ToastSeverity::Info,
                    "Folder removed",
                    Some(format!("{count} local tracks remaining")),
                    cx,
                );
            });
            let _ = this.update(cx, |view, cx| {
                view.scanning_folders = false;
                view.scan_status = None;
                view.refresh_library(cx);
            });
        })
        .detach();
    }

    fn filtered_tracks(&self) -> Vec<TrackSummary> {
        let q = self.filter_query.trim().to_lowercase();
        let mut out: Vec<TrackSummary> = self
            .tracks
            .iter()
            .filter(|t| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();

        match self.sort_by {
            LibrarySort::Default => {
                if !self.sort_asc {
                    out.reverse();
                }
            }
            LibrarySort::Title => out.sort_by(|a, b| {
                let c = a.title.to_lowercase().cmp(&b.title.to_lowercase());
                if self.sort_asc {
                    c
                } else {
                    c.reverse()
                }
            }),
            LibrarySort::Artist => out.sort_by(|a, b| {
                let c = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                if self.sort_asc {
                    c
                } else {
                    c.reverse()
                }
            }),
            LibrarySort::Album => out.sort_by(|a, b| {
                let c = a.album.to_lowercase().cmp(&b.album.to_lowercase());
                if self.sort_asc {
                    c
                } else {
                    c.reverse()
                }
            }),
            LibrarySort::Duration => out.sort_by(|a, b| {
                let c = a.duration_ms.cmp(&b.duration_ms);
                if self.sort_asc {
                    c
                } else {
                    c.reverse()
                }
            }),
        }
        out
    }

    fn filtered_albums(&self) -> Vec<&LibraryAlbum<StoredTrack>> {
        let q = self.filter_query.trim().to_lowercase();
        let mut out: Vec<&LibraryAlbum<StoredTrack>> = self
            .albums
            .iter()
            .filter(|a| {
                q.is_empty()
                    || a.title.to_lowercase().contains(&q)
                    || a.artist.to_lowercase().contains(&q)
            })
            .collect();
        if !self.sort_asc {
            out.reverse();
        }
        out
    }

    fn filtered_artists(&self) -> Vec<&LibraryArtist<StoredTrack>> {
        let q = self.filter_query.trim().to_lowercase();
        let mut out: Vec<&LibraryArtist<StoredTrack>> = self
            .artists
            .iter()
            .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q))
            .collect();
        if !self.sort_asc {
            out.reverse();
        }
        out
    }

    fn local_playlists(&self) -> Vec<&SavedPlaylist> {
        let q = self.filter_query.trim().to_lowercase();
        self.playlists
            .iter()
            .filter(|p| {
                matches!(p.mode.as_str(), "custom" | "library" | "local" | "liked")
                    && (q.is_empty() || p.title.to_lowercase().contains(&q))
            })
            .collect()
    }

    fn render_songs_tab(&mut self, viewport_w: f32, cx: &mut Context<Self>) -> AnyElement {
        let tracks = self.filtered_tracks();
        self.songs_queue = Arc::new(tracks.iter().map(TrackSummary::to_playable).collect());
        self.songs_rows = Arc::new(tracks);
        let theme = &self.theme;
        let tracks = Arc::clone(&self.songs_rows);
        if tracks.is_empty() {
            return crate::components::empty_state::EmptyState::new(
                &self.theme,
                WaveIcon::Music,
                if self.filter_query.trim().is_empty() {
                    "No songs yet"
                } else {
                    "No matching songs"
                },
            )
            .description(if self.filter_query.trim().is_empty() {
                "Find music online or add a folder from your computer."
            } else {
                "Try clearing your filter query."
            })
            .action(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        LwButton::new("lib-empty-search", theme)
                            .primary()
                            .label("Find music")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.navigate(Route::Search, cx);
                            })),
                    )
                    .child(
                        LwButton::new("lib-empty-folders", theme)
                            .outline()
                            .label("Add a folder")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tab = LibraryTab::Folders;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        }

        let rows = tracks.len();
        // Virtualized: only visible rows are built (fixed 54px TrackRow).
        let list = uniform_list(
            "lib-songs-list",
            rows,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                this.render_song_rows(range, cx)
            }),
        )
        .track_scroll(self.songs_scroll.clone())
        .flex_1()
        .min_h_0();
        let list = crate::components::scroll::smooth_uniform_list(
            list,
            &self.songs_scroll,
            "library-songs",
            cx.entity_id(),
        );

        let play_all_q = Arc::clone(&self.songs_queue);
        div()
            .size_full()
            .min_h_0()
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
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(format!("{} songs", tracks.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("lib-play-all", theme)
                                    .primary()
                                    .label("Play all")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        let q = play_all_q.as_ref().clone();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q, 0, "Library", false, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("lib-shuffle-all", theme)
                                    .outline()
                                    .label("Shuffle")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        let q: Vec<_> = this
                                            .filtered_tracks()
                                            .iter()
                                            .map(TrackSummary::to_playable)
                                            .collect();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q, 0, "Library", true, false).await;
                                        });
                                    })),
                            ),
                    ),
            )
            .child(crate::components::track_row::track_list_header(
                theme,
                true,
                viewport_w >= 1024.0,
            ))
            .child(list)
            .into_any_element()
    }

    fn render_song_rows(
        &self,
        range: std::ops::Range<usize>,
        _cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(|t| t.media_id());
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();
        range
            .filter_map(|idx| self.songs_rows.get(idx).map(|t| (idx, t)))
            .map(|(idx, track)| {
                let is_cur = current_id.as_deref() == Some(track.id.as_str());
                let is_liked = liked_keys.contains(&track.queue_key());
                let q = Arc::clone(&self.songs_queue);
                let pb = Arc::clone(&self.app_state.playback);
                let st_like = Arc::clone(&self.app_state);
                let hd_like = self.app_handle.clone();
                TrackRow::new(
                    "lib-song",
                    idx,
                    track.clone(),
                    self.theme.clone(),
                    self.artwork.clone(),
                    self.app_handle.clone(),
                )
                .is_current(is_cur)
                .is_playing(is_cur && is_playing)
                .is_liked(is_liked)
                .on_play(move |_, _, _| {
                    let queue = q.as_ref().clone();
                    let pb = Arc::clone(&pb);
                    tokio::spawn(async move {
                        pb.play_queue(queue, idx, "Library", false, false).await;
                    });
                })
                .on_toggle_like(move |tr, _, cx| {
                    let now_liked = st_like.playlists.toggle_liked(tr.to_stored());
                    if !tr.video_id.is_empty() && st_like.tube.connection().connected {
                        let tube = Arc::clone(&st_like.tube);
                        let vid = tr.video_id.clone();
                        tokio::spawn(async move {
                            if now_liked {
                                let _ = tube.like_video(&vid).await;
                            } else {
                                let _ = tube.remove_video_like(&vid).await;
                            }
                        });
                    }
                    hd_like.show_toast(
                        ToastSeverity::Success,
                        if now_liked {
                            "Added to Liked Songs"
                        } else {
                            "Removed from Liked Songs"
                        },
                        None,
                        cx,
                    );
                })
                .into_any_element()
            })
            .collect()
    }

    fn render_albums_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let albums = self.filtered_albums();
        if albums.is_empty() {
            return div()
                .py_16()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("No albums found"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Add local music folders or download tracks with album tags."),
                )
                .into_any_element();
        }

        let mut grid = div().flex().flex_wrap().gap_4();
        for (idx, album) in albums.into_iter().enumerate() {
            let title = album.title.clone();
            let artist = album.artist.clone();
            let art_url = if album.artwork_url.is_empty() {
                None
            } else {
                Some(album.artwork_url.clone())
            };
            let first_track = album.tracks.first().map(TrackSummary::from);
            let art = artwork_tile(
                &self.artwork,
                art_url.as_deref(),
                &title,
                152.0,
                theme.radius,
                theme,
                cx,
            );
            let track_count = album.tracks.len();
            let queue: Vec<_> = album
                .tracks
                .iter()
                .map(|t| TrackSummary::from(t).to_playable())
                .collect();
            let playback = Arc::clone(&self.app_state.playback);
            let play_title = title.clone();
            let id_open = format!("local:{title}");
            let handle = self.app_handle.clone();

            let card = MediaCard::new(
                SharedString::from(format!("lib-album-{idx}")),
                art,
                album.title.clone(),
                Some(SharedString::from(format!(
                    "{} · {} track{}",
                    album.artist,
                    track_count,
                    if track_count == 1 { "" } else { "s" }
                ))),
                theme,
            )
            .on_click(move |_, _, cx| {
                handle.open_album(
                    id_open.clone(),
                    title.clone(),
                    artist.clone(),
                    art_url.clone(),
                    cx,
                );
            });
            let card = card.on_play(move |_, _, _| {
                let (playback, queue) = (Arc::clone(&playback), queue.clone());
                let label = play_title.clone();
                tokio::spawn(async move {
                    playback.play_queue(queue, 0, &label, false, false).await;
                });
            });
            let card = if let Some(tr) = first_track {
                let handle = self.app_handle.clone();
                card.on_context_menu(move |ev, _, cx| {
                    handle.open_context_menu(tr.clone(), ev.position, cx);
                })
            } else {
                card
            };

            grid = grid.child(div().w(px(164.0)).child(card));
        }

        grid.into_any_element()
    }

    fn render_artists_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let artists = self.filtered_artists();
        if artists.is_empty() {
            return div()
                .py_16()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("No artists found"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Add local music folders or download tracks to populate artists."),
                )
                .into_any_element();
        }

        let mut grid = div().flex().flex_wrap().gap_4();
        for (idx, artist) in artists.into_iter().enumerate() {
            let name = artist.name.clone();
            let art_url = if artist.artwork_url.is_empty() {
                None
            } else {
                Some(artist.artwork_url.clone())
            };
            let art = artwork_tile(
                &self.artwork,
                art_url.as_deref(),
                &name,
                140.0,
                70.0,
                theme,
                cx,
            );
            let count = artist.tracks.len();
            let target_id = format!("name:{name}");
            let handle = self.app_handle.clone();

            grid = grid.child(
                div().w(px(160.0)).child(
                    MediaCard::new(
                        SharedString::from(format!("lib-artist-{idx}")),
                        art,
                        artist.name.clone(),
                        Some(SharedString::from(format!(
                            "{count} song{}",
                            if count == 1 { "" } else { "s" }
                        ))),
                        theme,
                    )
                    .artist(theme)
                    .on_click(move |_, _, cx| {
                        handle.open_artist(target_id.clone(), name.clone(), art_url.clone(), cx);
                    }),
                ),
            );
        }

        grid.into_any_element()
    }

    fn render_playlists_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let pls = self.local_playlists();

        let mut grid = div().flex().flex_wrap().gap_4();
        for pl in pls {
            let pl_id = pl.id.to_string();
            let title = pl.title.clone();
            let cover = if !pl.custom_cover_uri.is_empty() {
                Some(pl.custom_cover_uri.clone())
            } else {
                pl.tracks
                    .iter()
                    .find(|t| !t.artwork_url.is_empty())
                    .map(|t| t.artwork_url.clone())
            };
            let art = artwork_tile(
                &self.artwork,
                cover.as_deref(),
                &title,
                152.0,
                theme.radius,
                theme,
                cx,
            );
            let count = pl.tracks.len();
            let handle = self.app_handle.clone();

            grid = grid.child(
                div().w(px(164.0)).child(
                    MediaCard::new(
                        SharedString::from(format!("lib-pl-{}", pl.id)),
                        art,
                        pl.title.clone(),
                        Some(SharedString::from(format!(
                            "{count} track{}",
                            if count == 1 { "" } else { "s" }
                        ))),
                        theme,
                    )
                    .on_click(move |_, _, cx| {
                        handle.open_playlist(
                            pl_id.clone(),
                            title.clone(),
                            PlaylistSource::Local,
                            cx,
                        );
                    }),
                ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Local & custom playlists on this device"),
                    )
                    .child(
                        LwButton::new("lib-create-playlist", theme)
                            .primary()
                            .child(icon_box(
                                theme.icon(WaveIcon::Plus),
                                IconSize::Sm,
                                theme.on_accent,
                            ))
                            .child("Create playlist")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.open_modal(
                                    ModalKind::CreatePlaylist {
                                        initial_track: None,
                                    },
                                    cx,
                                );
                            })),
                    ),
            )
            .child(grid)
            .into_any_element()
    }

    fn render_downloads_tab(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let has_active = self.downloads.has_active();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("Offline Downloads"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Lossless tracks with embedded cover art & .lrc lyrics"),
                    ),
            )
            .when(has_active, |el| {
                el.child(
                    LwButton::new("lib-dl-cancel-all", theme)
                        .outline()
                        .label("Cancel all")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.downloads.cancel_active();
                            this.on_download_progress(this.app_state.downloads.snapshot(), cx);
                            cx.notify();
                        })),
                )
            });

        if self.downloads.entries.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .child(
                    div()
                        .py_16()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("No downloads yet"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child("Save any track offline from its context menu."),
                        ),
                )
                .into_any_element();
        }

        let view = cx.weak_entity();
        let rows = crate::components::virtual_rows::download_rows(
            window,
            self.downloads.entries.len(),
            move |range, _, cx| {
                view.update(cx, |this, cx| this.render_download_rows(range, cx))
                    .unwrap_or_default()
            },
        );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(rows)
            .into_any_element()
    }

    fn render_download_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = &self.theme;
        let hover_bg = theme.surface_hover;
        let mut rows = Vec::with_capacity(range.len());
        for idx in range {
            let dl = &self.downloads.entries[idx];
            let active = matches!(
                dl.status,
                DownloadStatus::Queued | DownloadStatus::Downloading
            );
            let art_url = if dl.artwork_url.is_empty() {
                None
            } else {
                Some(dl.artwork_url.as_str())
            };
            let art = artwork_tile(
                &self.artwork,
                art_url,
                &dl.title,
                46.0,
                (theme.radius).clamp(6.0, 10.0),
                theme,
                cx,
            );
            let pct = (dl.progress.clamp(0.0, 1.0) * 100.0).round() as i32;
            let size_label = self
                .download_sizes
                .get(&dl.key)
                .filter(|&&b| b > 0)
                .map(|&b| format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)))
                .unwrap_or_default();
            let badge = if dl.badge.is_empty() {
                "AUDIO".to_string()
            } else {
                dl.badge.clone()
            };

            let dl_key_cancel = dl.key.clone();
            let dl_key_del = dl.key.clone();

            let mut row = div()
                .id(SharedString::from(format!("lib-dl-row-{idx}")))
                .size_full()
                .p_3()
                .rounded(px((theme.radius + 2.0).max(10.0)))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .hover(move |s| s.bg(hover_bg))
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
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(dl.title.clone()),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(theme.accent_soft)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.accent)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(if size_label.is_empty() {
                                    dl.artist.clone()
                                } else {
                                    format!("{} · {size_label}", dl.artist)
                                }),
                        )
                        .child(match dl.status {
                            DownloadStatus::Downloading => div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(px(200.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(theme.surface_overlay)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(
                                                    dl.progress.clamp(0.0, 1.0) as f32
                                                ))
                                                .bg(theme.accent),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child(format!("{pct}%")),
                                )
                                .into_any_element(),
                            DownloadStatus::Queued => div()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child("Queued…")
                                .into_any_element(),
                            DownloadStatus::Error => div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(theme.danger)
                                .child(
                                    dl.error
                                        .as_deref()
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("Download failed")
                                        .to_string(),
                                )
                                .into_any_element(),
                            DownloadStatus::Done => div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(theme.text_tertiary)
                                .child(dl.file_path.clone().unwrap_or_default())
                                .into_any_element(),
                        }),
                );

            if dl.status == DownloadStatus::Done {
                let dl_play = dl.clone();
                row = row.child(
                    LwButton::new(SharedString::from(format!("lib-dl-play-{idx}")), theme)
                        .primary()
                        .label("Play")
                        .on_click(cx.listener(move |this, _, _, _| {
                            let tr = TrackSummary {
                                id: dl_play.key.clone(),
                                title: dl_play.title.clone(),
                                artist: dl_play.artist.clone(),
                                artwork_url: if dl_play.artwork_url.is_empty() {
                                    None
                                } else {
                                    Some(dl_play.artwork_url.clone())
                                },
                                playback_url: dl_play.file_path.clone().unwrap_or_default(),
                                is_local: true,
                                is_downloaded: true,
                                ..Default::default()
                            };
                            let pb = Arc::clone(&this.app_state.playback);
                            tokio::spawn(async move {
                                pb.play(tr.to_playable(), "Downloads", false).await;
                            });
                        })),
                );
            }

            if dl.status == DownloadStatus::Error {
                let dl_retry = dl.clone();
                row = row.child(
                    LwButton::new(SharedString::from(format!("lib-dl-retry-{idx}")), theme)
                        .outline()
                        .label("Retry")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let resolver = AppDownloadStreamResolver::from_state(&this.app_state);
                            let downloads = Arc::clone(&this.app_state.downloads);
                            let key = dl_retry.key.clone();
                            let req = DownloadTrackRequest {
                                title: dl_retry.title.clone(),
                                artist: dl_retry.artist.clone(),
                                album: String::new(),
                                artwork_url: dl_retry.artwork_url.clone(),
                                year: String::new(),
                                video_id: String::new(),
                                folder: None,
                            };
                            downloads.delete(&key);
                            tokio::spawn(async move {
                                downloads.download_track(&resolver, req).await;
                            });
                            this.on_download_progress(this.app_state.downloads.snapshot(), cx);
                            cx.notify();
                        })),
                );
            }

            if active {
                row = row.child(
                    LwButton::new(SharedString::from(format!("lib-dl-cancel-{idx}")), theme)
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state.downloads.cancel_download(&dl_key_cancel);
                            this.on_download_progress(this.app_state.downloads.snapshot(), cx);
                            cx.notify();
                        })),
                );
            } else {
                row = row.child(
                    LwButton::new(SharedString::from(format!("lib-dl-del-{idx}")), theme)
                        .ghost()
                        .label("Delete")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state.downloads.delete(&dl_key_del);
                            this.app_handle.show_toast(
                                ToastSeverity::Info,
                                "Deleted offline copy",
                                None,
                                cx,
                            );
                            this.on_download_progress(this.app_state.downloads.snapshot(), cx);
                        })),
                );
            }

            rows.push(row.into_any_element());
        }
        rows
    }

    fn render_folders_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let scanning = self.scanning_folders;

        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().w(px(320.0)).child(TextInput::new(&self.folder_input)))
            .child(
                LwButton::new("lib-add-path", theme)
                    .primary()
                    .label("Add Path")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.add_folder_from_input(window, cx);
                    })),
            )
            .child(
                LwButton::new("lib-browse-folder", theme)
                    .outline()
                    .child(icon_box(
                        theme.icon(WaveIcon::FolderOpen),
                        IconSize::Sm,
                        theme.text_primary,
                    ))
                    .child("Browse…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_folder_native(cx);
                    })),
            )
            .when(!self.folders.is_empty(), |el| {
                el.child(
                    LwButton::new("lib-rescan-folders", theme)
                        .outline()
                        .when(scanning, |b| b.label("Scanning…"))
                        .when(!scanning, |b| {
                            b.child(icon_box(
                                theme.icon(WaveIcon::Refresh),
                                IconSize::Sm,
                                theme.text_primary,
                            ))
                            .child("Rescan")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rescan_folders(cx);
                        })),
                )
            });

        let mut body = div()
            .max_w(px(760.0))
            .flex()
            .flex_col()
            .gap_4()
            .child(controls)
            .when_some(self.scan_status.clone(), |el, st| {
                el.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(theme.radius))
                        .bg(theme.accent_soft)
                        .text_size(px(11.5))
                        .text_color(theme.accent)
                        .child(st),
                )
            });

        if self.folders.is_empty() {
            body = body.child(
                div()
                    .p_5()
                    .rounded(px(theme.radius))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(
                        "No local folders added yet. Add a folder to index FLAC, ALAC, WAV, MP3, OGG, and Opus files.",
                    ),
            );
        } else {
            let mut list = div().flex().flex_col().gap_2();
            for (idx, folder) in self.folders.iter().enumerate() {
                let folder_rm = folder.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("lib-folder-{idx}")))
                        .px_3p5()
                        .py_2p5()
                        .rounded(px((theme.radius + 2.0).max(8.0)))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(13.0))
                                        .text_color(theme.accent)
                                        .child(icon_box(
                                            theme.icon(WaveIcon::FolderOpen),
                                            IconSize::Sm,
                                            theme.accent,
                                        )),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .text_color(theme.text_primary)
                                        .child(folder.clone()),
                                ),
                        )
                        .child(
                            LwButton::new(SharedString::from(format!("lib-forget-{idx}")), theme)
                                .outline()
                                .label("Forget")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.forget_folder(folder_rm.clone(), cx);
                                })),
                        ),
                );
            }
            body = body.child(list);
        }

        body.into_any_element()
    }
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w = f32::from(window.viewport_size().width);
        let side_pad = if viewport_w >= 768.0 { 32.0 } else { 24.0 };
        let tabs = [
            (LibraryTab::Songs, "Songs"),
            (LibraryTab::Albums, "Albums"),
            (LibraryTab::Artists, "Artists"),
            (LibraryTab::Playlists, "Playlists"),
            (LibraryTab::Downloads, "Downloads"),
            (LibraryTab::Folders, "Folders"),
        ];

        let content: AnyElement = match self.tab {
            LibraryTab::Songs => self.render_songs_tab(viewport_w, cx),
            LibraryTab::Albums => self.render_albums_tab(cx),
            LibraryTab::Artists => self.render_artists_tab(cx),
            LibraryTab::Playlists => self.render_playlists_tab(cx),
            LibraryTab::Downloads => self.render_downloads_tab(window, cx),
            LibraryTab::Folders => self.render_folders_tab(cx),
        };
        let theme = &self.theme;
        // The Songs list scrolls itself (virtualized); other tabs use the page scroll.
        let songs_owns_scroll = self.tab == LibraryTab::Songs && !self.songs_rows.is_empty();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(side_pad))
                    .pt(px(24.0))
                    .pb(px(4.0))
                    .flex()
                    .flex_col()
                    .child(tracked_text(
                        "Library",
                        font_with(theme.font_family.clone(), FontWeight::BOLD),
                        22.0,
                        -0.4,
                        theme.text_primary,
                        27.5,
                    ))
                    // Underline tab row: 20px right margin, 2px bottom border,
                    // 2/8 padding, 13.5px text.
                    .child(
                        div()
                            .mt(px(12.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .border_b_1()
                            .border_color(theme.divider)
                            .children(tabs.into_iter().map(|(t, label)| {
                                let active = self.tab == t;
                                div()
                                    .id(SharedString::from(format!("lib-tab-{label}")))
                                    .mr(px(20.0))
                                    .px(px(2.0))
                                    .py(px(8.0))
                                    .border_b_2()
                                    .border_color(if active {
                                        theme.accent
                                    } else {
                                        with_alpha(theme.accent, 0.0)
                                    })
                                    .text_size(px(13.5))
                                    .line_height(gpui::DefiniteLength::Fraction(1.25))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active {
                                        theme.text_primary
                                    } else {
                                        theme.text_secondary
                                    })
                                    .cursor_pointer()
                                    .when(!active, |el| {
                                        el.hover(move |s| s.text_color(theme.text_primary))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.tab = t;
                                            if t == LibraryTab::Downloads {
                                                this.on_download_progress(
                                                    this.app_state.downloads.snapshot(),
                                                    cx,
                                                );
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(label)
                            })),
                    ),
            )
            .child(if songs_owns_scroll {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .px(px(side_pad))
                    .pt_4()
                    .child(content)
                    .into_any_element()
            } else {
                div()
                    .id("library-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_h_0()
                    .scroll_y("scroll:views/library.rs:1547")
                    .px(px(side_pad))
                    .py_4()
                    .pb_10()
                    .child(content)
                    .into_any_element()
            })
            .bg(theme.page_bg)
    }
}

async fn pick_directory_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let script = concat!(
            "Add-Type -AssemblyName System.Windows.Forms; ",
            "$d = New-Object System.Windows.Forms.FolderBrowserDialog; ",
            "$d.Description = 'Choose music folder'; ",
            "$d.ShowNewFolderButton = $false; ",
            "if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { ",
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ",
            "Write-Output $d.SelectedPath }"
        );
        let out = tokio::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", script])
            .output()
            .await
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
    #[cfg(target_os = "macos")]
    {
        let out = tokio::process::Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"Choose music folder\")",
            ])
            .output()
            .await
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = tokio::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Choose music folder",
            ])
            .output()
            .await
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
}

use crate::components::ScrollSurface as _;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, SharedString,
    Subscription, Window,
};
use gpui_component::{
    input::{InputEvent, InputState, TextInput},
    tooltip::Tooltip,
};
use lastwave_core::{
    extractor::{
        album_match::resolve_album_browse_id,
        innertube_api::{
            YouTubeEntityKind, YouTubeMusicEntity, YouTubePlaylistSummary, YtArtistPageUpdate,
            YtHomeShelf,
        },
        yt_library_providers::YtLibraryProviders,
    },
    integrations::{
        importers::playlist_file::{export_playlist_csv, export_playlist_m3u, PlaylistFileRow},
        spotify::spotify_api::SpotifyPlaylistSummary,
    },
    state::AppState,
    storage::{
        download_manager::{DownloadSnapshot, DownloadStatus, DownloadTrackRequest},
        library_index::{group_library_albums, group_library_artists, merge_library_tracks},
        playlists::{SavedPlaylist, StoredTrack},
    },
};

use crate::{
    bridge::AppDownloadStreamResolver,
    components::{
        artwork::{artwork_tile, ArtworkCache},
        controls::LwButton,
        empty_state::EmptyState,
        media_card::MediaCard,
        detail_hero::{artwork_tint, hero_overline, hero_panel, hero_title},
        track_row::TrackRow,
    },
    state::{
        AppHandle, ContextMenuOrigin, ModalKind, PlaylistSource, RouteTarget, ToastSeverity,
        TrackSummary,
    },
    theme::{icon_box, with_alpha, AppTheme, IconSize, WaveIcon},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollectionsTab {
    Playlists,
    LikedSongs,
    Albums,
    Artists,
    Downloads,
    History,
    YtShelf,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PlaylistSourceFilter {
    All,
    Local,
    YouTube,
    Spotify,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LikedSource {
    Local,
    YouTube,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PlaylistSortBy {
    Custom,
    Title,
    Artist,
    Duration,
}

impl PlaylistSortBy {
    fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom order",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Duration => "Duration",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Custom => Self::Title,
            Self::Title => Self::Artist,
            Self::Artist => Self::Duration,
            Self::Duration => Self::Custom,
        }
    }
}

#[derive(Clone, Debug)]
struct AlbumDetailState {
    id: String,
    title: String,
    artist: String,
    year: String,
    artwork_url: Option<String>,
    tracks: Vec<TrackSummary>,
    loading: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct ArtistReleaseCard {
    id: String,
    title: String,
    artist: String,
    year: String,
    release_type: String,
    artwork_url: Option<String>,
    is_essential: bool,
}

#[derive(Clone, Debug)]
struct ArtistDetailState {
    resolved_id: String,
    name: String,
    description: String,
    monthly_listeners: String,
    banner_url: Option<String>,
    channel_id: String,
    subscribed: bool,
    follow_busy: bool,
    description_expanded: bool,
    show_popular_tracks: bool,
    top_tracks: Vec<TrackSummary>,
    albums: Vec<ArtistReleaseCard>,
    singles: Vec<ArtistReleaseCard>,
    essential_albums: Vec<ArtistReleaseCard>,
    latest_release: Option<ArtistReleaseCard>,
    extra_shelves: Vec<YtHomeShelf>,
    loading: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct PlaylistDetailState {
    id: String,
    title: String,
    subtitle: String,
    source: PlaylistSource,
    artwork_url: Option<String>,
    tracks: Vec<TrackSummary>,
    loading: bool,
    error: Option<String>,
    confirm_delete: bool,
    sort_by: PlaylistSortBy,
    sort_asc: bool,
}

#[derive(Clone, Debug)]
enum DetailView {
    Album(AlbumDetailState),
    Artist(ArtistDetailState),
    Playlist(PlaylistDetailState),
}

#[derive(Clone, Debug)]
struct LibraryAlbumSummary {
    title: String,
    artist: String,
    artwork_url: Option<String>,
    track_count: usize,
    first_track: Option<TrackSummary>,
}

#[derive(Clone, Debug)]
struct LibraryArtistSummary {
    name: String,
    artwork_url: Option<String>,
    track_count: usize,
}

struct OrderedTracks {
    storage: Arc<Vec<TrackSummary>>,
    indices: Vec<usize>,
}
impl OrderedTracks {
    fn len(&self) -> usize {
        self.indices.len()
    }
    fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
    fn iter(&self) -> impl Iterator<Item = &TrackSummary> {
        self.indices.iter().map(|&i| &self.storage[i])
    }
}
impl std::ops::Index<usize> for OrderedTracks {
    type Output = TrackSummary;
    fn index(&self, index: usize) -> &TrackSummary {
        &self.storage[self.indices[index]]
    }
}
struct GridPreparation<T> {
    source: Arc<Vec<T>>,
    query: String,
    indices: Rc<Vec<usize>>,
}

struct TrackListPreparation {
    key: (u64, u64, usize, usize),
    tracks: Rc<OrderedTracks>,
}

struct LikedPreparation {
    snapshot: Arc<Vec<SavedPlaylist>>,
    youtube_revision: u64,
    youtube: bool,
    query: String,
    tracks: Rc<OrderedTracks>,
}

struct PlaylistPreparation {
    snapshot: Arc<Vec<SavedPlaylist>>,
    key: (String, u64, usize, usize, String, PlaylistSortBy, bool),
    tracks: Rc<OrderedTracks>,
}

/// Collections, playlists, liked songs, history, and entity detail views
/// (1:1 port of `src/ui/collections/*.svelte`).
pub struct CollectionsView {
    pub theme: AppTheme,
    pub app_state: Arc<AppState>,
    pub app_handle: AppHandle,
    pub artwork: Entity<ArtworkCache>,
    pub route_target: RouteTarget,
    tab: CollectionsTab,
    detail: Option<DetailView>,
    /// `queue_key`s of the rows picked on a playlist page.
    selected: HashSet<String>,
    select_anchor: Option<String>,
    /// The selection bar lists the playlists to add to.
    picking_playlist: bool,
    filter_input: Entity<InputState>,
    add_track_input: Entity<InputState>,
    filter_query: String,
    add_track_query: String,
    add_track_results: Vec<TrackSummary>,
    add_track_busy: bool,
    source_filter: PlaylistSourceFilter,
    liked_source: LikedSource,
    yt_playlists: Vec<YouTubePlaylistSummary>,
    spotify_playlists: Vec<SpotifyPlaylistSummary>,
    spotify_connected: bool,
    yt_liked_tracks: Vec<TrackSummary>,
    yt_liked_revision: u64,
    liked_preparation: std::cell::RefCell<Option<LikedPreparation>>,
    yt_liked_loading: bool,
    yt_liked_error: Option<String>,
    library_albums: Arc<Vec<LibraryAlbumSummary>>,
    albums_preparation: std::cell::RefCell<Option<GridPreparation<LibraryAlbumSummary>>>,
    library_artists: Arc<Vec<LibraryArtistSummary>>,
    artists_preparation: std::cell::RefCell<Option<GridPreparation<LibraryArtistSummary>>>,
    downloads: Arc<DownloadSnapshot>,
    index_request: u64,
    download_sizes: HashMap<String, u64>,
    history_tracks: Vec<TrackSummary>,
    history_loading: bool,
    history_error: Option<String>,
    yt_shelf_tracks: Vec<TrackSummary>,
    yt_shelf_loading: bool,
    detail_gen: u64,
    preparation_revision: u64,
    track_preparation: std::cell::RefCell<HashMap<String, TrackListPreparation>>,
    playlist_preparation: std::cell::RefCell<Option<PlaylistPreparation>>,
    /// Last window width seen in render; drives responsive column headers.
    viewport_w: f32,
    /// Deferred until the Collections route is first opened.
    initialized: bool,
    _subscriptions: Vec<Subscription>,
}

impl CollectionsView {
    pub fn new(
        theme: AppTheme,
        app_state: Arc<AppState>,
        app_handle: AppHandle,
        artwork: Entity<ArtworkCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter..."));
        let add_track_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search YouTube Music to add track...")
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
        let sub_add = cx.subscribe_in(
            &add_track_input,
            window,
            |this, inp, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.add_track_query = inp.read(cx).value().to_string();
                } else if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.search_tracks_to_add(cx);
                }
            },
        );

        let downloads = app_state.downloads.snapshot();
        let view = Self {
            theme,
            app_state,
            app_handle,
            artwork,
            route_target: RouteTarget::None,
            tab: CollectionsTab::Playlists,
            detail: None,
            selected: HashSet::new(),
            select_anchor: None,
            picking_playlist: false,
            filter_input,
            add_track_input,
            filter_query: String::new(),
            add_track_query: String::new(),
            add_track_results: Vec::new(),
            add_track_busy: false,
            source_filter: PlaylistSourceFilter::All,
            liked_source: LikedSource::Local,
            yt_playlists: Vec::new(),
            spotify_playlists: Vec::new(),
            spotify_connected: false,
            yt_liked_tracks: Vec::new(),
            yt_liked_revision: 0,
            liked_preparation: Default::default(),
            yt_liked_loading: false,
            yt_liked_error: None,
            library_albums: Arc::new(Vec::new()),
            albums_preparation: Default::default(),
            library_artists: Arc::new(Vec::new()),
            artists_preparation: Default::default(),
            downloads,
            index_request: 0,
            download_sizes: HashMap::new(),
            history_tracks: Vec::new(),
            history_loading: false,
            history_error: None,
            yt_shelf_tracks: Vec::new(),
            yt_shelf_loading: false,
            detail_gen: 0,
            preparation_revision: 0,
            track_preparation: Default::default(),
            playlist_preparation: Default::default(),
            viewport_w: 0.0,
            initialized: false,
            _subscriptions: vec![sub_filter, sub_add],
        };
        // Lazy: playlists/downloads/history hydrate on first activation.
        view
    }

    /// Loads the overview data on first activation instead of at startup.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.refresh_overview_data(cx);
    }

    pub fn open_target(&mut self, target: RouteTarget, cx: &mut Context<Self>) {
        self.track_preparation.borrow_mut().clear();
        self.route_target = target.clone();
        self.clear_selection();
        self.filter_query.clear();
        self.add_track_results.clear();
        self.add_track_query.clear();

        match target {
            RouteTarget::None => {
                self.detail = None;
                self.refresh_overview_data(cx);
                cx.notify();
            }
            RouteTarget::AlbumDetail {
                id,
                title,
                artist,
                artwork_url,
            } => {
                self.load_album_detail(id, title, artist, artwork_url, cx);
            }
            RouteTarget::ArtistDetail {
                id,
                name,
                artwork_url,
            } => {
                self.load_artist_detail(id, name, artwork_url, cx);
            }
            RouteTarget::PlaylistDetail { id, title, source } => {
                if id == "pl-liked" {
                    self.detail = None;
                    self.tab = CollectionsTab::LikedSongs;
                    self.liked_source = LikedSource::Local;
                    cx.notify();
                } else if id == "pl-yt-liked" {
                    self.detail = None;
                    self.tab = CollectionsTab::LikedSongs;
                    self.liked_source = LikedSource::YouTube;
                    self.load_yt_liked(false, cx);
                    cx.notify();
                } else {
                    self.load_playlist_detail(id, title, source, cx);
                }
            }
            _ => {
                self.detail = None;
                cx.notify();
            }
        }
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
            self.refresh_local_library_index(cx);
        }
        if self.tab == CollectionsTab::Downloads && self.detail.is_none() {
            cx.notify();
        }
    }

    fn refresh_overview_data(&mut self, cx: &mut Context<Self>) {
        self.downloads = self.app_state.downloads.snapshot();
        self.refresh_local_library_index(cx);
        self.load_remote_playlists(cx);
        if self.app_state.tube.connection().connected && self.yt_liked_tracks.is_empty() {
            self.load_yt_liked(false, cx);
        }
    }

    fn refresh_local_library_index(&mut self, cx: &mut Context<Self>) {
        self.index_request = self.index_request.wrapping_add(1);
        let request = self.index_request;
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let res = tokio::task::spawn_blocking(move || {
                let local_tracks: Vec<StoredTrack> = state
                    .playlists
                    .all()
                    .into_iter()
                    .filter(|p| p.is_local())
                    .flat_map(|p| p.tracks)
                    .collect();
                let snapshot = state.downloads.snapshot();
                let downloads = &snapshot.entries;
                let merged = merge_library_tracks(&local_tracks, downloads);
                let albums: Vec<LibraryAlbumSummary> = group_library_albums(&merged)
                    .into_iter()
                    .map(|a| LibraryAlbumSummary {
                        title: a.title,
                        artist: a.artist,
                        artwork_url: if a.artwork_url.is_empty() {
                            None
                        } else {
                            Some(a.artwork_url)
                        },
                        track_count: a.tracks.len(),
                        first_track: a.tracks.first().map(TrackSummary::from),
                    })
                    .collect();
                let artists: Vec<LibraryArtistSummary> = group_library_artists(&merged)
                    .into_iter()
                    .map(|a| LibraryArtistSummary {
                        name: a.name,
                        artwork_url: if a.artwork_url.is_empty() {
                            None
                        } else {
                            Some(a.artwork_url)
                        },
                        track_count: a.tracks.len(),
                    })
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
                (albums, artists, dl_sizes)
            })
            .await;

            if let Ok((albums, artists, dl_sizes)) = res {
                let _ = this.update(cx, |view, cx| {
                    if view.index_request != request {
                        return;
                    }
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    view.library_albums = Arc::new(albums);
                    view.library_artists = Arc::new(artists);
                    view.download_sizes = dl_sizes;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_remote_playlists(&mut self, cx: &mut Context<Self>) {
        let state = Arc::clone(&self.app_state);
        let yt_connected = state.tube.connection().connected;

        if !yt_connected {
            self.yt_playlists.clear();
        }

        cx.spawn(async move |this, cx| {
            let sp_connected = state.spotify_auth.connected().await;
            let yt_fut = async {
                if yt_connected {
                    let providers =
                        YtLibraryProviders::new(Arc::clone(&state.tube), Arc::clone(&state.db));
                    providers.yt_account_playlists(false).await
                } else {
                    Vec::new()
                }
            };
            let sp_fut = async {
                if sp_connected {
                    state.spotify_api.user_playlists().await
                } else {
                    Vec::new()
                }
            };
            let (yt_pls, sp_pls) = tokio::join!(yt_fut, sp_fut);
            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                view.spotify_connected = sp_connected;
                view.yt_playlists = yt_pls;
                view.spotify_playlists = sp_pls;
                cx.notify();
            });
        })
        .detach();
    }

    fn load_yt_liked(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.app_state.tube.connection().connected {
            self.yt_liked_tracks.clear();
            self.yt_liked_revision = self.yt_liked_revision.wrapping_add(1);
            self.yt_liked_loading = false;
            self.yt_liked_error = None;
            return;
        }
        self.yt_liked_loading = true;
        self.yt_liked_error = None;
        let state = Arc::clone(&self.app_state);

        cx.spawn(async move |this, cx| {
            let providers = YtLibraryProviders::new(Arc::clone(&state.tube), Arc::clone(&state.db));
            let res = providers.yt_liked_songs(force).await;
            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                view.yt_liked_loading = false;
                match res {
                    Ok(tracks) => {
                        view.yt_liked_tracks = tracks.iter().map(TrackSummary::from).collect();
                        view.yt_liked_revision = view.yt_liked_revision.wrapping_add(1);
                        view.yt_liked_error = None;
                    }
                    Err(e) => {
                        view.yt_liked_error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_history(&mut self, force: bool, cx: &mut Context<Self>) {
        self.history_loading = true;
        self.history_error = None;
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let local_fut = tokio::task::spawn_blocking({
                let db = Arc::clone(&state.db);
                let playlists = Arc::clone(&state.playlists);
                move || {
                    let recent = db.load_recent_plays(150, None);
                    let mut known_map: HashMap<String, TrackSummary> = HashMap::new();
                    for pl in playlists.all() {
                        for tr in &pl.tracks {
                            let summary = TrackSummary::from(tr);
                            known_map.entry(summary.queue_key()).or_insert(summary);
                        }
                    }
                    (recent, known_map)
                }
            });

            let yt_connected = state.tube.connection().connected;
            let yt_fut = async {
                if yt_connected {
                    if force {
                        state.tube.fetch_yt_history(100).await
                    } else {
                        let providers =
                            YtLibraryProviders::new(Arc::clone(&state.tube), Arc::clone(&state.db));
                        providers.yt_history(false).await
                    }
                } else {
                    Ok(Vec::new())
                }
            };

            let (local_res, yt_res) = tokio::join!(local_fut, yt_fut);
            let (recent, mut known_map) = local_res.unwrap_or_default();
            let (yt_tracks, yt_err) = match yt_res {
                Ok(list) => (list, None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            };

            for yt in &yt_tracks {
                let s = TrackSummary::from(yt);
                known_map.entry(s.queue_key()).or_insert(s);
            }

            let mut merged = Vec::new();
            let mut seen = HashSet::new();
            for entry in recent {
                let key = format!(
                    "{}|{}",
                    entry.title.to_lowercase(),
                    entry.artist.to_lowercase()
                );
                if !seen.insert(key.clone()) {
                    continue;
                }
                if let Some(known) = known_map.get(&key) {
                    merged.push(known.clone());
                } else {
                    merged.push(TrackSummary {
                        id: format!("hist:{key}"),
                        title: entry.title,
                        artist: entry.artist,
                        ..Default::default()
                    });
                }
            }
            for yt in yt_tracks {
                let s = TrackSummary::from(&yt);
                if seen.insert(s.queue_key()) {
                    merged.push(s);
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                view.history_loading = false;
                view.history_tracks = merged;
                view.history_error = yt_err;
                cx.notify();
            });
        })
        .detach();
    }

    fn load_yt_shelf(&mut self, force: bool, cx: &mut Context<Self>) {
        self.yt_shelf_loading = true;
        cx.notify();
        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            let shelves = if state.tube.connection().connected {
                let providers =
                    YtLibraryProviders::new(Arc::clone(&state.tube), Arc::clone(&state.db));
                providers.yt_home_shelves(force).await
            } else {
                state.tube.fetch_home_shelves(12, 20, 2, false).await
            };

            let mut seen = HashSet::new();
            let mut tracks = Vec::new();
            for shelf in shelves {
                for t in shelf
                    .tracks
                    .into_iter()
                    .chain(shelf.track_cards.into_iter())
                {
                    let s = TrackSummary::from(&t);
                    if !s.title.is_empty() && seen.insert(s.queue_key()) {
                        tracks.push(s);
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                view.yt_shelf_loading = false;
                view.yt_shelf_tracks = tracks;
                cx.notify();
            });
        })
        .detach();
    }

    fn load_album_detail(
        &mut self,
        id: String,
        title: String,
        artist: String,
        artwork_url: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.detail_gen = self.detail_gen.wrapping_add(1);
        let gen = self.detail_gen;

        self.detail = Some(DetailView::Album(AlbumDetailState {
            id: id.clone(),
            title: if title.is_empty() {
                "Album".to_string()
            } else {
                title.clone()
            },
            artist: artist.clone(),
            year: String::new(),
            artwork_url: artwork_url.clone(),
            tracks: Vec::new(),
            loading: true,
            error: None,
        }));
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            if let Some(local_title) = id.strip_prefix("local:") {
                let local_title = local_title.to_string();
                let res = tokio::task::spawn_blocking(move || {
                    let local: Vec<StoredTrack> = state
                        .playlists
                        .all()
                        .into_iter()
                        .filter(|p| p.is_local())
                        .flat_map(|p| p.tracks)
                        .collect();
                    let downloads = state.downloads.all();
                    let merged = merge_library_tracks(&local, &downloads);
                    let albums = group_library_albums(&merged);
                    albums
                        .into_iter()
                        .find(|a| a.title.eq_ignore_ascii_case(&local_title))
                })
                .await
                .ok()
                .flatten();

                let _ = this.update(cx, |view, cx| {
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    if view.detail_gen != gen {
                        return;
                    }
                    if let Some(DetailView::Album(ref mut st)) = view.detail {
                        st.loading = false;
                        if let Some(alb) = res {
                            st.title = alb.title;
                            st.artist = alb.artist;
                            if !alb.artwork_url.is_empty() {
                                st.artwork_url = Some(alb.artwork_url);
                            }
                            st.tracks = alb.tracks.iter().map(TrackSummary::from).collect();
                        } else {
                            st.error = Some("Local album not found.".to_string());
                        }
                    }
                    cx.notify();
                });
                return;
            }

            let mut browse_id = id.clone();
            if browse_id.is_empty() && !title.is_empty() {
                browse_id = resolve_album_browse_id(&*state.tube, &title, &artist).await;
            }
            let album_res = if browse_id.is_empty() {
                None
            } else {
                state.tube.browse_album(&browse_id, Some(100)).await
            };

            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                if view.detail_gen != gen {
                    return;
                }
                if let Some(DetailView::Album(ref mut st)) = view.detail {
                    st.loading = false;
                    if let Some(res) = album_res {
                        st.id = if res.browse_id.is_empty() {
                            browse_id
                        } else {
                            res.browse_id
                        };
                        if !res.title.is_empty() {
                            st.title = res.title;
                        }
                        if !res.artist.is_empty() {
                            st.artist = res.artist;
                        }
                        st.year = res.year;
                        if !res.artwork_url.is_empty() {
                            st.artwork_url = Some(res.artwork_url);
                        }
                        st.tracks = res
                            .tracks
                            .iter()
                            .map(|t| {
                                let mut s = TrackSummary::from(t);
                                if s.album.is_empty() {
                                    s.album = st.title.clone();
                                }
                                if s.album_id.is_none() && !st.id.is_empty() {
                                    s.album_id = Some(st.id.clone());
                                }
                                s
                            })
                            .collect();
                        if st.artwork_url.is_none() {
                            st.artwork_url = st.tracks.first().and_then(|t| t.artwork_url.clone());
                        }
                    } else {
                        st.error = Some("Could not load album from YouTube Music.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_artist_detail(
        &mut self,
        id: String,
        name: String,
        artwork_url: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.detail_gen = self.detail_gen.wrapping_add(1);
        let gen = self.detail_gen;

        let display_name = if !name.is_empty() {
            name.clone()
        } else if let Some(stripped) = id.strip_prefix("name:") {
            stripped.to_string()
        } else {
            "Artist".to_string()
        };

        self.detail = Some(DetailView::Artist(ArtistDetailState {
            resolved_id: if id.starts_with("name:") {
                String::new()
            } else {
                id.clone()
            },
            name: display_name.clone(),
            description: String::new(),
            monthly_listeners: String::new(),
            banner_url: artwork_url,
            channel_id: String::new(),
            subscribed: false,
            follow_busy: false,
            description_expanded: false,
            show_popular_tracks: false,
            top_tracks: Vec::new(),
            albums: Vec::new(),
            singles: Vec::new(),
            essential_albums: Vec::new(),
            latest_release: None,
            extra_shelves: Vec::new(),
            loading: true,
            error: None,
        }));
        cx.notify();

        let state = Arc::clone(&self.app_state);
        cx.spawn(async move |this, cx| {
            // Load local artist fallback immediately in parallel
            let local_name = display_name.clone();
            let local_fut = tokio::task::spawn_blocking({
                let st = Arc::clone(&state);
                move || {
                    let local: Vec<StoredTrack> = st
                        .playlists
                        .all()
                        .into_iter()
                        .filter(|p| p.is_local())
                        .flat_map(|p| p.tracks)
                        .collect();
                    let downloads = st.downloads.all();
                    let merged = merge_library_tracks(&local, &downloads);
                    let artists = group_library_artists(&merged);
                    artists
                        .into_iter()
                        .find(|a| a.name.eq_ignore_ascii_case(&local_name))
                }
            });

            let mut browse_id = if let Some(query_name) = id.strip_prefix("name:") {
                if let Ok(hits) = state.tube.search_artists(query_name, 5).await {
                    hits.into_iter()
                        .find(|a| !a.browse_id.is_empty())
                        .map(|a| a.browse_id)
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            } else {
                id.clone()
            };

            if let Ok(Some(local_artist)) = local_fut.await {
                let _ = this.update(cx, |view, cx| {
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    if view.detail_gen != gen {
                        return;
                    }
                    if let Some(DetailView::Artist(ref mut st)) = view.detail {
                        if st.top_tracks.is_empty() {
                            st.top_tracks =
                                local_artist.tracks.iter().map(TrackSummary::from).collect();
                        }
                        if st.banner_url.is_none() && !local_artist.artwork_url.is_empty() {
                            st.banner_url = Some(local_artist.artwork_url);
                        }
                    }
                    cx.notify();
                });
            }

            if browse_id.is_empty() {
                let _ = this.update(cx, |view, cx| {
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    if view.detail_gen != gen {
                        return;
                    }
                    if let Some(DetailView::Artist(ref mut st)) = view.detail {
                        st.loading = false;
                        if st.top_tracks.is_empty() {
                            st.error = Some("Artist page unavailable.".to_string());
                        }
                    }
                    cx.notify();
                });
                return;
            }

            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<YtArtistPageUpdate>();
            let tube = Arc::clone(&state.tube);
            let bid_clone = browse_id.clone();
            let page_task = tokio::spawn(async move {
                tube.fetch_artist_page(&bid_clone, move |upd| {
                    let _ = tx.send(upd);
                })
                .await
            });

            while let Some(upd) = rx.recv().await {
                let updated = this
                    .update(cx, |view, cx| {
                        if view.detail_gen != gen {
                            return false;
                        }
                        if let Some(DetailView::Artist(ref mut st)) = view.detail {
                            st.resolved_id = browse_id.clone();
                            match upd {
                                YtArtistPageUpdate::Preview(p) => {
                                    apply_artist_page(st, p);
                                }
                                YtArtistPageUpdate::Songs(songs) => {
                                    if !songs.is_empty() {
                                        st.top_tracks =
                                            songs.iter().map(TrackSummary::from).collect();
                                    }
                                }
                                YtArtistPageUpdate::Shelf { .. } => {}
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !updated {
                    break;
                }
            }

            if let Ok(Some(final_page)) = page_task.await {
                let _ = this.update(cx, |view, cx| {
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    if view.detail_gen != gen {
                        return;
                    }
                    if let Some(DetailView::Artist(ref mut st)) = view.detail {
                        st.resolved_id = std::mem::take(&mut browse_id);
                        apply_artist_page(st, final_page);
                        st.loading = false;
                    }
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |view, cx| {
                    view.preparation_revision = view.preparation_revision.wrapping_add(1);
                    if view.detail_gen != gen {
                        return;
                    }
                    if let Some(DetailView::Artist(ref mut st)) = view.detail {
                        st.loading = false;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_playlist_detail(
        &mut self,
        id: String,
        title: String,
        source: PlaylistSource,
        cx: &mut Context<Self>,
    ) {
        self.detail_gen = self.detail_gen.wrapping_add(1);
        let gen = self.detail_gen;

        match source {
            PlaylistSource::Local => {
                let numeric_id = id.parse::<i64>().ok();
                let found = self
                    .app_state
                    .playlists
                    .all()
                    .into_iter()
                    .find(|p| Some(p.id) == numeric_id);
                if let Some(pl) = found {
                    let tracks: Vec<TrackSummary> =
                        pl.tracks.iter().map(TrackSummary::from).collect();
                    let art = if !pl.custom_cover_uri.is_empty() {
                        Some(pl.custom_cover_uri.clone())
                    } else {
                        tracks.iter().find_map(|t| t.artwork_url.clone())
                    };
                    self.detail = Some(DetailView::Playlist(PlaylistDetailState {
                        id: pl.id.to_string(),
                        title: pl.title,
                        subtitle: if pl.subtitle.is_empty() {
                            "Local playlist".to_string()
                        } else {
                            pl.subtitle
                        },
                        source: PlaylistSource::Local,
                        artwork_url: art,
                        tracks,
                        loading: false,
                        error: None,
                        confirm_delete: false,
                        sort_by: PlaylistSortBy::Custom,
                        sort_asc: true,
                    }));
                } else {
                    self.detail = Some(DetailView::Playlist(PlaylistDetailState {
                        id,
                        title: if title.is_empty() {
                            "Playlist".to_string()
                        } else {
                            title
                        },
                        subtitle: String::new(),
                        source: PlaylistSource::Local,
                        artwork_url: None,
                        tracks: Vec::new(),
                        loading: false,
                        error: Some("Playlist not found.".to_string()),
                        confirm_delete: false,
                        sort_by: PlaylistSortBy::Custom,
                        sort_asc: true,
                    }));
                }
                cx.notify();
            }
            PlaylistSource::YouTube => {
                self.detail = Some(DetailView::Playlist(PlaylistDetailState {
                    id: id.clone(),
                    title: if title.is_empty() {
                        "YouTube Music Playlist".to_string()
                    } else {
                        title
                    },
                    subtitle: "YouTube Music".to_string(),
                    source: PlaylistSource::YouTube,
                    artwork_url: None,
                    tracks: Vec::new(),
                    loading: true,
                    error: None,
                    confirm_delete: false,
                    sort_by: PlaylistSortBy::Custom,
                    sort_asc: true,
                }));
                cx.notify();

                let state = Arc::clone(&self.app_state);
                cx.spawn(async move |this, cx| {
                    let providers =
                        YtLibraryProviders::new(Arc::clone(&state.tube), Arc::clone(&state.db));
                    let res = match providers.yt_playlist_detail(&id, false).await {
                        Some(r) => Some(r),
                        None => state.tube.fetch_playlist(&id, None).await,
                    };
                    let _ = this.update(cx, |view, cx| {
                        view.preparation_revision = view.preparation_revision.wrapping_add(1);
                        if view.detail_gen != gen {
                            return;
                        }
                        if let Some(DetailView::Playlist(ref mut st)) = view.detail {
                            st.loading = false;
                            if let Some(pl) = res {
                                if !pl.title.is_empty() {
                                    st.title = pl.title;
                                }
                                if !pl.author.is_empty() {
                                    st.subtitle = pl.author;
                                }
                                st.tracks = pl.tracks.iter().map(TrackSummary::from).collect();
                                st.artwork_url = if !pl.artwork_url.is_empty() {
                                    Some(pl.artwork_url)
                                } else {
                                    st.tracks.first().and_then(|t| t.artwork_url.clone())
                                };
                            } else {
                                st.error = Some("Could not load YouTube playlist.".to_string());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            PlaylistSource::Spotify => {
                self.detail = Some(DetailView::Playlist(PlaylistDetailState {
                    id: id.clone(),
                    title: if title.is_empty() {
                        "Spotify Playlist".to_string()
                    } else {
                        title
                    },
                    subtitle: "Spotify".to_string(),
                    source: PlaylistSource::Spotify,
                    artwork_url: None,
                    tracks: Vec::new(),
                    loading: true,
                    error: None,
                    confirm_delete: false,
                    sort_by: PlaylistSortBy::Custom,
                    sort_asc: true,
                }));
                cx.notify();

                let state = Arc::clone(&self.app_state);
                cx.spawn(async move |this, cx| {
                    let res = state.spotify_api.playlist(&id).await;
                    let _ = this.update(cx, |view, cx| {
                        view.preparation_revision = view.preparation_revision.wrapping_add(1);
                        if view.detail_gen != gen {
                            return;
                        }
                        if let Some(DetailView::Playlist(ref mut st)) = view.detail {
                            st.loading = false;
                            if let Some(pl) = res {
                                if !pl.title.is_empty() {
                                    st.title = pl.title;
                                }
                                if !pl.owner.is_empty() {
                                    st.subtitle = pl.owner;
                                }
                                st.tracks = pl
                                    .tracks
                                    .into_iter()
                                    .map(|r| TrackSummary {
                                        id: format!("sp:{}|{}", r.name, r.artist),
                                        title: r.name,
                                        artist: r.artist,
                                        album: r.album,
                                        duration_ms: (r.duration_seconds.max(0) as u64) * 1000,
                                        artwork_url: if r.artwork_url.is_empty() {
                                            None
                                        } else {
                                            Some(r.artwork_url)
                                        },
                                        ..Default::default()
                                    })
                                    .collect();
                                st.artwork_url = if !pl.artwork_url.is_empty() {
                                    Some(pl.artwork_url)
                                } else {
                                    st.tracks.first().and_then(|t| t.artwork_url.clone())
                                };
                            } else {
                                st.error = Some("Could not load Spotify playlist.".to_string());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn search_tracks_to_add(&mut self, cx: &mut Context<Self>) {
        let q = self.add_track_query.trim().to_string();
        if q.is_empty() || self.add_track_busy {
            return;
        }
        self.add_track_busy = true;
        cx.notify();
        let tube = Arc::clone(&self.app_state.tube);
        cx.spawn(async move |this, cx| {
            let hits = tube.search_songs(&q, 8).await.unwrap_or_default();
            let summaries: Vec<TrackSummary> = hits.iter().map(TrackSummary::from).collect();
            let _ = this.update(cx, |view, cx| {
                view.preparation_revision = view.preparation_revision.wrapping_add(1);
                view.add_track_busy = false;
                view.add_track_results = summaries;
                cx.notify();
            });
        })
        .detach();
    }

    fn export_playlist_file(
        &self,
        title: &str,
        tracks: &[TrackSummary],
        format: &'static str,
        cx: &mut Context<Self>,
    ) {
        if tracks.is_empty() {
            return;
        }
        let rows: Vec<PlaylistFileRow> = tracks
            .iter()
            .map(|t| PlaylistFileRow {
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: if t.album.is_empty() {
                    None
                } else {
                    Some(t.album.clone())
                },
                video_id: if t.video_id.is_empty() {
                    None
                } else {
                    Some(t.video_id.clone())
                },
            })
            .collect();
        let content = if format == "m3u" {
            export_playlist_m3u(title, &rows)
        } else {
            export_playlist_csv(&rows)
        };
        let safe_name: String = title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let ext = if format == "m3u" { "m3u8" } else { "csv" };
        let filename = format!(
            "{}.{ext}",
            if safe_name.trim().is_empty() {
                "playlist"
            } else {
                safe_name.trim()
            }
        );

        let base_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .map(|p| p.join("Downloads").join("LastWave Exports"))
            .unwrap_or_else(|| self.app_state.app_support_dir.join("exports"));
        let out_path = base_dir.join(&filename);
        let handle = self.app_handle.clone();

        cx.spawn(async move |_, cx| {
            let _ = tokio::fs::create_dir_all(&base_dir).await;
            let res = tokio::fs::write(&out_path, content.as_bytes()).await;
            let _ = cx.update(|cx| match res {
                Ok(()) => {
                    handle.show_toast(
                        ToastSeverity::Success,
                        format!("Exported {}", format.to_uppercase()),
                        Some(out_path.to_string_lossy().into_owned()),
                        cx,
                    );
                }
                Err(e) => {
                    handle.show_toast(
                        ToastSeverity::Error,
                        "Export failed",
                        Some(e.to_string()),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn toggle_like_track(&self, tr: &TrackSummary, cx: &mut Context<Self>) {
        let now_liked = self.app_state.playlists.toggle_liked(tr.to_stored());
        if !tr.video_id.is_empty() && self.app_state.tube.connection().connected {
            let tube = Arc::clone(&self.app_state.tube);
            let vid = tr.video_id.clone();
            tokio::spawn(async move {
                if now_liked {
                    let _ = tube.like_video(&vid).await;
                } else {
                    let _ = tube.remove_video_like(&vid).await;
                }
            });
        }
        self.app_handle.show_toast(
            ToastSeverity::Success,
            if now_liked {
                "Added to Liked Songs"
            } else {
                "Removed from Liked Songs"
            },
            None,
            cx,
        );
        // Deferred: this runs inside the view's own update, so refreshing
        // playlist-backed views immediately would re-enter the entity map.
        let handle = self.app_handle.clone();
        cx.defer(move |cx| handle.refresh_playlist_views(cx));
    }

    fn render_track_list(
        &self,
        prefix: &str,
        tracks: &[TrackSummary],
        show_album: bool,
        source_label: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (
            self.preparation_revision,
            self.detail_gen,
            tracks.as_ptr() as usize,
            tracks.len(),
        );
        let mut cache = self.track_preparation.borrow_mut();
        let cached = cache
            .entry(prefix.to_string())
            .or_insert_with(|| TrackListPreparation {
                key,
                tracks: Rc::new(OrderedTracks {
                    indices: (0..tracks.len()).collect(),
                    storage: Arc::new(tracks.to_vec()),
                }),
            });
        if cached.key != key {
            *cached = TrackListPreparation {
                key,
                tracks: Rc::new(OrderedTracks {
                    indices: (0..tracks.len()).collect(),
                    storage: Arc::new(tracks.to_vec()),
                }),
            };
        }
        let tracks = cached.tracks.clone();
        drop(cache);
        self.render_ordered_track_list(prefix, tracks, show_album, source_label, cx)
    }

    fn render_ordered_track_list(
        &self,
        prefix: &str,
        tracks: Rc<OrderedTracks>,
        show_album: bool,
        source_label: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = tracks.len();
        let prefix = prefix.to_string();
        let source_label = source_label.to_string();
        let view = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .child(crate::components::track_row::track_list_header(
                &self.theme,
                show_album,
                self.viewport_w >= 1024.0,
            ))
            .child(crate::components::virtual_rows::virtual_rows(
                count,
                54.0,
                gpui::rems(0.125),
                move |range, _, cx| {
                    view.update(cx, |this, cx| {
                        this.render_track_rows(
                            &prefix,
                            range,
                            &tracks,
                            show_album,
                            &source_label,
                            cx,
                        )
                    })
                    .unwrap_or_default()
                },
            ))
            .into_any_element()
    }

    fn render_track_rows(
        &self,
        prefix: &str,
        range: std::ops::Range<usize>,
        tracks: &Rc<OrderedTracks>,
        show_album: bool,
        source_label: &str,
        _cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = &self.theme;
        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(|t| t.media_id());
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();
        let state_like = Arc::clone(&self.app_state);
        let handle_like = self.app_handle.clone();
        let label_owned = source_label.to_string();

        let mut rows = Vec::with_capacity(range.len());
        for idx in range {
            let track = &tracks[idx];
            let is_cur = current_id.as_deref() == Some(track.id.as_str());
            let is_liked = liked_keys.contains(&track.queue_key());
            let q = Rc::clone(tracks);
            let pb = Arc::clone(&self.app_state.playback);
            let lbl = label_owned.clone();
            let st_l = Arc::clone(&state_like);
            let hd_l = handle_like.clone();

            rows.push(
                TrackRow::new(
                    prefix,
                    idx,
                    track.clone(),
                    theme.clone(),
                    self.artwork.clone(),
                    self.app_handle.clone(),
                )
                .show_album(show_album)
                .is_current(is_cur)
                .is_playing(is_cur && is_playing)
                .is_liked(is_liked)
                .on_play(move |_, _, _| {
                    // Materialize playback data only when a row is played.
                    let q_c = q.iter().map(TrackSummary::to_playable).collect();
                    let pb = Arc::clone(&pb);
                    let l_c = lbl.clone();
                    tokio::spawn(async move {
                        pb.play_queue(q_c, idx, &l_c, false, false).await;
                    });
                })
                .on_toggle_like(move |tr, _, cx| {
                    let now_liked = st_l.playlists.toggle_liked(tr.to_stored());
                    if !tr.video_id.is_empty() && st_l.tube.connection().connected {
                        let tube = Arc::clone(&st_l.tube);
                        let vid = tr.video_id.clone();
                        tokio::spawn(async move {
                            if now_liked {
                                let _ = tube.like_video(&vid).await;
                            } else {
                                let _ = tube.remove_video_like(&vid).await;
                            }
                        });
                    }
                    hd_l.show_toast(
                        ToastSeverity::Success,
                        if now_liked {
                            "Added to Liked Songs"
                        } else {
                            "Removed from Liked Songs"
                        },
                        None,
                        cx,
                    );
                    let hd_defer = hd_l.clone();
                    cx.defer(move |cx| hd_defer.refresh_playlist_views(cx));
                })
                .into_any_element(),
            );
        }
        rows
    }

    /// Downloads `tracks` one after another, into `folder` when given.
    fn clear_selection(&mut self) {
        self.selected.clear();
        self.select_anchor = None;
        self.picking_playlist = false;
    }

    /// Bulk actions for the picked rows of a playlist page.
    fn render_selection_bar(
        &self,
        chosen: Vec<TrackSummary>,
        playlist_id: i64,
        can_edit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let count = chosen.len();
        let chosen = Rc::new(chosen);
        let (play, queue, save) = (chosen.clone(), chosen.clone(), chosen.clone());
        let picking = self.picking_playlist;
        let snapshot = self.app_state.playlists.snapshot();

        div()
            .p_2()
            .rounded(px(theme.radius))
            .bg(theme.accent_soft)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child(format!("{count} selected")),
                    )
                    .child(
                        LwButton::new("sel-play", theme)
                            .primary()
                            .small()
                            .leading(WaveIcon::Play)
                            .label("Play")
                            .on_click(cx.listener(move |this, _, _, _| {
                                let tracks = play.iter().map(TrackSummary::to_playable).collect();
                                let pb = Arc::clone(&this.app_state.playback);
                                tokio::spawn(async move {
                                    pb.play_queue(tracks, 0, "Selection", false, false).await;
                                });
                            })),
                    )
                    .child(
                        LwButton::new("sel-queue", theme)
                            .ghost()
                            .small()
                            .leading(WaveIcon::AddToQueue)
                            .label("Queue")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let tracks = queue.iter().map(TrackSummary::to_playable).collect();
                                let pb = Arc::clone(&this.app_state.playback);
                                tokio::spawn(async move {
                                    pb.add_to_queue_all(tracks).await;
                                });
                                this.app_handle.show_toast(
                                    ToastSeverity::Info,
                                    format!("Added {count} tracks to queue"),
                                    None,
                                    cx,
                                );
                                this.clear_selection();
                                cx.notify();
                            })),
                    )
                    .child(
                        LwButton::new("sel-add", theme)
                            .ghost()
                            .small()
                            .label("Add to playlist")
                            .active(picking)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picking_playlist = !this.picking_playlist;
                                cx.notify();
                            })),
                    )
                    .child(
                        LwButton::new("sel-download", theme)
                            .ghost()
                            .small()
                            .leading(WaveIcon::Download)
                            .label("Download")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save_offline(&save, None, cx);
                                this.clear_selection();
                                cx.notify();
                            })),
                    )
                    .when(can_edit, |el| {
                        let keys: HashSet<String> =
                            chosen.iter().map(TrackSummary::queue_key).collect();
                        el.child(
                            LwButton::new("sel-remove", theme)
                                .ghost()
                                .small()
                                .leading(WaveIcon::Trash)
                                .label("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.app_state.playlists.apply_batch(playlist_id, &[], &keys);
                                    this.clear_selection();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        LwButton::new("sel-clear", theme)
                            .ghost()
                            .small()
                            .label("Clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_selection();
                                cx.notify();
                            })),
                    ),
            )
            .when(picking, |el| {
                el.child(div().flex().flex_wrap().gap_1p5().children(
                    snapshot
                        .iter()
                        .filter(|p| {
                            p.id != playlist_id && (p.mode == "custom" || p.mode == "library")
                        })
                        .map(|p| {
                            let (id, title, tracks) = (p.id, p.title.clone(), chosen.clone());
                            LwButton::new(SharedString::from(format!("sel-to-{id}")), theme)
                                .chip()
                                .label(p.title.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let add: Vec<_> =
                                        tracks.iter().map(TrackSummary::to_stored).collect();
                                    this.app_state.playlists.apply_batch(id, &add, &HashSet::new());
                                    this.app_handle.show_toast(
                                        ToastSeverity::Success,
                                        format!("Added {count} tracks to \"{title}\""),
                                        None,
                                        cx,
                                    );
                                    this.clear_selection();
                                    cx.notify();
                                }))
                        }),
                ))
            })
            .into_any_element()
    }

    fn save_offline(
        &self,
        tracks: &[TrackSummary],
        folder: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if tracks.is_empty() {
            return;
        }
        let requests: Vec<_> = tracks
            .iter()
            .map(|track| DownloadTrackRequest {
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                artwork_url: track.artwork_url.clone().unwrap_or_default(),
                year: String::new(),
                video_id: track.video_id.clone(),
                folder: folder.map(str::to_string),
            })
            .collect();
        let message = format!("Downloading {} tracks", requests.len());
        let state = Arc::clone(&self.app_state);
        tokio::spawn(async move {
            let resolver = AppDownloadStreamResolver::from_state(&state);
            for request in requests {
                state.downloads.download_track(&resolver, request).await;
            }
        });
        self.app_handle.show_toast(
            ToastSeverity::Success,
            message,
            folder.map(|name| format!("Saving to the \"{name}\" folder")),
            cx,
        );
    }

    fn play_saved(&self, id: i64) {
        let saved = self.app_state.playlists.snapshot();
        let Some(playlist) = saved.iter().find(|p| p.id == id) else {
            return;
        };
        let title = playlist.title.clone();
        let queue: Vec<_> = playlist
            .tracks
            .iter()
            .map(|t| TrackSummary::from(t).to_playable())
            .collect();
        if queue.is_empty() {
            return;
        }
        let playback = Arc::clone(&self.app_state.playback);
        tokio::spawn(async move {
            playback
                .play_queue(queue, 0, &title, false, false)
                .await;
        });
    }

    fn render_playlists_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let q = self.filter_query.trim().to_lowercase();
        let all_saved = self.app_state.playlists.all();
        let yt_connected = self.app_state.tube.connection().connected;
        let sp_connected = self.spotify_connected;

        #[derive(Clone)]
        struct PlaylistCardItem {
            id: String,
            title: String,
            meta: String,
            artwork_url: Option<String>,
            source: PlaylistSource,
            pinned: bool,
            is_liked: bool,
        }

        let mut cards: Vec<PlaylistCardItem> = Vec::new();
        let liked_local = all_saved.iter().find(|p| p.is_liked_songs());
        let liked_count = liked_local.map(|p| p.tracks.len()).unwrap_or(0);
        let liked_art = liked_local.and_then(|p| {
            if !p.custom_cover_uri.is_empty() {
                Some(p.custom_cover_uri.clone())
            } else {
                p.tracks
                    .first()
                    .map(|t| t.artwork_url.clone())
                    .filter(|u| !u.is_empty())
            }
        });
        cards.push(PlaylistCardItem {
            id: "pl-liked".to_string(),
            title: "Liked Songs".to_string(),
            meta: format!(
                "{liked_count} track{}{}",
                if liked_count == 1 { "" } else { "s" },
                if yt_connected { " · Local" } else { "" }
            ),
            artwork_url: liked_art,
            source: PlaylistSource::Local,
            pinned: liked_local.is_some_and(|p| p.is_pinned),
            is_liked: true,
        });

        if yt_connected {
            let yt_cnt = self.yt_liked_tracks.len();
            cards.push(PlaylistCardItem {
                id: "pl-yt-liked".to_string(),
                title: "Liked Songs (YT)".to_string(),
                meta: if self.yt_liked_loading && yt_cnt == 0 {
                    "Syncing · YouTube Music".to_string()
                } else {
                    format!("{yt_cnt} tracks · YouTube Music")
                },
                artwork_url: self
                    .yt_liked_tracks
                    .first()
                    .and_then(|t| t.artwork_url.clone()),
                source: PlaylistSource::Local,
                pinned: false,
                is_liked: true,
            });
        }

        for pl in &all_saved {
            if pl.is_liked_songs() || pl.mode == "generated" {
                continue;
            }
            if pl.mode == "custom" || pl.mode == "library" || pl.is_local() {
                let art = if !pl.custom_cover_uri.is_empty() {
                    Some(pl.custom_cover_uri.clone())
                } else {
                    pl.tracks
                        .iter()
                        .find(|t| !t.artwork_url.is_empty())
                        .map(|t| t.artwork_url.clone())
                };
                cards.push(PlaylistCardItem {
                    id: pl.id.to_string(),
                    title: pl.title.clone(),
                    meta: format!(
                        "{} track{}",
                        pl.tracks.len(),
                        if pl.tracks.len() == 1 { "" } else { "s" }
                    ),
                    artwork_url: art,
                    source: PlaylistSource::Local,
                    pinned: pl.is_pinned,
                    is_liked: false,
                });
            }
        }

        for yt in &self.yt_playlists {
            if yt.id.is_empty() || yt.id == "LM" {
                continue;
            }
            cards.push(PlaylistCardItem {
                id: yt.id.clone(),
                title: if yt.title.is_empty() {
                    "YouTube Playlist".to_string()
                } else {
                    yt.title.clone()
                },
                meta: if yt.track_count_text.is_empty() {
                    yt.author.clone()
                } else {
                    yt.track_count_text.clone()
                },
                artwork_url: if yt.artwork_url.is_empty() {
                    None
                } else {
                    Some(yt.artwork_url.clone())
                },
                source: PlaylistSource::YouTube,
                pinned: false,
                is_liked: false,
            });
        }

        if sp_connected {
            cards.push(PlaylistCardItem {
                id: "liked".to_string(),
                title: "Spotify Liked Songs".to_string(),
                meta: "Spotify".to_string(),
                artwork_url: None,
                source: PlaylistSource::Spotify,
                pinned: false,
                is_liked: true,
            });
            for sp in &self.spotify_playlists {
                if sp.id.is_empty() || sp.id == "liked" {
                    continue;
                }
                cards.push(PlaylistCardItem {
                    id: sp.id.clone(),
                    title: sp.name.clone(),
                    meta: if sp.track_count > 0 {
                        format!("{} tracks · Spotify", sp.track_count)
                    } else {
                        sp.owner.clone()
                    },
                    artwork_url: if sp.artwork_url.is_empty() {
                        None
                    } else {
                        Some(sp.artwork_url.clone())
                    },
                    source: PlaylistSource::Spotify,
                    pinned: false,
                    is_liked: false,
                });
            }
        }

        let visible: Vec<PlaylistCardItem> = cards
            .into_iter()
            .filter(|c| {
                let src_ok = match self.source_filter {
                    PlaylistSourceFilter::All => true,
                    PlaylistSourceFilter::Local => c.source == PlaylistSource::Local,
                    PlaylistSourceFilter::YouTube => c.source == PlaylistSource::YouTube,
                    PlaylistSourceFilter::Spotify => c.source == PlaylistSource::Spotify,
                };
                src_ok && (q.is_empty() || c.title.to_lowercase().contains(&q))
            })
            .collect();

        let pinned: Vec<PlaylistCardItem> = visible.iter().filter(|c| c.pinned).cloned().collect();
        let local_sec: Vec<PlaylistCardItem> = visible
            .iter()
            .filter(|c| c.source == PlaylistSource::Local)
            .cloned()
            .collect();
        let yt_sec: Vec<PlaylistCardItem> = visible
            .iter()
            .filter(|c| c.source == PlaylistSource::YouTube)
            .cloned()
            .collect();
        let sp_sec: Vec<PlaylistCardItem> = visible
            .iter()
            .filter(|c| c.source == PlaylistSource::Spotify)
            .cloned()
            .collect();

        let render_grid = |sec_id: &str, items: Vec<PlaylistCardItem>, cx: &mut Context<Self>| {
            let mut grid = div().flex().flex_wrap().gap_4();
            for (idx, item) in items.into_iter().enumerate() {
                let id_c = item.id.clone();
                let title_c = item.title.clone();
                let src = item.source;
                let art_label = if item.is_liked {
                    "Liked".to_string()
                } else {
                    item.title.clone()
                };
                let art = artwork_tile(
                    &self.artwork,
                    item.artwork_url.as_deref(),
                    &art_label,
                    152.0,
                    10.0,
                    theme,
                    cx,
                );
                let mut card = MediaCard::new(
                    SharedString::from(format!("col-pl-{sec_id}-{idx}")),
                    art,
                    item.title,
                    Some(item.meta.into()),
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app_handle
                        .open_playlist(id_c.clone(), title_c.clone(), src, cx);
                }));
                // Only saved playlists have their tracks at hand.
                if let (PlaylistSource::Local, Ok(id)) = (src, item.id.parse::<i64>()) {
                    card = card.on_play(cx.listener(move |this, _, _, _| this.play_saved(id)));
                }
                grid = grid.child(div().w(px(164.0)).child(card));
            }
            grid
        };

        let filters = [
            (PlaylistSourceFilter::All, "All"),
            (PlaylistSourceFilter::Local, "Local"),
            (PlaylistSourceFilter::YouTube, "YouTube Music"),
            (PlaylistSourceFilter::Spotify, "Spotify"),
        ];

        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(260.0)).child(TextInput::new(&self.filter_input)))
                    .children(filters.into_iter().map(|(f, lbl)| {
                        let btn =
                            LwButton::new(SharedString::from(format!("col-src-{lbl}")), theme)
                                .label(lbl);
                        let btn = if self.source_filter == f {
                            btn.primary()
                        } else {
                            btn.ghost()
                        };
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            this.source_filter = f;
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        LwButton::new("col-new-playlist", theme)
                            .primary()
                            .child(icon_box(
                                theme.icon(WaveIcon::Plus),
                                IconSize::Sm,
                                theme.on_accent,
                            ))
                            .child("New playlist")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.open_modal(
                                    ModalKind::CreatePlaylist {
                                        initial_track: None,
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        LwButton::new("col-import-playlist", theme)
                            .outline()
                            .label("Import")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_handle.open_modal(ModalKind::ImportPlaylist, cx);
                            })),
                    ),
            );

        let mut body = div().flex().flex_col().gap_5().child(toolbar);
        if !pinned.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Pinned"),
                    )
                    .child(render_grid("pinned", pinned, cx)),
            );
        }
        if !local_sec.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Your library"),
                    )
                    .child(render_grid("local", local_sec, cx)),
            );
        }
        if !yt_sec.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("YouTube Music"),
                    )
                    .child(render_grid("yt", yt_sec, cx)),
            );
        }
        if !sp_sec.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Spotify"),
                    )
                    .child(render_grid("sp", sp_sec, cx)),
            );
        }

        if visible.is_empty() {
            body = body.child(
                div()
                    .py_12()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_primary)
                            .child("No matching playlists"),
                    )
                    .child(
                        LwButton::new("col-pl-clear-filter", theme)
                            .outline()
                            .label("Clear filters")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.filter_query.clear();
                                this.source_filter = PlaylistSourceFilter::All;
                                this.filter_input.update(cx, |inp, cx| {
                                    inp.set_value(String::new(), window, cx);
                                });
                                cx.notify();
                            })),
                    ),
            );
        }

        body.into_any_element()
    }

    fn render_liked_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let is_yt = self.liked_source == LikedSource::YouTube;
        let yt_connected = self.app_state.tube.connection().connected;

        let snapshot = self.app_state.playlists.snapshot();
        let local_liked = snapshot.iter().find(|playlist| playlist.is_liked_songs());
        let q = self.filter_query.trim().to_lowercase();
        let mut cache = self.liked_preparation.borrow_mut();
        if !cache.as_ref().is_some_and(|cache| {
            Arc::ptr_eq(&cache.snapshot, &snapshot)
                && cache.youtube_revision == self.yt_liked_revision
                && cache.youtube == is_yt
                && cache.query == q
        }) {
            let storage = cache
                .as_ref()
                .filter(|cache| {
                    Arc::ptr_eq(&cache.snapshot, &snapshot)
                        && cache.youtube_revision == self.yt_liked_revision
                        && cache.youtube == is_yt
                })
                .map(|cache| cache.tracks.storage.clone())
                .unwrap_or_else(|| {
                    Arc::new(if is_yt {
                        self.yt_liked_tracks.clone()
                    } else {
                        local_liked
                            .map(|playlist| {
                                playlist.tracks.iter().map(TrackSummary::from).collect()
                            })
                            .unwrap_or_default()
                    })
                });
            let indices = storage
                .iter()
                .enumerate()
                .filter(|(_, track)| {
                    q.is_empty()
                        || track.title.to_lowercase().contains(&q)
                        || track.artist.to_lowercase().contains(&q)
                        || track.album.to_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            *cache = Some(LikedPreparation {
                snapshot: snapshot.clone(),
                youtube_revision: self.yt_liked_revision,
                youtube: is_yt,
                query: q,
                tracks: Rc::new(OrderedTracks { storage, indices }),
            });
        }
        let tracks = cache.as_ref().unwrap().tracks.clone();
        let all_tracks = tracks.storage.clone();
        drop(cache);
        let cover = if !is_yt {
            local_liked
                .filter(|playlist| !playlist.custom_cover_uri.is_empty())
                .map(|playlist| playlist.custom_cover_uri.clone())
        } else {
            None
        }
        .or_else(|| {
            all_tracks
                .first()
                .and_then(|track| track.artwork_url.clone())
        });

        let liked_cover_label = "Liked".to_string();
        let art = artwork_tile(
            &self.artwork,
            cover.as_deref(),
            &liked_cover_label,
            168.0,
            12.0,
            theme,
            cx,
        );

        let play_q = tracks.clone();
        let shuffle_q = play_q.clone();

        let tint = artwork_tint(&self.artwork, cover.as_deref(), cx);
        let hero = hero_panel(theme, tint)
            .child(art)
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(hero_overline(
                        theme,
                        if is_yt { "YOUTUBE MUSIC" } else { "LOCAL COLLECTION" },
                    ))
                    .child(hero_title(theme, "Liked Songs"))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "{} · {} track{}",
                                if is_yt {
                                    if yt_connected {
                                        "Synced with YouTube Music"
                                    } else {
                                        "Connect YouTube Music to sync"
                                    }
                                } else {
                                    "Saved locally on this device"
                                },
                                all_tracks.len(),
                                if all_tracks.len() == 1 { "" } else { "s" }
                            )),
                    )
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("liked-play-all", theme)
                                    .primary()
                                    .leading(WaveIcon::Play)
                                    .label("Play")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if play_q.is_empty() {
                                            return;
                                        }
                                        let q_c =
                                            play_q.iter().map(TrackSummary::to_playable).collect();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, "Liked Songs", false, false)
                                                .await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("liked-shuffle", theme)
                                    .outline()
                                    .leading(WaveIcon::Shuffle)
                                    .label("Shuffle")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if shuffle_q.is_empty() {
                                            return;
                                        }
                                        let q_c = shuffle_q
                                            .iter()
                                            .map(TrackSummary::to_playable)
                                            .collect();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, "Liked Songs", true, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("liked-src-local", theme)
                                    .label("Local")
                                    .when(!is_yt, |b| b.primary())
                                    .when(is_yt, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.liked_source = LikedSource::Local;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                LwButton::new("liked-src-yt", theme)
                                    .label("YouTube Music")
                                    .when(is_yt, |b| b.primary())
                                    .when(!is_yt, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.liked_source = LikedSource::YouTube;
                                        if this.yt_liked_tracks.is_empty() {
                                            this.load_yt_liked(false, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(is_yt && yt_connected, |el| {
                                el.child(
                                    LwButton::new("liked-yt-sync", theme)
                                        .outline()
                                        .label(if self.yt_liked_loading {
                                            "Syncing…"
                                        } else {
                                            "Sync"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.load_yt_liked(true, cx);
                                        })),
                                )
                            }),
                    ),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(hero)
            .when_some(self.yt_liked_error.clone().filter(|_| is_yt), |el, err| {
                el.child(div().text_size(px(11.5)).text_color(theme.warn).child(err))
            })
            .child(div().w(px(300.0)).child(TextInput::new(&self.filter_input)));

        if tracks.is_empty() {
            col = col.child(
                EmptyState::new(
                    theme,
                    WaveIcon::Heart,
                    if is_yt && self.yt_liked_loading {
                        "Syncing YouTube Music likes…"
                    } else if is_yt {
                        "No YouTube Music liked songs"
                    } else {
                        "No local liked songs yet"
                    },
                )
                .description(if is_yt && self.yt_liked_loading {
                    "Fetching your liked songs from YouTube Music."
                } else if is_yt {
                    "Songs you like on YouTube Music or in LastWave while connected will appear here."
                } else {
                    "Tap the heart icon on any track to save it here."
                }),
            );
        } else {
            col = col.child(self.render_ordered_track_list(
                "liked-row",
                tracks,
                true,
                "Liked Songs",
                cx,
            ));
        }

        col.into_any_element()
    }

    fn render_albums_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let q = self.filter_query.trim().to_lowercase();
        let mut cache = self.albums_preparation.borrow_mut();
        if !cache.as_ref().is_some_and(|cache| {
            Arc::ptr_eq(&cache.source, &self.library_albums) && cache.query == q
        }) {
            let indices = Rc::new(
                self.library_albums
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| {
                        q.is_empty()
                            || a.title.to_lowercase().contains(&q)
                            || a.artist.to_lowercase().contains(&q)
                    })
                    .map(|(i, _)| i)
                    .collect(),
            );
            *cache = Some(GridPreparation {
                source: self.library_albums.clone(),
                query: q,
                indices,
            });
        }
        let indices = cache.as_ref().unwrap().indices.clone();
        drop(cache);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().w(px(280.0)).child(TextInput::new(&self.filter_input)))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(format!("{} albums", indices.len())),
            );

        if indices.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .child(
                    div()
                        .py_12()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("No albums in your library yet."),
                )
                .into_any_element();
        }

        let view = cx.entity().downgrade();
        let grid = crate::components::virtual_rows::virtual_grid(
            indices.len(),
            164.0,
            212.0,
            16.0,
            move |range, _, cx| {
                view.update(cx, |this, cx| this.render_albums_cards(range, &indices, cx))
                    .unwrap_or_default()
            },
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(grid)
            .into_any_element()
    }

    fn render_albums_cards(
        &self,
        range: std::ops::Range<usize>,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = &self.theme;
        let mut cards = Vec::with_capacity(range.len());
        for idx in range {
            let alb = &self.library_albums[indices[idx]];
            let title = alb.title.clone();
            let artist = alb.artist.clone();
            let art_url = alb.artwork_url.clone();
            let first = alb.first_track.clone();
            let art = artwork_tile(
                &self.artwork,
                art_url.as_deref(),
                &title,
                152.0,
                10.0,
                theme,
                cx,
            );
            let id_open = format!("local:{title}");

            let card = MediaCard::new(
                SharedString::from(format!("col-alb-{idx}")),
                art,
                alb.title.clone(),
                Some(format!("{} · {} tracks", alb.artist, alb.track_count).into()),
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.app_handle.open_album(
                    id_open.clone(),
                    title.clone(),
                    artist.clone(),
                    art_url.clone(),
                    cx,
                );
            }))
            .on_context_menu(cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                if let Some(tr) = first.clone() {
                    cx.stop_propagation();
                    this.app_handle.open_context_menu(tr, ev.position, cx);
                }
            }));
            cards.push(div().w(px(164.0)).child(card).into_any_element());
        }
        cards
    }

    fn render_artists_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let q = self.filter_query.trim().to_lowercase();
        let mut cache = self.artists_preparation.borrow_mut();
        if !cache.as_ref().is_some_and(|cache| {
            Arc::ptr_eq(&cache.source, &self.library_artists) && cache.query == q
        }) {
            let indices = Rc::new(
                self.library_artists
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| q.is_empty() || a.name.to_lowercase().contains(&q))
                    .map(|(i, _)| i)
                    .collect(),
            );
            *cache = Some(GridPreparation {
                source: self.library_artists.clone(),
                query: q,
                indices,
            });
        }
        let indices = cache.as_ref().unwrap().indices.clone();
        drop(cache);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().w(px(280.0)).child(TextInput::new(&self.filter_input)))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(format!("{} artists", indices.len())),
            );

        if indices.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(header)
                .child(
                    div()
                        .py_12()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("No artists in your library yet."),
                )
                .into_any_element();
        }

        let view = cx.entity().downgrade();
        let grid = crate::components::virtual_rows::virtual_grid(
            indices.len(),
            160.0,
            212.0,
            16.0,
            move |range, _, cx| {
                view.update(cx, |this, cx| {
                    this.render_artists_cards(range, &indices, cx)
                })
                .unwrap_or_default()
            },
        );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .child(grid)
            .into_any_element()
    }

    fn render_artists_cards(
        &self,
        range: std::ops::Range<usize>,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = &self.theme;
        let mut cards = Vec::with_capacity(range.len());
        for idx in range {
            let artist = &self.library_artists[indices[idx]];
            let name = artist.name.clone();
            let art_url = artist.artwork_url.clone();
            let art = artwork_tile(
                &self.artwork,
                art_url.as_deref(),
                &name,
                140.0,
                70.0,
                theme,
                cx,
            );
            let id_open = format!("name:{name}");
            let card = MediaCard::new(
                SharedString::from(format!("col-art-{idx}")),
                art,
                artist.name.clone(),
                Some(format!("{} songs", artist.track_count).into()),
                theme,
            )
            .artist(theme)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.app_handle
                    .open_artist(id_open.clone(), name.clone(), art_url.clone(), cx);
            }));
            cards.push(div().w(px(160.0)).child(card).into_any_element());
        }
        cards
    }

    fn render_downloads_overview(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let has_active = self.downloads.has_active();
        let header =
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                    "Offline lossless & opus downloads with embedded artwork and .lrc lyrics",
                ))
                .when(has_active, |el| {
                    el.child(
                        LwButton::new("col-dl-cancel-all", theme)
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
                        .py_12()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("No downloads yet. Right-click any track to download offline."),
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

            let dl_key_cancel = dl.key.clone();
            let dl_key_del = dl.key.clone();

            let mut row = div()
                .id(SharedString::from(format!("col-dl-row-{idx}")))
                .debug_selector(|| format!("download-row-{idx}"))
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
                        .debug_selector(|| format!("download-labels-{idx}"))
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
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(dl.title.clone()),
                                )
                                .when(!dl.badge.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.accent_soft)
                                            .text_size(px(10.0))
                                            .text_color(theme.accent)
                                            .child(dl.badge.clone()),
                                    )
                                }),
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
                    LwButton::new(SharedString::from(format!("col-dl-play-{idx}")), theme)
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
                    LwButton::new(SharedString::from(format!("col-dl-retry-{idx}")), theme)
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
                    LwButton::new(SharedString::from(format!("col-dl-cancel-{idx}")), theme)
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
                    LwButton::new(SharedString::from(format!("col-dl-del-{idx}")), theme)
                        .ghost()
                        .label("Delete")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state.downloads.delete(&dl_key_del);
                            this.on_download_progress(this.app_state.downloads.snapshot(), cx);
                        })),
                );
            }

            rows.push(row.into_any_element());
        }
        rows
    }

    fn render_history_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Recently played across Local & YouTube Music"),
            )
            .child(
                LwButton::new("col-hist-refresh", theme)
                    .outline()
                    .when(self.history_loading, |b| b.label("Refreshing…"))
                    .when(!self.history_loading, |b| {
                        b.child(icon_box(
                            theme.icon(WaveIcon::Refresh),
                            IconSize::Sm,
                            theme.text_primary,
                        ))
                        .child("Refresh")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_history(true, cx);
                    })),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .when_some(self.history_error.clone(), |el, err| {
                el.child(div().text_size(px(11.5)).text_color(theme.warn).child(err))
            });

        if self.history_tracks.is_empty() {
            col = col.child(
                div()
                    .py_12()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(if self.history_loading {
                        "Loading listening history..."
                    } else {
                        "No listening history yet. Play tracks locally or connect YouTube Music."
                    }),
            );
        } else {
            col = col.child(self.render_track_list(
                "hist-row",
                &self.history_tracks,
                true,
                "History",
                cx,
            ));
        }

        col.into_any_element()
    }

    fn render_yt_shelf_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Curated tracks from YouTube Music InnerTube feed"),
            )
            .child(
                LwButton::new("col-ytshelf-refresh", theme)
                    .outline()
                    .when(self.yt_shelf_loading, |b| b.label("Loading…"))
                    .when(!self.yt_shelf_loading, |b| {
                        b.child(icon_box(
                            theme.icon(WaveIcon::Refresh),
                            IconSize::Sm,
                            theme.text_primary,
                        ))
                        .child("Refresh")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_yt_shelf(true, cx);
                    })),
            );

        let mut col = div().flex().flex_col().gap_4().child(header);
        if self.yt_shelf_tracks.is_empty() {
            col = col.child(
                div()
                    .py_12()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child(if self.yt_shelf_loading {
                        "Loading YouTube Music shelf..."
                    } else {
                        "No shelf tracks loaded yet. Click Refresh to fetch InnerTube recommendations."
                    }),
            );
        } else {
            col = col.child(self.render_track_list(
                "ytshelf-row",
                &self.yt_shelf_tracks,
                true,
                "YouTube Music Shelf",
                cx,
            ));
        }
        col.into_any_element()
    }

    fn render_back_bar(&self, label: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                LwButton::new("col-detail-back", &self.theme)
                    .ghost()
                    .child(icon_box(
                        self.theme.icon(WaveIcon::ArrowLeft),
                        IconSize::Sm,
                        self.theme.text_primary,
                    ))
                    .child(label.to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_target(RouteTarget::None, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_album_detail(&self, st: &AlbumDetailState, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let art = artwork_tile(
            &self.artwork,
            st.artwork_url.as_deref(),
            &st.title,
            168.0,
            theme.radius_artwork,
            theme,
            cx,
        );
        let play_q: Vec<_> = st.tracks.iter().map(TrackSummary::to_playable).collect();
        let shuffle_q = play_q.clone();
        let queue_q = play_q.clone();
        let dl_tracks = st.tracks.clone();
        let album_title = st.title.clone();
        let artist_name = st.artist.clone();
        let meta = if st.year.is_empty() {
            format!("{} tracks", st.tracks.len())
        } else {
            format!("{} · {} tracks", st.year, st.tracks.len())
        };

        let tint = artwork_tint(&self.artwork, st.artwork_url.as_deref(), cx);
        let hero = hero_panel(theme, tint)
            .child(art)
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.0))
                    .flex()
                    .flex_col()
                    .child(hero_overline(theme, "ALBUM"))
                    .child(hero_title(theme, st.title.clone()).mt(px(4.0)))
                    .child(
                        div()
                            .mt(px(4.0))
                            .max_w(px(680.0))
                            .text_size(px(13.0))
                            .text_color(theme.text_secondary)
                            .when(!artist_name.is_empty(), |el| {
                                let a_name = artist_name.clone();
                                el.child(
                                    div()
                                        .id("alb-artist-link")
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.app_handle.open_artist(
                                                    format!("name:{a_name}"),
                                                    a_name.clone(),
                                                    None,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(artist_name.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt(px(4.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(meta),
                    )
                    .child(
                        div()
                            .mt(px(12.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("alb-play", theme)
                                    .primary()
                                    .leading(WaveIcon::Play)
                                    .label("Play Album")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if play_q.is_empty() {
                                            return;
                                        }
                                        let q_c = play_q.clone();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        let lbl = album_title.clone();
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, &lbl, false, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("alb-shuffle", theme)
                                    .outline()
                                    .leading(WaveIcon::Shuffle)
                                    .label("Shuffle")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if shuffle_q.is_empty() {
                                            return;
                                        }
                                        let q_c = shuffle_q.clone();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, "Album", true, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("alb-queue", theme)
                                    .outline()
                                    .leading(WaveIcon::AddToQueue)
                                    .label("Add to Queue")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if queue_q.is_empty() {
                                            return;
                                        }
                                        let q_c = queue_q.clone();
                                        let count = q_c.len();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.add_to_queue_all(q_c).await;
                                        });
                                        this.app_handle.show_toast(
                                            ToastSeverity::Info,
                                            format!("Added {count} tracks to queue"),
                                            None,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                LwButton::new("alb-download", theme)
                                    .ghost()
                                    .leading(WaveIcon::Download)
                                    .label("Save offline")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.save_offline(&dl_tracks, None, cx);
                                    })),
                            ),
                    ),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.render_back_bar("Back to Collections", cx))
            .child(hero);

        if st.loading && st.tracks.is_empty() {
            col = col.child(
                div()
                    .py_12()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Loading album tracks..."),
            );
        } else if let Some(ref err) = st.error {
            col = col.child(div().text_size(px(11.5)).text_color(theme.warn).child(err.clone()));
        } else {
            col = col.child(self.render_track_list("alb-row", &st.tracks, false, &st.title, cx));
        }

        col.into_any_element()
    }

    fn render_artist_detail(&self, st: &ArtistDetailState, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        if st.show_popular_tracks {
            let play_q: Vec<_> = st
                .top_tracks
                .iter()
                .map(TrackSummary::to_playable)
                .collect();
            return div()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    LwButton::new("art-pop-back", theme)
                        .ghost()
                        .child(icon_box(
                            theme.icon(WaveIcon::ArrowLeft),
                            IconSize::Sm,
                            theme.text_primary,
                        ))
                        .child(st.name.clone())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(DetailView::Artist(ref mut a)) = this.detail {
                                a.show_popular_tracks = false;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(22.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .child("Popular tracks"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(format!("{} tracks", st.top_tracks.len())),
                                ),
                        )
                        .child(
                            LwButton::new("art-pop-play", theme)
                                .primary()
                                .label("Play all")
                                .on_click(cx.listener(move |this, _, _, _| {
                                    if play_q.is_empty() {
                                        return;
                                    }
                                    let q_c = play_q.clone();
                                    let pb = Arc::clone(&this.app_state.playback);
                                    tokio::spawn(async move {
                                        pb.play_queue(q_c, 0, "Artist", false, false).await;
                                    });
                                })),
                        ),
                )
                .child(self.render_track_list("art-pop-row", &st.top_tracks, true, &st.name, cx))
                .into_any_element();
        }

        let banner = artwork_tile(
            &self.artwork,
            st.banner_url.as_deref(),
            &st.name,
            160.0,
            80.0,
            theme,
            cx,
        );
        let play_q: Vec<_> = st
            .top_tracks
            .iter()
            .map(TrackSummary::to_playable)
            .collect();
        let shuffle_q = play_q.clone();
        let artist_name = st.name.clone();
        let channel_id = st.channel_id.clone();
        let subscribed = st.subscribed;
        let follow_busy = st.follow_busy;

        let tint = artwork_tint(&self.artwork, st.banner_url.as_deref(), cx);
        let hero = hero_panel(theme, tint)
            .items_center()
            .child(banner)
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(hero_overline(theme, "ARTIST"))
                    .child(hero_title(theme, st.name.clone()))
                    .when(!st.monthly_listeners.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(st.monthly_listeners.clone()),
                        )
                    })
                    .when(!st.description.is_empty(), |el| {
                        let desc =
                            if !st.description_expanded && st.description.chars().count() > 160 {
                                let clipped: String = st.description.chars().take(160).collect();
                                format!("{clipped}…")
                            } else {
                                st.description.clone()
                            };
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(desc))
                                .when(st.description.chars().count() > 160, |d| {
                                    d.child(
                                        div()
                                            .id("art-desc-toggle")
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.accent)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    if let Some(DetailView::Artist(ref mut a)) =
                                                        this.detail
                                                    {
                                                        a.description_expanded =
                                                            !a.description_expanded;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                            .child(if st.description_expanded {
                                                "Less"
                                            } else {
                                                "More"
                                            }),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("art-play", theme)
                                    .primary()
                                    .leading(WaveIcon::Play)
                                    .label("Play")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if play_q.is_empty() {
                                            return;
                                        }
                                        let q_c = play_q.clone();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        let lbl = artist_name.clone();
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, &lbl, false, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("art-shuffle", theme)
                                    .outline()
                                    .leading(WaveIcon::Shuffle)
                                    .label("Shuffle")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if shuffle_q.is_empty() {
                                            return;
                                        }
                                        let q_c = shuffle_q.clone();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, "Artist", true, false).await;
                                        });
                                    })),
                            )
                            .when(!channel_id.is_empty(), |el| {
                                let ch = channel_id.clone();
                                el.child(
                                    LwButton::new("art-follow", theme)
                                        .when(subscribed, |b| {
                                            b.child(icon_box(
                                                theme.icon(WaveIcon::Check),
                                                IconSize::Sm,
                                                theme.on_accent,
                                            ))
                                            .child("Following")
                                        })
                                        .when(!subscribed, |b| b.child("Follow"))
                                        .when(subscribed, |b| b.primary())
                                        .when(!subscribed, |b| b.outline())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if follow_busy
                                                || !this.app_state.tube.connection().connected
                                            {
                                                return;
                                            }
                                            let next = !subscribed;
                                            if let Some(DetailView::Artist(ref mut a)) = this.detail
                                            {
                                                a.subscribed = next;
                                                a.follow_busy = true;
                                            }
                                            cx.notify();
                                            let tube = Arc::clone(&this.app_state.tube);
                                            let ch_c = ch.clone();
                                            let handle = this.app_handle.clone();
                                            cx.spawn(async move |view, cx| {
                                                let ok =
                                                    tube.set_channel_subscribed(&ch_c, next).await;
                                                let _ = view.update(cx, |v, cx| {
                                                    if let Some(DetailView::Artist(ref mut a)) =
                                                        v.detail
                                                    {
                                                        a.follow_busy = false;
                                                        if !ok {
                                                            a.subscribed = !next;
                                                        }
                                                    }
                                                    cx.notify();
                                                });
                                                if !ok {
                                                    let _ = cx.update(|cx| {
                                                        handle.show_toast(
                                                            ToastSeverity::Warning,
                                                            "Could not update subscription",
                                                            None,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            })
                                            .detach();
                                        })),
                                )
                            }),
                    ),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.render_back_bar("Back to Collections", cx))
            .child(hero);

        if let Some(ref latest) = st.latest_release {
            let l_id = latest.id.clone();
            let l_title = latest.title.clone();
            let l_artist = latest.artist.clone();
            let l_art = latest.artwork_url.clone();
            let art_tile = artwork_tile(
                &self.artwork,
                l_art.as_deref(),
                &l_title,
                76.0,
                (theme.radius).clamp(6.0, 10.0),
                theme,
                cx,
            );
            let hover_bg = theme.surface_hover;
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Latest release"),
                    )
                    .child(
                        div()
                            .id("art-latest-release")
                            .max_w(px(420.0))
                            .p_2p5()
                            .rounded(px((theme.radius + 2.0).max(10.0)))
                            .bg(theme.bg_elevated)
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap_3()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.app_handle.open_album(
                                        l_id.clone(),
                                        l_title.clone(),
                                        l_artist.clone(),
                                        l_art.clone(),
                                        cx,
                                    );
                                }),
                            )
                            .child(art_tile)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_size(px(11.5)).text_color(theme.text_secondary).child(
                                        if latest.year.is_empty() {
                                            latest.release_type.clone()
                                        } else {
                                            format!("{} · {}", latest.year, latest.release_type)
                                        },
                                    ))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(latest.title.clone()),
                                    ),
                            ),
                    ),
            );
        }

        if !st.top_tracks.is_empty() {
            let preview_count = st.top_tracks.len().min(10);
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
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
                                    .child("Popular tracks"),
                            )
                            .when(st.top_tracks.len() > 10, |el| {
                                el.child(
                                    LwButton::new("art-show-all-popular", theme)
                                        .ghost()
                                        .label("Show all")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(DetailView::Artist(ref mut a)) = this.detail
                                            {
                                                a.show_popular_tracks = true;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                    .child(self.render_track_list(
                        "art-top-row",
                        &st.top_tracks[..preview_count],
                        false,
                        &st.name,
                        cx,
                    )),
            );
        }

        let hover_bg = theme.surface_hover;
        let render_release_shelf =
            |shelf_id: &str, title: &str, items: &[ArtistReleaseCard], cx: &mut Context<Self>| {
                let mut row = div().flex().flex_wrap().gap_4();
                for (idx, rel) in items.iter().enumerate() {
                    let r_id = rel.id.clone();
                    let r_title = rel.title.clone();
                    let r_artist = rel.artist.clone();
                    let r_art = rel.artwork_url.clone();
                    let art = artwork_tile(
                        &self.artwork,
                        r_art.as_deref(),
                        &r_title,
                        152.0,
                        10.0,
                        theme,
                        cx,
                    );
                    let meta = if rel.year.is_empty() {
                        rel.release_type.clone()
                    } else {
                        format!("{} · {}", rel.year, rel.release_type)
                    };
                    let card = MediaCard::new(
                        SharedString::from(format!("art-rel-{shelf_id}-{idx}")),
                        art,
                        rel.title.clone(),
                        Some(meta.into()),
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app_handle.open_album(
                            r_id.clone(),
                            r_title.clone(),
                            r_artist.clone(),
                            r_art.clone(),
                            cx,
                        );
                    }));
                    row = row.child(div().w(px(164.0)).child(card));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(title.to_string()),
                    )
                    .child(row)
            };

        if !st.essential_albums.is_empty() {
            col = col.child(render_release_shelf(
                "essential",
                "Essential albums",
                &st.essential_albums,
                cx,
            ));
        }
        if !st.albums.is_empty() {
            col = col.child(render_release_shelf("albums", "Albums", &st.albums, cx));
        }
        if !st.singles.is_empty() {
            col = col.child(render_release_shelf(
                "singles",
                "Singles & EPs",
                &st.singles,
                cx,
            ));
        }

        for (s_idx, shelf) in st.extra_shelves.iter().enumerate() {
            let entities: Vec<&YouTubeMusicEntity> = shelf
                .entities
                .iter()
                .filter(|e| e.kind != YouTubeEntityKind::Album)
                .collect();
            if entities.is_empty() && shelf.tracks.is_empty() && shelf.track_cards.is_empty() {
                continue;
            }
            let mut row = div().flex().flex_wrap().gap_4();
            for (e_idx, ent) in entities.into_iter().enumerate() {
                let ent_c = ent.clone();
                let is_artist = ent.kind == YouTubeEntityKind::Artist;
                let art_url = if ent.artwork_url.is_empty() {
                    None
                } else {
                    Some(ent.artwork_url.clone())
                };
                let art = artwork_tile(
                    &self.artwork,
                    art_url.as_deref(),
                    &ent.name,
                    132.0,
                    if is_artist {
                        66.0
                    } else {
                        (theme.radius + 2.0).max(8.0)
                    },
                    theme,
                    cx,
                );
                row = row.child(
                    div()
                        .id(SharedString::from(format!("art-xshelf-{s_idx}-{e_idx}")))
                        .w(px(154.0))
                        .p_2p5()
                        .rounded(px((theme.radius + 4.0).max(10.0)))
                        .bg(theme.bg_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| match ent_c.kind {
                                YouTubeEntityKind::Artist => {
                                    let target_id = if ent_c.browse_id.is_empty() {
                                        format!("name:{}", ent_c.name)
                                    } else {
                                        ent_c.browse_id.clone()
                                    };
                                    this.app_handle.open_artist(
                                        target_id,
                                        ent_c.name.clone(),
                                        art_url.clone(),
                                        cx,
                                    );
                                }
                                YouTubeEntityKind::Album => {
                                    this.app_handle.open_album(
                                        ent_c.browse_id.clone(),
                                        ent_c.name.clone(),
                                        ent_c.artist.clone(),
                                        art_url.clone(),
                                        cx,
                                    );
                                }
                                YouTubeEntityKind::Playlist | YouTubeEntityKind::Mix => {
                                    let pid = if !ent_c.playlist_id.is_empty() {
                                        ent_c.playlist_id.clone()
                                    } else {
                                        ent_c.browse_id.clone()
                                    };
                                    this.app_handle.open_playlist(
                                        pid,
                                        ent_c.name.clone(),
                                        PlaylistSource::YouTube,
                                        cx,
                                    );
                                }
                            }),
                        )
                        .child(art)
                        .child(
                            div()
                                .w_full()
                                .text_center()
                                .truncate()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(ent.name.clone()),
                        ),
                );
            }

            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child(shelf.title.clone()),
                    )
                    .child(row),
            );
        }

        if st.loading && st.top_tracks.is_empty() {
            col = col.child(
                div()
                    .py_8()
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary)
                    .child("Loading artist discography..."),
            );
        } else if let Some(ref err) = st.error {
            let retry = self.route_target.clone();
            col = col.child(
                EmptyState::new(theme, WaveIcon::Artist, err.clone())
                    .description("Check your connection, or search for the artist instead.")
                    .action(
                        LwButton::new("art-retry", theme)
                            .outline()
                            .leading(WaveIcon::Refresh)
                            .label("Try again")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_target(retry.clone(), cx);
                            })),
                    ),
            );
        }

        col.into_any_element()
    }

    fn render_playlist_detail(
        &self,
        st: &PlaylistDetailState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        // For Local playlists, read live SavedPlaylist from PlaylistRepository so edits via ModalHost/ContextMenu reflect immediately.
        let snapshot = self.app_state.playlists.snapshot();
        let live_local = (st.source == PlaylistSource::Local)
            .then(|| {
                st.id
                    .parse::<i64>()
                    .ok()
                    .and_then(|id| snapshot.iter().find(|p| p.id == id))
            })
            .flatten();

        let title = live_local
            .as_ref()
            .map(|p| p.title.clone())
            .unwrap_or_else(|| st.title.clone());
        let subtitle = live_local
            .as_ref()
            .map(|p| {
                if p.subtitle.is_empty() {
                    "Local playlist".to_string()
                } else {
                    p.subtitle.clone()
                }
            })
            .unwrap_or_else(|| st.subtitle.clone());
        let is_pinned = live_local.as_ref().is_some_and(|p| p.is_pinned);
        let can_edit_local = live_local
            .as_ref()
            .is_some_and(|p| p.mode == "custom" || p.mode == "library");
        let numeric_id = live_local.as_ref().map(|p| p.id).unwrap_or(0);

        let key = (
            st.id.clone(),
            self.detail_gen,
            st.tracks.as_ptr() as usize,
            st.tracks.len(),
            self.filter_query.trim().to_lowercase(),
            st.sort_by,
            st.sort_asc,
        );
        let mut cache = self.playlist_preparation.borrow_mut();
        if !cache
            .as_ref()
            .is_some_and(|cache| Arc::ptr_eq(&cache.snapshot, &snapshot) && cache.key == key)
        {
            let storage = cache
                .as_ref()
                .filter(|cache| {
                    Arc::ptr_eq(&cache.snapshot, &snapshot)
                        && cache.key.0 == key.0
                        && cache.key.1 == key.1
                        && cache.key.2 == key.2
                        && cache.key.3 == key.3
                })
                .map(|cache| cache.tracks.storage.clone())
                .unwrap_or_else(|| {
                    Arc::new(if let Some(pl) = live_local {
                        pl.tracks.iter().map(TrackSummary::from).collect()
                    } else {
                        st.tracks.clone()
                    })
                });
            let mut indices: Vec<usize> = (0..storage.len())
                .filter(|&i| {
                    let t = &storage[i];
                    key.4.is_empty()
                        || t.title.to_lowercase().contains(&key.4)
                        || t.artist.to_lowercase().contains(&key.4)
                        || t.album.to_lowercase().contains(&key.4)
                })
                .collect();
            match st.sort_by {
                PlaylistSortBy::Custom => {}
                PlaylistSortBy::Title => {
                    indices.sort_by_cached_key(|&i| (storage[i].title.to_lowercase(), i))
                }
                PlaylistSortBy::Artist => {
                    indices.sort_by_cached_key(|&i| (storage[i].artist.to_lowercase(), i))
                }
                PlaylistSortBy::Duration => indices.sort_by_key(|&i| (storage[i].duration_ms, i)),
            }
            if !st.sort_asc {
                indices.reverse();
            }
            *cache = Some(PlaylistPreparation {
                snapshot: snapshot.clone(),
                key,
                tracks: Rc::new(OrderedTracks { storage, indices }),
            });
        }
        let tracks = cache.as_ref().unwrap().tracks.clone();
        let all_tracks = tracks.storage.clone();
        drop(cache);

        let artwork_url = live_local
            .as_ref()
            .and_then(|p| {
                if !p.custom_cover_uri.is_empty() {
                    Some(p.custom_cover_uri.clone())
                } else {
                    all_tracks.first().and_then(|t| t.artwork_url.clone())
                }
            })
            .or_else(|| st.artwork_url.clone());

        let overline = match st.source {
            PlaylistSource::Local => "PLAYLIST",
            PlaylistSource::YouTube => "YOUTUBE MUSIC PLAYLIST",
            PlaylistSource::Spotify => "SPOTIFY PLAYLIST",
        };
        let art = artwork_tile(
            &self.artwork,
            artwork_url.as_deref(),
            &title,
            168.0,
            (theme.radius + 4.0).max(12.0),
            theme,
            cx,
        );

        let play_q = tracks.clone();
        let shuffle_q = tracks.clone();
        let queue_q = tracks.clone();
        let export_tracks_m3u = all_tracks.clone();
        let export_tracks_csv = all_tracks.clone();
        let download_tracks = all_tracks.clone();
        let title_download = title.clone();
        let title_m3u = title.clone();
        let title_csv = title.clone();
        let title_play = title.clone();
        let title_rename = title.clone();
        let title_del = title.clone();

        let tint = artwork_tint(&self.artwork, artwork_url.as_deref(), cx);
        let hero = hero_panel(theme, tint)
            .child(art)
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(hero_overline(theme, overline))
                    .child(hero_title(theme, title.clone()))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "{} · {} track{}",
                                subtitle,
                                all_tracks.len(),
                                if all_tracks.len() == 1 { "" } else { "s" }
                            )),
                    )
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("pl-play-all", theme)
                                    .primary()
                                    .leading(WaveIcon::Play)
                                    .label("Play All")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if play_q.is_empty() {
                                            return;
                                        }
                                        let q_c =
                                            play_q.iter().map(TrackSummary::to_playable).collect();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        let lbl = title_play.clone();
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, &lbl, false, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("pl-shuffle", theme)
                                    .outline()
                                    .leading(WaveIcon::Shuffle)
                                    .label("Shuffle")
                                    .on_click(cx.listener(move |this, _, _, _| {
                                        if shuffle_q.is_empty() {
                                            return;
                                        }
                                        let q_c = shuffle_q
                                            .iter()
                                            .map(TrackSummary::to_playable)
                                            .collect();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.play_queue(q_c, 0, "Playlist", true, false).await;
                                        });
                                    })),
                            )
                            .child(
                                LwButton::new("pl-add-queue", theme)
                                    .outline()
                                    .icon()
                                    .leading(WaveIcon::AddToQueue)
                                    .tooltip("Add to queue")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if queue_q.is_empty() {
                                            return;
                                        }
                                        let q_c: Vec<_> =
                                            queue_q.iter().map(TrackSummary::to_playable).collect();
                                        let count = q_c.len();
                                        let pb = Arc::clone(&this.app_state.playback);
                                        tokio::spawn(async move {
                                            pb.add_to_queue_all(q_c).await;
                                        });
                                        this.app_handle.show_toast(
                                            ToastSeverity::Info,
                                            format!("Added {count} tracks to queue"),
                                            None,
                                            cx,
                                        );
                                    })),
                            )
                            .when(
                                st.source == PlaylistSource::Local && numeric_id != 0,
                                |el| {
                                    el.child(
                                        LwButton::new("pl-pin", theme)
                                            .label(if is_pinned { "Pinned" } else { "Pin" })
                                            .when(is_pinned, |b| b.primary())
                                            .when(!is_pinned, |b| b.outline())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.app_state
                                                    .playlists
                                                    .set_pinned(numeric_id, !is_pinned);
                                                cx.notify();
                                            })),
                                    )
                                },
                            )
                            .child(
                                LwButton::new("pl-download", theme)
                                    .outline()
                                    .icon()
                                    .leading(WaveIcon::Download)
                                    .tooltip("Save every track into a folder named after this playlist")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.save_offline(&download_tracks, Some(&title_download), cx);
                                    })),
                            )
                            .child(
                                LwButton::new("pl-export-m3u", theme)
                                    .ghost()
                                    .label("Export M3U")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.export_playlist_file(
                                            &title_m3u,
                                            &export_tracks_m3u,
                                            "m3u",
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                LwButton::new("pl-export-csv", theme)
                                    .ghost()
                                    .label("Export CSV")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.export_playlist_file(
                                            &title_csv,
                                            &export_tracks_csv,
                                            "csv",
                                            cx,
                                        );
                                    })),
                            )
                            .when(can_edit_local, |el| {
                                let t_ren = title_rename.clone();
                                el.child(
                                    LwButton::new("pl-rename", theme)
                                        .ghost()
                                        .icon()
                                    .leading(WaveIcon::Edit)
                                    .tooltip("Rename")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                            this.app_handle.open_modal(
                                                ModalKind::RenamePlaylist {
                                                    id: numeric_id,
                                                    current_title: t_ren.clone(),
                                                    remote_id: None,
                                                },
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    LwButton::new("pl-delete-ask", theme)
                                        .ghost()
                                        .icon()
                                    .leading(WaveIcon::Trash)
                                    .tooltip("Delete playlist")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(DetailView::Playlist(ref mut p)) =
                                                this.detail
                                            {
                                                p.confirm_delete = !p.confirm_delete;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    ),
            );

        let mut col = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.render_back_bar("Back to Playlists", cx))
            .child(hero);

        if st.confirm_delete && can_edit_local {
            col = col.child(
                div()
                    .p_3()
                    .rounded(px(theme.radius))
                    .bg(with_alpha(theme.danger, 0.14))
                    .border_1()
                    .border_color(with_alpha(theme.danger, 0.35))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(format!(
                                "Delete playlist \"{title_del}\" from your library?"
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                LwButton::new("pl-delete-cancel", theme)
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(DetailView::Playlist(ref mut p)) = this.detail {
                                            p.confirm_delete = false;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                LwButton::new("pl-delete-confirm", theme)
                                    .primary()
                                    .label("Confirm Delete")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.app_state.playlists.delete(numeric_id);
                                        this.app_handle.show_toast(
                                            ToastSeverity::Info,
                                            format!("Deleted \"{title_del}\""),
                                            None,
                                            cx,
                                        );
                                        this.open_target(RouteTarget::None, cx);
                                    })),
                            ),
                    ),
            );
        }

        if can_edit_local {
            let mut add_box = div()
                .p_3()
                .rounded(px(theme.radius))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(TextInput::new(&self.add_track_input)),
                        )
                        .child(
                            LwButton::new("pl-add-search-btn", theme)
                                .outline()
                                .label(if self.add_track_busy {
                                    "Searching…"
                                } else {
                                    "Find track to add"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_tracks_to_add(cx);
                                })),
                        ),
                );

            if !self.add_track_results.is_empty() {
                let mut res_list = div().flex().flex_col().gap_1();
                for (r_idx, hit) in self.add_track_results.iter().enumerate() {
                    let hit_c = hit.clone();
                    let pl_title = title.clone();
                    res_list = res_list.child(
                        div()
                            .id(SharedString::from(format!("pl-add-hit-{r_idx}")))
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(6.0))
                            .bg(theme.surface_overlay)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_primary)
                                    .child(format!("{} — {}", hit.title, hit.artist)),
                            )
                            .child(
                                LwButton::new(
                                    SharedString::from(format!("pl-add-do-{r_idx}")),
                                    theme,
                                )
                                .primary()
                                .child(icon_box(
                                    theme.icon(WaveIcon::Plus),
                                    IconSize::Sm,
                                    theme.on_accent,
                                ))
                                .child("Add")
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let added = this
                                            .app_state
                                            .playlists
                                            .add_track(numeric_id, hit_c.to_stored());
                                        this.app_handle.show_toast(
                                            if added {
                                                ToastSeverity::Success
                                            } else {
                                                ToastSeverity::Info
                                            },
                                            if added {
                                                format!(
                                                    "Added \"{}\" to \"{pl_title}\"",
                                                    hit_c.title
                                                )
                                            } else {
                                                "Track already in playlist".to_string()
                                            },
                                            None,
                                            cx,
                                        );
                                        cx.notify();
                                    },
                                )),
                            ),
                    );
                }
                add_box = add_box.child(res_list);
            }
            col = col.child(add_box);
        }

        if all_tracks.is_empty() {
            if st.loading {
                col = col.child(
                    div()
                        .py_12()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Loading playlist tracks..."),
                );
            } else if let Some(ref err) = st.error {
                col = col.child(div().text_size(px(11.5)).text_color(theme.warn).child(err.clone()));
            } else {
                col = col.child(
                    div()
                        .py_12()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(
                            "Playlist is empty. Search above or right-click any track to add it.",
                        ),
                );
            }
            return col.into_any_element();
        }

        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().w(px(280.0)).child(TextInput::new(&self.filter_input)))
            .child(
                LwButton::new("pl-sort-cycle", theme)
                    .outline()
                    .child(icon_box(
                        theme.icon(if st.sort_asc {
                            WaveIcon::SortUp
                        } else {
                            WaveIcon::SortDown
                        }),
                        IconSize::Sm,
                        theme.text_primary,
                    ))
                    .child(format!("Sort: {}", st.sort_by.label()))
                    .tooltip("Cycle sort order")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(DetailView::Playlist(ref mut p)) = this.detail {
                            p.sort_by = p.sort_by.next();
                            cx.notify();
                        }
                    })),
            )
            .child(
                LwButton::new("pl-sort-dir", theme)
                    .ghost()
                    .label(if st.sort_asc { "Asc" } else { "Desc" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(DetailView::Playlist(ref mut p)) = this.detail {
                            p.sort_asc = !p.sort_asc;
                            cx.notify();
                        }
                    })),
            )
            .child({
                let rows = tracks.clone();
                LwButton::new("pl-select-all", theme)
                    .ghost()
                    .label("Select all")
                    .tooltip("Or Ctrl-click and Shift-click rows to pick some")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = rows.iter().map(TrackSummary::queue_key).collect();
                        cx.notify();
                    }))
            });

        col = col.child(controls);
        if !self.selected.is_empty() {
            // Rows hidden by the filter are left out, so nothing unseen is changed.
            let chosen: Vec<TrackSummary> = tracks
                .iter()
                .filter(|t| self.selected.contains(&t.queue_key()))
                .cloned()
                .collect();
            if !chosen.is_empty() {
                col = col.child(self.render_selection_bar(chosen, numeric_id, can_edit_local, cx));
            }
        }

        let remote_id = (st.source == PlaylistSource::YouTube).then(|| st.id.clone());
        let view = cx.entity().downgrade();
        let list = crate::components::virtual_rows::virtual_rows(
            tracks.len(),
            56.0,
            gpui::rems(0.125),
            move |range, _, cx| {
                view.update(cx, |this, cx| {
                    this.render_playlist_rows(
                        range,
                        &tracks,
                        &title,
                        numeric_id,
                        can_edit_local,
                        &remote_id,
                        cx,
                    )
                })
                .unwrap_or_default()
            },
        );
        col.child(list).into_any_element()
    }

    fn render_playlist_rows(
        &self,
        range: std::ops::Range<usize>,
        tracks: &Rc<OrderedTracks>,
        title: &str,
        numeric_id: i64,
        can_edit_local: bool,
        remote_id_opt: &Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = &self.theme;
        let snap = self.app_state.playback.snapshot();
        let current_id = snap.current.as_ref().map(|t| t.media_id());
        let is_playing = snap.is_playing;
        let liked_keys = self.app_state.playlists.liked_key_set();
        let hover_bg = theme.surface_hover;

        let mut rows = Vec::with_capacity(range.len());
        for idx in range {
            let tr = &tracks[idx];
            let is_cur = current_id.as_deref() == Some(tr.id.as_str());
            let row_key = tr.queue_key();
            let is_liked = liked_keys.contains(&row_key);
            let is_picked = self.selected.contains(&row_key);
            let art = artwork_tile(
                &self.artwork,
                tr.artwork_url.as_deref(),
                &tr.title,
                40.0,
                (theme.radius - 2.0).max(4.0),
                theme,
                cx,
            );
            let q = Rc::clone(tracks);
            let tr_ctx = tr.clone();
            let tr_more = tr.clone();
            let tr_like = tr.clone();
            let tr_rm = tr.clone();
            let rid_ctx = remote_id_opt.clone();
            let rid_more = remote_id_opt.clone();
            let lbl = title.to_string();
            let dur = if tr.duration_ms > 0 {
                tr.format_duration()
            } else {
                "--:--".to_string()
            };

            let mut row = div()
                .id(SharedString::from(format!("pl-track-row-{idx}")))
                .h(px(56.0))
                .w_full()
                .px_3()
                .rounded(px(theme.radius))
                .bg(if is_cur || is_picked {
                    theme.accent_soft
                } else {
                    gpui::rgba(0x00000000)
                })
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        if ev.modifiers.secondary() || ev.modifiers.shift {
                            let keys: Vec<String> =
                                q.iter().map(TrackSummary::queue_key).collect();
                            pick_rows(
                                &mut this.selected,
                                &mut this.select_anchor,
                                &keys,
                                idx,
                                ev.modifiers.shift,
                            );
                            cx.notify();
                            return;
                        }
                        // Materialize playback data only on click.
                        let q_c = q.iter().map(TrackSummary::to_playable).collect();
                        let pb = Arc::clone(&this.app_state.playback);
                        let l_c = lbl.clone();
                        tokio::spawn(async move {
                            pb.play_queue(q_c, idx, &l_c, false, false).await;
                        });
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.app_handle.open_context_menu_with_origin(
                            tr_ctx.clone(),
                            ev.position,
                            ContextMenuOrigin::Playlist {
                                playlist_id: numeric_id,
                                remote_id: rid_ctx.clone(),
                                index: idx,
                            },
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .w(px(28.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(if is_cur {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .child(if is_picked {
                            icon_box(theme.icon(WaveIcon::Check), IconSize::Xs, theme.accent)
                                .into_any_element()
                        } else if is_cur && is_playing {
                            icon_box(theme.icon(WaveIcon::Play), IconSize::Xs, theme.accent)
                                .into_any_element()
                        } else if is_cur {
                            icon_box(theme.icon(WaveIcon::Pause), IconSize::Xs, theme.accent)
                                .into_any_element()
                        } else {
                            format!("{}", idx + 1).into_any_element()
                        }),
                )
                .child(art)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_cur {
                                    theme.accent
                                } else {
                                    theme.text_primary
                                })
                                .child(tr.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .child(tr.artist.clone()),
                        ),
                )
                .when(!tr.album.is_empty(), |el| {
                    el.child(
                        div()
                            .w(px(170.0))
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child(tr.album.clone()),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("pl-like-{idx}")))
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(if is_liked {
                            theme.accent
                        } else {
                            theme.text_secondary
                        })
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_like_track(&tr_like, cx);
                            }),
                        )
                        .child(icon_box(
                            theme.icon(if is_liked {
                                WaveIcon::HeartFilled
                            } else {
                                WaveIcon::Heart
                            }),
                            IconSize::Sm,
                            if is_liked {
                                theme.accent
                            } else {
                                theme.text_secondary
                            },
                        )),
                )
                .child(
                    div()
                        .w(px(48.0))
                        .text_right()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child(dur),
                );

            if can_edit_local {
                row = row.child(
                    div()
                        .id(SharedString::from(format!("pl-rm-{idx}")))
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(theme.text_tertiary)
                        .hover(move |s| s.bg(hover_bg).text_color(theme.danger))
                        .tooltip(|window, cx| {
                            Tooltip::new("Remove from playlist").build(window, cx)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let key = tr_rm.to_stored().key();
                                this.app_state.playlists.remove_track(numeric_id, &key);
                                cx.notify();
                            }),
                        )
                        .child(icon_box(
                            theme.icon(WaveIcon::Close),
                            IconSize::Xs,
                            theme.text_tertiary,
                        )),
                );
            }

            row = row.child(
                div()
                    .id(SharedString::from(format!("pl-more-{idx}")))
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.text_secondary)
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.app_handle.open_context_menu_with_origin(
                                tr_more.clone(),
                                ev.position,
                                ContextMenuOrigin::Playlist {
                                    playlist_id: numeric_id,
                                    remote_id: rid_more.clone(),
                                    index: idx,
                                },
                                cx,
                            );
                        }),
                    )
                    .child(icon_box(
                        theme.icon(WaveIcon::More),
                        IconSize::Sm,
                        theme.text_secondary,
                    )),
            );

            rows.push(row.into_any_element());
        }

        rows
    }
}

fn apply_artist_page(
    st: &mut ArtistDetailState,
    page: lastwave_core::extractor::innertube_api::YtArtistPage,
) {
    if !page.name.is_empty() {
        st.name = page.name.clone();
    }
    if !page.description.is_empty() {
        st.description = page.description;
    }
    if !page.monthly_listeners.is_empty() {
        st.monthly_listeners = page.monthly_listeners;
    }
    if !page.banner_url.is_empty() {
        st.banner_url = Some(page.banner_url);
    }
    if !page.channel_id.is_empty() && st.channel_id != page.channel_id {
        st.channel_id = page.channel_id;
        st.subscribed = page.subscribed;
    }
    if !page.songs.is_empty() {
        st.top_tracks = page.songs.iter().map(TrackSummary::from).collect();
    }
    if !page.shelves.is_empty() {
        let parsed = parse_artist_releases(&page.shelves, &st.name);
        st.albums = parsed.albums;
        st.singles = parsed.singles;
        st.essential_albums = parsed.essential_albums;
        st.latest_release = parsed.latest_release;
        st.extra_shelves = page
            .shelves
            .into_iter()
            .filter(|s| {
                let t = s.title.trim().to_ascii_lowercase();
                t != "albums"
                    && !t.starts_with("singles")
                    && t != "essential albums"
                    && t != "latest release"
                    && t != "latest releases"
                    && t != "new release"
                    && t != "new releases"
            })
            .collect();
    }
}

struct ParsedArtistReleases {
    albums: Vec<ArtistReleaseCard>,
    singles: Vec<ArtistReleaseCard>,
    essential_albums: Vec<ArtistReleaseCard>,
    latest_release: Option<ArtistReleaseCard>,
}

fn parse_artist_releases(shelves: &[YtHomeShelf], artist_name: &str) -> ParsedArtistReleases {
    let mut map: HashMap<String, ArtistReleaseCard> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut essential_ids: HashSet<String> = HashSet::new();
    let mut featured_id: Option<String> = None;

    for shelf in shelves {
        let title_lower = shelf.title.trim().to_ascii_lowercase();
        if title_lower == "featured on"
            || title_lower == "appears on"
            || title_lower == "related albums"
        {
            continue;
        }
        let is_latest = title_lower == "latest release"
            || title_lower == "latest releases"
            || title_lower == "new release"
            || title_lower == "new releases";
        let is_essential = title_lower == "essential albums";
        let is_singles_shelf = title_lower.starts_with("singles");

        for ent in &shelf.entities {
            if ent.kind != YouTubeEntityKind::Album || ent.browse_id.is_empty() {
                continue;
            }
            let sub_lower = ent.subtitle.to_ascii_lowercase();
            let year = extract_year(&ent.subtitle);
            let rel_type =
                if sub_lower.contains("ep") || ent.name.to_ascii_lowercase().ends_with("- ep") {
                    "EP".to_string()
                } else if sub_lower.contains("single")
                    || is_singles_shelf
                    || ent.name.to_ascii_lowercase().ends_with("- single")
                {
                    "Single".to_string()
                } else {
                    "Album".to_string()
                };

            if !map.contains_key(&ent.browse_id) {
                order.push(ent.browse_id.clone());
            }
            let art_opt = if ent.artwork_url.is_empty() {
                None
            } else {
                Some(ent.artwork_url.clone())
            };
            let prev = map.get(&ent.browse_id);
            let card = ArtistReleaseCard {
                id: ent.browse_id.clone(),
                title: ent.name.clone(),
                artist: if !ent.artist.is_empty() {
                    ent.artist.clone()
                } else {
                    prev.map(|p| p.artist.clone())
                        .unwrap_or_else(|| artist_name.to_string())
                },
                year: if !year.is_empty() {
                    year
                } else {
                    prev.map(|p| p.year.clone()).unwrap_or_default()
                },
                release_type: rel_type,
                artwork_url: art_opt.or_else(|| prev.and_then(|p| p.artwork_url.clone())),
                is_essential: is_essential || prev.is_some_and(|p| p.is_essential),
            };
            map.insert(ent.browse_id.clone(), card);
            if is_latest && featured_id.is_none() {
                featured_id = Some(ent.browse_id.clone());
            }
            if is_essential {
                essential_ids.insert(ent.browse_id.clone());
            }
        }
    }

    let all: Vec<ArtistReleaseCard> = order.into_iter().filter_map(|id| map.remove(&id)).collect();
    let latest_release = featured_id
        .as_deref()
        .and_then(|id| all.iter().find(|r| r.id == id).cloned())
        .or_else(|| all.first().cloned());
    let essential_albums: Vec<ArtistReleaseCard> = all
        .iter()
        .filter(|r| essential_ids.contains(&r.id) || r.is_essential)
        .cloned()
        .collect();
    let albums: Vec<ArtistReleaseCard> = all
        .iter()
        .filter(|r| r.release_type == "Album")
        .cloned()
        .collect();
    let singles: Vec<ArtistReleaseCard> = all
        .iter()
        .filter(|r| r.release_type != "Album")
        .cloned()
        .collect();

    ParsedArtistReleases {
        albums,
        singles,
        essential_albums,
        latest_release,
    }
}

fn extract_year(s: &str) -> String {
    for tok in s.split(|c: char| !c.is_ascii_digit()) {
        if tok.len() == 4 && (tok.starts_with("19") || tok.starts_with("20")) {
            return tok.to_string();
        }
    }
    String::new()
}

impl Render for CollectionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport_w = f32::from(window.viewport_size().width);
        let theme = &self.theme;

        if let Some(ref detail) = self.detail {
            let body = match detail {
                DetailView::Album(st) => self.render_album_detail(st, cx),
                DetailView::Artist(st) => self.render_artist_detail(st, cx),
                DetailView::Playlist(st) => self.render_playlist_detail(st, cx),
            };
            return div()
                .size_full()
                .bg(theme.page_bg)
                .child(
                    div()
                        .id("collections-detail-scroll")
                        .size_full()
                        .min_h_0()
                        .scroll_y("scroll:views/collections.rs:4488")
                        .px(px(32.0))
                        .pt(px(32.0))
                        .pb(px(40.0))
                        .child(body),
                )
                .into_any_element();
        }

        let tabs = [
            (CollectionsTab::Playlists, "Playlists"),
            (CollectionsTab::LikedSongs, "Liked Songs"),
            (CollectionsTab::Albums, "Albums"),
            (CollectionsTab::Artists, "Artists"),
            (CollectionsTab::Downloads, "Downloads"),
            (CollectionsTab::History, "History"),
            (CollectionsTab::YtShelf, "YT Shelf"),
        ];

        let content: AnyElement = match self.tab {
            CollectionsTab::Playlists => self.render_playlists_overview(cx),
            CollectionsTab::LikedSongs => self.render_liked_overview(cx),
            CollectionsTab::Albums => self.render_albums_overview(cx),
            CollectionsTab::Artists => self.render_artists_overview(cx),
            CollectionsTab::Downloads => self.render_downloads_overview(window, cx),
            CollectionsTab::History => self.render_history_overview(cx),
            CollectionsTab::YtShelf => self.render_yt_shelf_overview(cx),
        };

        div()
            .size_full()
            .bg(theme.page_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .px_8()
                    .pt_6()
                    .pb_2()
                    .border_b_1()
                    .border_color(theme.border)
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
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child("Collections"),
                            )
                            .child(
                                LwButton::new("col-overview-refresh", theme)
                                    .ghost()
                                    .child(icon_box(
                                        theme.icon(WaveIcon::Refresh),
                                        IconSize::Sm,
                                        theme.text_primary,
                                    ))
                                    .child("Refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_overview_data(cx);
                                    })),
                            ),
                    )
                    .child(div().flex().flex_wrap().items_center().gap_2().children(
                        tabs.into_iter().map(|(t, label)| {
                            let btn = LwButton::new(
                                SharedString::from(format!("col-tab-{label}")),
                                theme,
                            )
                            .label(label);
                            let btn = if self.tab == t {
                                btn.primary()
                            } else {
                                btn.ghost()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = t;
                                match t {
                                    CollectionsTab::History if this.history_tracks.is_empty() => {
                                        this.load_history(false, cx);
                                    }
                                    CollectionsTab::YtShelf if this.yt_shelf_tracks.is_empty() => {
                                        this.load_yt_shelf(false, cx);
                                    }
                                    CollectionsTab::Downloads => {
                                        this.on_download_progress(
                                            this.app_state.downloads.snapshot(),
                                            cx,
                                        );
                                    }
                                    CollectionsTab::LikedSongs
                                        if this.liked_source == LikedSource::YouTube
                                            && this.yt_liked_tracks.is_empty() =>
                                    {
                                        this.load_yt_liked(false, cx);
                                    }
                                    _ => {}
                                }
                                cx.notify();
                            }))
                        }),
                    )),
            )
            .child(
                div()
                    .id("collections-overview-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_h_0()
                    .scroll_y("scroll:views/collections.rs:4597")
                    .px_8()
                    .pt_8()
                    .pb_10()
                    .child(content),
            )
            .into_any_element()
    }
}

/// Ctrl-click toggles one row; Shift-click adds everything from the last
/// toggled row to this one.
fn pick_rows(
    selected: &mut HashSet<String>,
    anchor: &mut Option<String>,
    keys: &[String],
    idx: usize,
    range: bool,
) {
    let from = anchor
        .as_ref()
        .filter(|_| range)
        .and_then(|a| keys.iter().position(|k| k == a));
    if let Some(from) = from {
        selected.extend(keys[from.min(idx)..=from.max(idx)].iter().cloned());
        return;
    }
    let key = &keys[idx];
    if !selected.remove(key) {
        selected.insert(key.clone());
    }
    *anchor = Some(key.clone());
}

#[cfg(test)]
mod preparation_tests {
    use super::*;

    #[gpui::test]
    fn downloads_keep_full_extent_and_last_row_actions_after_resize(cx: &mut gpui::TestAppContext) {
        use lastwave_core::storage::download_manager::DownloadEntry;
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let root = std::env::temp_dir().join(format!("lw_download_rows_{}", std::process::id()));
        let state = Arc::new(AppState::new(root.clone()));
        let (view, cx) = cx.add_window_view(|window, cx| {
            gpui_component::init(cx);
            let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
            let mut view = CollectionsView::new(
                AppTheme::midnight(),
                state,
                AppHandle::default(),
                artwork,
                window,
                cx,
            );
            view.tab = CollectionsTab::Downloads;
            Arc::make_mut(&mut view.downloads).entries = (0..500)
                .map(|index| DownloadEntry {
                    key: format!("test-{index}"),
                    title: format!("Track {index}"),
                    artist: "Test artist".into(),
                    file_path: Some(format!("track-{index}.opus")),
                    status: DownloadStatus::Done,
                    progress: 1.,
                    ..Default::default()
                })
                .collect();
            view
        });
        let scroll = crate::components::persistent_scroll("scroll:views/collections.rs:4597");
        let draw = |cx: &mut gpui::VisualTestContext, width, height| {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(cx, 1280., 800.);
        // Row height is computed from the label sizes, so the labels must fit
        // inside the padding and border.
        let first = cx.debug_bounds("download-row-0").unwrap();
        let second = cx.debug_bounds("download-row-1").unwrap();
        let labels = f32::from(cx.debug_bounds("download-labels-0").unwrap().size.height);
        let rem = cx.update(|window, _| f32::from(window.rem_size()));
        let room = f32::from(first.size.height) - rem * 1.5 - 2.;
        assert!(labels <= room + 0.5, "labels {labels} in {room}");
        let stride = f32::from(second.top() - first.top());
        assert!(f32::from(scroll.max_offset().height) > stride * 499. - 800.);
        assert!(cx.debug_bounds("download-row-499").is_none());
        draw(cx, 960., 600.);
        scroll.set_offset(gpui::point(px(0.), -scroll.max_offset().height));
        draw(cx, 960., 600.);
        assert_eq!(scroll.offset().y, -scroll.max_offset().height);
        let last = cx.debug_bounds("download-row-499").unwrap();
        assert!(last.bottom() <= scroll.bounds().bottom());
        // Delete on the last visible row refreshes from the empty test manager.
        cx.simulate_click(
            gpui::point(last.right() - px(40.), last.center().y),
            Default::default(),
        );
        assert!(view.read_with(cx, |view, _| view.downloads.entries.is_empty()));
        draw(cx, 960., 600.);
        assert_eq!(scroll.max_offset().height, px(0.));
        assert_eq!(scroll.offset().y, px(0.));
        let _ = std::fs::remove_dir_all(root);
    }

    #[gpui::test]
    fn playlist_preparation_reuses_indices_and_storage_and_observes_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let cx = cx.add_empty_window();
        let root = std::env::temp_dir().join(format!(
            "lw_collection_cache_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = Arc::new(AppState::new(root.clone()));
        let playlist = state.playlists.create_custom("Test");
        for title in ["Beta", "Alpha", "Alpha"] {
            state.playlists.add_track(
                playlist.id,
                StoredTrack {
                    name: title.into(),
                    artist: format!("Artist {}", state.playlists.snapshot()[0].tracks.len()),
                    ..Default::default()
                },
            );
        }
        cx.update(|_, cx| gpui_component::init(cx));
        let artwork = cx.new(|_| ArtworkCache::new(reqwest::Client::new(), root.clone()));
        let view = cx.update(|window, cx| {
            cx.new(|cx| {
                CollectionsView::new(
                    AppTheme::midnight(),
                    state.clone(),
                    AppHandle::default(),
                    artwork,
                    window,
                    cx,
                )
            })
        });
        let detail = PlaylistDetailState {
            id: playlist.id.to_string(),
            title: "Test".into(),
            subtitle: String::new(),
            source: PlaylistSource::Local,
            artwork_url: None,
            tracks: Vec::new(),
            loading: false,
            error: None,
            confirm_delete: false,
            sort_by: PlaylistSortBy::Title,
            sort_asc: true,
        };
        let draw = |cx: &mut gpui::VisualTestContext, detail: &PlaylistDetailState| {
            view.update(cx, |view, _| {
                view.detail = Some(DetailView::Playlist(detail.clone()))
            });
            cx.draw(
                gpui::point(px(0.0), px(0.0)),
                gpui::size(px(900.0), px(500.0)),
                |_, _| view.clone(),
            );
        };
        draw(cx, &detail);
        let first = view.read_with(cx, |view, _| {
            view.playlist_preparation
                .borrow()
                .as_ref()
                .unwrap()
                .tracks
                .clone()
        });
        assert_eq!(first.indices, vec![1, 2, 0]);
        view.update(cx, |view, cx| {
            let _ = view.render_liked_overview(cx);
        });
        let liked_before = view.read_with(cx, |view, _| {
            view.liked_preparation
                .borrow()
                .as_ref()
                .unwrap()
                .tracks
                .clone()
        });
        view.update(cx, |view, cx| {
            let _ = view.render_liked_overview(cx);
        });
        assert!(view.read_with(cx, |view, _| Rc::ptr_eq(
            &liked_before,
            &view.liked_preparation.borrow().as_ref().unwrap().tracks
        )));
        state.playlists.toggle_liked(StoredTrack {
            name: "Liked".into(),
            artist: "Artist".into(),
            ..Default::default()
        });
        view.update(cx, |view, cx| {
            let _ = view.render_liked_overview(cx);
        });
        assert_eq!(
            view.read_with(cx, |view, _| view
                .liked_preparation
                .borrow()
                .as_ref()
                .unwrap()
                .tracks
                .len()),
            1
        );

        draw(cx, &detail);
        let first = view.read_with(cx, |view, _| {
            view.playlist_preparation
                .borrow()
                .as_ref()
                .unwrap()
                .tracks
                .clone()
        });
        draw(cx, &detail);
        assert!(view.read_with(cx, |view, _| Rc::ptr_eq(
            &first,
            &view.playlist_preparation.borrow().as_ref().unwrap().tracks
        )));
        view.update(cx, |view, _| view.filter_query = "beta".into());
        draw(cx, &detail);
        let filtered = view.read_with(cx, |view, _| {
            view.playlist_preparation
                .borrow()
                .as_ref()
                .unwrap()
                .tracks
                .clone()
        });
        assert!(Arc::ptr_eq(&first.storage, &filtered.storage));
        assert_eq!(filtered.indices, vec![0]);
        state.playlists.add_track(
            playlist.id,
            StoredTrack {
                name: "Beta two".into(),
                artist: "Other".into(),
                ..Default::default()
            },
        );
        draw(cx, &detail);
        view.read_with(cx, |view, _| {
            let cache = view.playlist_preparation.borrow();
            let current = &cache.as_ref().unwrap().tracks;
            assert!(!Arc::ptr_eq(&filtered.storage, &current.storage));
            assert_eq!(current.len(), 2);
        });
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rows_are_picked_one_by_one_and_by_range() {
        let keys: Vec<String> = ["a", "b", "c", "d"].map(String::from).into();
        let (mut selected, mut anchor) = (HashSet::new(), None);
        pick_rows(&mut selected, &mut anchor, &keys, 2, false);
        pick_rows(&mut selected, &mut anchor, &keys, 0, true);
        assert_eq!(selected.len(), 3);
        assert!(!selected.contains("d"));
        pick_rows(&mut selected, &mut anchor, &keys, 1, false);
        assert!(!selected.contains("b"));
        // The anchor was filtered out of the list: the click acts on one row.
        pick_rows(&mut selected, &mut anchor, &keys[2..], 1, true);
        assert!(selected.contains("d"));
    }
}

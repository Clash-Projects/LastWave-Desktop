import { invoke } from '@tauri-apps/api/core';
import { ipcInvoke, ipcInvokeOrThrow, isTauriRuntime } from '$src/lib/ipc';
import type { PlaylistImportPreview } from '$src/ui/collections/playlistTransfer';
import { settingsStore } from './settings.svelte';
import {
  downloadEntryKey,
  isActiveDownload,
  mapBackendDownloadEntry,
  type BackendDownloadEntry,
} from '$src/ui/collections/downloadsHelper';
import { mergeTrackMetadata, prefetchTrackMetadata, trackMetadataCache } from './trackMetadata';
import type {
  Album,
  Artist,
  DownloadItem,
  GenreItem,
  HomeEntityItem,
  HomeShelfItem,
  Playlist,
  SearchHistoryEntry,
  SearchResult,
  Track,
} from './types';

const SEARCH_HISTORY_KEY = 'lw_recent_search_results';
const SEARCH_HISTORY_LIMIT = 12;

interface BackendYtTrack {
  videoId: string;
  title: string;
  artist: string;
  album?: string;
  artworkUrl?: string;
  durationSeconds?: number;
  albumBrowseId?: string;
}

interface BackendYtEntity {
  kind: 'artist' | 'album' | 'playlist' | string;
  name: string;
  artist?: string;
  subtitle?: string;
  browseId?: string;
  playlistId?: string;
  artworkUrl?: string;
}

export interface BackendYtHomeShelf {
  title: string;
  subtitle?: string;
  tracks?: BackendYtTrack[];
  trackCards?: BackendYtTrack[];
  entities?: BackendYtEntity[];
}

interface BackendStoredTrack {
  name: string;
  artist: string;
  artworkUrl?: string;
  videoId?: string;
  album?: string;
  durationSeconds?: number;
  playbackUrl?: string;
}

interface BackendSavedPlaylist {
  id: number;
  title: string;
  subtitle?: string;
  mode?: string;
  tracks?: BackendStoredTrack[];
  isPinned?: boolean;
  customCoverUri?: string;
}



function ytEntityKind(raw: string | undefined): HomeEntityItem['kind'] {
  const kind = (raw || '').toLowerCase();
  return kind === 'artist' || kind === 'playlist' || kind === 'mix' ? kind : 'album';
}

export function mapYtShelf(shelf: BackendYtHomeShelf): HomeShelfItem {
  return {
    title: shelf.title || 'Recommended',
    subtitle: shelf.subtitle || '',
    tracks: (shelf.tracks ?? []).map(mapYtTrack),
    trackCards: (shelf.trackCards ?? []).map(mapYtTrack),
    entities: (shelf.entities ?? []).map((e) => ({
      kind: ytEntityKind(e.kind),
      id: e.browseId || e.playlistId || e.name,
      name: e.name || '',
      subtitle: e.subtitle || e.artist || '',
      browseId: e.browseId || '',
      playlistId: e.playlistId || '',
      artworkUrl: e.artworkUrl || '',
    })),
  };
}

export function mapYtTrack(t: BackendYtTrack): Track {
  const id = t.videoId || `${t.title}-${t.artist}`;
  return {
    id,
    videoId: t.videoId,
    title: t.title || 'Unknown Title',
    artist: t.artist || 'Unknown Artist',
    artists: t.artist ? t.artist.split(/,\s*/).filter(Boolean) : ['Unknown Artist'],
    album: t.album?.trim() || '',
    albumId: t.albumBrowseId || undefined,
    durationSec: Math.max(0, Number(t.durationSeconds) || 0),
    artworkUrl: t.artworkUrl || '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

export function mapYtAlbum(e: BackendYtEntity): Album {
  const id = e.browseId || e.playlistId || e.name;
  return {
    id,
    title: e.name || 'Unknown Album',
    artist: e.artist || e.subtitle || '',
    year: 0,
    type: 'Album',
    artworkUrl: e.artworkUrl || '',
    accentColor: '#7c9bff',
    trackIds: [],
  };
}

export function mapYtArtist(e: BackendYtEntity): Artist {
  const id = e.browseId || e.name;
  return {
    id,
    name: e.name || 'Unknown Artist',
    artworkUrl: e.artworkUrl || '',
    bannerUrl: e.artworkUrl || '',
    accentColor: '#7c9bff',
    monthlyListeners: e.subtitle || '',
    bio: '',
    topTrackIds: [],
    albumIds: [],
    isFollowing: false,
  };
}

function mapStoredTrack(t: BackendStoredTrack, idx: number): Track {
  const id = t.videoId || t.playbackUrl || `stored-${idx}-${t.name}`;
  return {
    id,
    videoId: t.videoId || '',
    title: t.name || 'Unknown Title',
    artist: t.artist || 'Unknown Artist',
    artists: t.artist ? t.artist.split(/,\s*/).filter(Boolean) : ['Unknown Artist'],
    album: t.album?.trim() || '',
    durationSec: Math.max(0, Number(t.durationSeconds) || 0),
    artworkUrl: t.artworkUrl || '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
    isLocal: Boolean(t.playbackUrl),
    localPath: t.playbackUrl || undefined,
  };
}

export function storedTrackKey(track: Pick<Track, 'title' | 'artist'>): string {
  return `${track.title.toLowerCase()}|${track.artist.toLowerCase()}`;
}

export function toBackendStoredTrack(track: Track): BackendStoredTrack {
  return {
    name: track.title,
    artist: track.artist,
    album: track.album,
    videoId: track.videoId,
    artworkUrl: track.artworkUrl,
    durationSeconds: Math.round(track.durationSec),
    playbackUrl: track.localPath ?? '',
  };
}

class LibraryStore {
  tracks = $state<Track[]>([]);
  private tracksById = $derived(new Map(this.tracks.map((track) => [track.id, track])));
  albums = $state<Album[]>([]);
  artists = $state<Artist[]>([]);
  playlists = $state<Playlist[]>([]);
  genres = $state<GenreItem[]>([]);
  likedIds = $state<string[]>([]);
  private likedIdSet = $derived(new Set(this.likedIds));
  private likedKeySet = $derived.by(() => {
    const keys = new Set<string>();
    for (const id of this.likedIds) {
      const track = this.tracksById.get(id);
      if (track) keys.add(storedTrackKey(track));
    }
    return keys;
  });
  ytLikedIds = $state<string[]>([]);
  ytLikedLoading = $state(false);
  ytLikedError = $state('');
  private ytLikedLoadSeq = 0;
  private ytIdentityKey = '';
  private ytLikedIdSet = $derived(new Set(this.ytLikedIds));
  private ytLikedKeySet = $derived.by(() => {
    const keys = new Set<string>();
    for (const id of this.ytLikedIds) {
      const track = this.tracksById.get(id);
      if (track) keys.add(storedTrackKey(track));
    }
    return keys;
  });
  historyIds = $state<string[]>([]);
  searchHistory = $state<SearchHistoryEntry[]>([]);
  private searchHistoryLoad?: Promise<void>;
  private likeSyncQueue = new Map<string, Promise<void>>();
  localFolders = $state<string[]>([]);
  downloads = $state<DownloadItem[]>([]);
  homeShelves = $state<HomeShelfItem[]>([]);
  loadingHome = $state(isTauriRuntime());
  homeError = $state<string | null>(null);

  upsertTracks(incoming: Track[]) {
    if (incoming.length === 0) return;
    const byId = new Map(this.tracksById);
    for (const track of incoming) {
      byId.set(track.id, mergeTrackMetadata(track, byId.get(track.id)));
    }
    this.tracks = Array.from(byId.values());
  }

  upsertAlbums(incoming: Album[]) {
    if (incoming.length === 0) return;
    const byId = new Map(this.albums.map((a) => [a.id, a]));
    for (const album of incoming) {
      byId.set(album.id, album);
    }
    this.albums = Array.from(byId.values());
  }

  upsertArtists(incoming: Artist[]) {
    if (incoming.length === 0) return;
    const byId = new Map(this.artists.map((a) => [a.id, a]));
    for (const artist of incoming) {
      byId.set(artist.id, artist);
    }
    this.artists = Array.from(byId.values());
  }

  async connectBackend() {
    if (!isTauriRuntime()) return;
    await Promise.allSettled([
      this.loadLocalStorage(),
      this.loadHomeFeed(),
    ]);
  }

  async loadLocalStorage() {
    if (!isTauriRuntime()) return;
    const [folders, savedPlaylists, downloads] = await Promise.all([
      ipcInvoke<string[]>('library_local_folders'),
      ipcInvoke<BackendSavedPlaylist[]>('library_playlists_all'),
      ipcInvoke<BackendDownloadEntry[]>('library_downloads_all'),
    ]);

    if (Array.isArray(folders)) this.localFolders = folders;

    if (Array.isArray(savedPlaylists)) {
      const collectedTracks: Track[] = [];
      const mappedPlaylists: Playlist[] = [];
      const liked: string[] = [];

      for (const pl of savedPlaylists) {
        const plTracks = (pl.tracks ?? []).map((t, idx) => mapStoredTrack(t, idx));
        collectedTracks.push(...plTracks);
        const trackIds = plTracks.map((t) => t.id);
        if (pl.mode === 'liked') {
          liked.push(...trackIds);
        }
        const firstArt = plTracks.find((t) => Boolean(t.artworkUrl))?.artworkUrl ?? '';
        mappedPlaylists.push({
          id: pl.mode === 'liked' ? 'pl-liked' : `pl-${pl.id}`,
          dbId: pl.id,
          name: pl.title,
          description: pl.subtitle || '',
          artworkUrl: pl.customCoverUri || firstArt,
          customCoverUrl: pl.customCoverUri || '',
          accentColor: '#7ca7db',
          trackIds,
          source: pl.mode === 'youtube' ? 'youtube' : 'local',
          mode: pl.mode,
          owner: 'You',
          updatedAt: '',
          pinned: Boolean(pl.isPinned),
        });
      }

      this.upsertTracks(collectedTracks);
      this.prefetchLibraryAlbums();
      this.playlists = mappedPlaylists;
      if (savedPlaylists.some((pl) => pl.mode === 'liked')) {
        this.likedIds = liked;
      }
    }

    if (Array.isArray(downloads)) {
      this.downloads = downloads
        .filter((d) => Boolean(d.key || d.videoId || d.trackKey))
        .map(mapBackendDownloadEntry);
    }
  }

  private applyHomeShelves(shelves: BackendYtHomeShelf[]) {
    const mappedShelves: HomeShelfItem[] = [];
    const nextTracks: Track[] = [];
    const nextAlbums: Album[] = [];
    const nextArtists: Artist[] = [];

    for (const shelf of shelves) {
      const mapped = mapYtShelf(shelf);
      for (const e of shelf.entities ?? []) {
        const kind = ytEntityKind(e.kind);
        if (kind === 'album') nextAlbums.push(mapYtAlbum(e));
        else if (kind === 'artist') nextArtists.push(mapYtArtist(e));
      }
      nextTracks.push(...mapped.tracks, ...mapped.trackCards);
      if (mapped.tracks.length > 0 || mapped.trackCards.length > 0 || mapped.entities.length > 0) {
        mappedShelves.push(mapped);
      }
    }

    this.homeShelves = mappedShelves;
    this.upsertTracks(nextTracks);
    this.upsertAlbums(nextAlbums);
    this.upsertArtists(nextArtists);
    this.prefetchLibraryAlbums();
  }

  private prefetchLibraryAlbums() {
    prefetchTrackMetadata(this.tracks.slice(0, 24).map((track) => this.trackWithMetadata(track)));
  }

  async loadHomeFeed(authenticated = true, forceFresh = false) {
    if (!isTauriRuntime()) return;
    this.loadingHome = true;
    this.homeError = null;
    try {
      if (!forceFresh && this.homeShelves.length === 0) {
        const cached = await ipcInvoke<BackendYtHomeShelf[]>('yt_swr_home_shelves', {
          forceFresh: false,
        });
        if (Array.isArray(cached) && cached.length > 0) {
          this.applyHomeShelves(cached);
        }
      }

      let shelves = await ipcInvoke<BackendYtHomeShelf[]>('yt_fetch_home_shelves', {
        maxShelves: 16,
        maxItemsPerShelf: 20,
        maxPages: 3,
        authenticated,
      });

      if ((!Array.isArray(shelves) || shelves.length === 0) && authenticated) {
        shelves = await ipcInvoke<BackendYtHomeShelf[]>('yt_fetch_home_shelves', {
          maxShelves: 16,
          maxItemsPerShelf: 20,
          maxPages: 2,
          authenticated: false,
        });
      }

      if (Array.isArray(shelves) && shelves.length > 0) {
        this.applyHomeShelves(shelves);
      }
    } catch (err) {
      this.homeError = err instanceof Error ? err.message : 'Failed to load YouTube Music feed';
    } finally {
      this.loadingHome = false;
    }
  }

  trackById(id: string): Track | undefined {
    return this.tracksById.get(id);
  }

  trackWithMetadata(track: Track): Track {
    const known = this.trackById(track.id);
    const cached = track.videoId ? trackMetadataCache.get(track.videoId) : undefined;
    const merged = mergeTrackMetadata(mergeTrackMetadata(track, known), cached);
    if (merged.album || !merged.albumId) return merged;
    const album = this.albums.find((item) => item.id === merged.albumId);
    return album ? { ...merged, album: album.title } : merged;
  }

  tracksByIds(ids: string[]): Track[] {
    return ids.map((id) => this.trackById(id)).filter((t): t is Track => Boolean(t));
  }

  clearYtLikedSongs() {
    this.ytLikedLoadSeq += 1;
    this.ytLikedIds = [];
    this.ytLikedError = '';
    this.ytLikedLoading = false;
  }

  setYtIdentity(accountId: string, pageId: string) {
    const key = `${accountId}|${pageId}`;
    if (key === this.ytIdentityKey) return;
    this.ytIdentityKey = key;
    this.clearYtLikedSongs();
  }

  async loadYtLikedSongs(forceFresh = false) {
    if (!isTauriRuntime() || !settingsStore.ytConnected) {
      this.clearYtLikedSongs();
      return;
    }
    const seq = ++this.ytLikedLoadSeq;
    this.ytLikedLoading = true;
    this.ytLikedError = '';
    try {
      const raw = await ipcInvokeOrThrow<BackendYtTrack[]>('yt_swr_liked_songs', { forceFresh });
      if (seq !== this.ytLikedLoadSeq || !settingsStore.ytConnected) return;
      if (Array.isArray(raw)) {
        const mapped = raw.map(mapYtTrack);
        this.upsertTracks(mapped);
        this.ytLikedIds = mapped.map((t) => t.id);
      }
    } catch (error) {
      if (seq === this.ytLikedLoadSeq && settingsStore.ytConnected) {
        this.ytLikedError = String(error).replace(/^[a-zA-Z]+:\s*/, '');
      }
    } finally {
      if (seq === this.ytLikedLoadSeq) {
        this.ytLikedLoading = false;
      }
    }
  }

  isLiked(trackId: string, trackHint?: Track): boolean {
    if (this.likedIdSet.has(trackId)) return true;
    if (settingsStore.ytConnected && this.ytLikedIdSet.has(trackId)) return true;
    const track = trackHint ?? this.trackById(trackId);
    if (!track) return false;
    const key = storedTrackKey(track);
    return this.likedKeySet.has(key) || (settingsStore.ytConnected && this.ytLikedKeySet.has(key));
  }

  private removeLocalLikeEntry(trackId: string, key: string | null): { removed: boolean; videoIds: Set<string> } {
    let removed = false;
    const videoIds = new Set<string>();
    const nextLiked: string[] = [];
    for (const id of this.likedIds) {
      if (id === trackId) {
        const existing = this.trackById(id);
        if (existing?.videoId) videoIds.add(existing.videoId);
        removed = true;
        continue;
      }
      if (key) {
        const existing = this.trackById(id);
        if (existing && storedTrackKey(existing) === key) {
          if (existing.videoId) videoIds.add(existing.videoId);
          removed = true;
          continue;
        }
      }
      nextLiked.push(id);
    }
    if (removed) {
      this.likedIds = nextLiked;
      const likedPl = this.playlists.find((p) => p.id === 'pl-liked');
      if (likedPl) {
        likedPl.trackIds = [...this.likedIds];
        likedPl.updatedAt = 'Just now';
      }
    }
    return { removed, videoIds };
  }

  private removeYtLikeEntry(trackId: string, key: string | null): Set<string> {
    const removedVideoIds = new Set<string>();
    let changed = false;
    const nextYt: string[] = [];
    for (const id of this.ytLikedIds) {
      if (id === trackId) {
        const existing = this.trackById(id);
        if (existing?.videoId) removedVideoIds.add(existing.videoId);
        changed = true;
        continue;
      }
      if (key) {
        const existing = this.trackById(id);
        if (existing && storedTrackKey(existing) === key) {
          if (existing.videoId) removedVideoIds.add(existing.videoId);
          changed = true;
          continue;
        }
      }
      nextYt.push(id);
    }
    if (changed) {
      this.ytLikedIds = nextYt;
    }
    return removedVideoIds;
  }

  unlikeLocalOnly(trackId: string, trackHint?: Track) {
    const candidate = trackHint ?? this.trackById(trackId);
    const track = candidate ? this.trackWithMetadata(candidate) : undefined;
    const key = track ? storedTrackKey(track) : null;
    if (this.removeLocalLikeEntry(trackId, key).removed && track) {
      this.enqueueLikeSync(track, false);
    }
  }

  unlikeYtOnly(trackId: string, trackHint?: Track) {
    if (!settingsStore.ytConnected) return;
    const candidate = trackHint ?? this.trackById(trackId);
    const track = candidate ? this.trackWithMetadata(candidate) : undefined;
    const key = track ? storedTrackKey(track) : null;
    const removedVideoIds = this.removeYtLikeEntry(trackId, key);
    if (track?.videoId) removedVideoIds.add(track.videoId);
    for (const videoId of removedVideoIds) {
      void ipcInvoke('yt_remove_video_like', { videoId });
    }
  }

  private enqueueLikeSync(track: Track, wantLiked: boolean) {
    if (!isTauriRuntime()) return;
    const stored = toBackendStoredTrack(track);
    const key = storedTrackKey(track);
    const prev = this.likeSyncQueue.get(key) ?? Promise.resolve();
    const next = prev
      .catch(() => {})
      .then(async () => {
        const persisted = await ipcInvoke<boolean>('library_playlists_toggle_liked', {
          track: stored,
        });
        // Backend toggles SQLite membership; flip once more if DB and UI diverged.
        if (persisted !== null && persisted !== wantLiked) {
          await ipcInvoke<boolean>('library_playlists_toggle_liked', {
            track: stored,
          });
        }
      });
    this.likeSyncQueue.set(key, next);
    void next.finally(() => {
      if (this.likeSyncQueue.get(key) === next) {
        this.likeSyncQueue.delete(key);
      }
    });
  }

  toggleLike(trackId: string, trackHint?: Track) {
    const candidate = trackHint ?? this.trackById(trackId);
    const track = candidate ? this.trackWithMetadata(candidate) : undefined;
    const key = track ? storedTrackKey(track) : null;
    const wantLiked = !this.isLiked(trackId, track);

    if (wantLiked) {
      const alreadyLocal =
        this.likedIdSet.has(trackId) || Boolean(key && this.likedKeySet.has(key));
      if (!alreadyLocal) {
        this.likedIds = [trackId, ...this.likedIds];
        if (track && !this.trackById(track.id)) {
          this.upsertTracks([track]);
        }
        const likedPl = this.playlists.find((p) => p.id === 'pl-liked');
        if (likedPl) {
          likedPl.trackIds = [...this.likedIds];
          likedPl.updatedAt = 'Just now';
        }
        if (track) this.enqueueLikeSync(track, true);
      }

      if (settingsStore.ytConnected && track?.videoId) {
        const alreadyYt =
          this.ytLikedIdSet.has(trackId) || Boolean(key && this.ytLikedKeySet.has(key));
        if (!alreadyYt) {
          this.ytLikedIds = [trackId, ...this.ytLikedIds];
        }
        void ipcInvoke('yt_like_video', {
          videoId: track.videoId,
        });
      }
      return;
    }

    const localRemoval = this.removeLocalLikeEntry(trackId, key);
    if (localRemoval.removed && track) {
      this.enqueueLikeSync(track, false);
    }

    if (settingsStore.ytConnected) {
      const removedVideoIds = this.removeYtLikeEntry(trackId, key);
      for (const vid of localRemoval.videoIds) removedVideoIds.add(vid);
      if (track?.videoId) removedVideoIds.add(track.videoId);
      for (const videoId of removedVideoIds) {
        void ipcInvoke('yt_remove_video_like', {
          videoId,
        });
      }
    }
  }

  async createPlaylist(name: string, description = ''): Promise<Playlist | null> {
    const cleanName = name.trim() || 'Untitled Playlist';
    const desktop = isTauriRuntime();
    const saved = desktop
      ? await ipcInvoke<BackendSavedPlaylist>('library_playlists_create', { title: cleanName })
      : null;
    if (desktop && !saved) return null;
    const id = saved?.mode === 'liked' ? 'pl-liked' : `pl-${saved?.id ?? Date.now()}`;
    const existing = this.playlists.find((playlist) => playlist.id === id);
    if (existing) return existing;
    const tracks = (saved?.tracks ?? []).map(mapStoredTrack);
    this.upsertTracks(tracks);
    const pl: Playlist = {
      id,
      dbId: saved?.id,
      name: saved?.title ?? cleanName,
      description: saved?.subtitle || description,
      artworkUrl: saved?.customCoverUri || tracks.find((t) => Boolean(t.artworkUrl))?.artworkUrl || '',
      customCoverUrl: saved?.customCoverUri || '',
      accentColor: '#7ca7db',
      trackIds: tracks.map((track) => track.id),
      pinned: Boolean(saved?.isPinned),
      source: 'local',
      owner: 'You',
      updatedAt: 'Just now',
    };
    this.playlists = [pl, ...this.playlists];
    return pl;
  }

  async importPlaylistPreview(preview: PlaylistImportPreview): Promise<Playlist | null> {
    const cleanTitle = preview.title.trim() || 'Imported Playlist';
    const payload: PlaylistImportPreview = { ...preview, title: cleanTitle };
    if (payload.matchedTracks.length === 0) return null;

    if (isTauriRuntime()) {
      const saved = await invoke<BackendSavedPlaylist>('playlist_import_preview', {
        preview: payload,
      });
      await this.loadLocalStorage();
      return this.playlists.find((playlist) => playlist.id === `pl-${saved.id}`) ?? null;
    }

    const tracks = payload.matchedTracks.map((t, idx) => mapStoredTrack(t, idx));
    this.upsertTracks(tracks);
    const pl: Playlist = {
      id: `pl-${Date.now()}`,
      name: cleanTitle,
      description: '',
      artworkUrl: tracks[0]?.artworkUrl || '',
      accentColor: '#7ca7db',
      trackIds: tracks.map((t) => t.id),
      pinned: false,
      source: 'local',
      owner: 'You',
      updatedAt: 'Just now',
    };
    this.playlists = [pl, ...this.playlists];
    return pl;
  }

  playlistCoverUrl(playlist: Playlist): string {
    if (playlist.customCoverUrl) return playlist.customCoverUrl;
    for (const id of playlist.trackIds) {
      const track = this.trackById(id);
      if (!track) continue;
      const art = this.trackWithMetadata(track).artworkUrl;
      if (art) return art;
    }
    return playlist.artworkUrl || '';
  }

  renamePlaylist(id: string, name: string) {
    const pl = this.playlists.find((p) => p.id === id);
    if (pl && name.trim()) {
      pl.name = name.trim();
      pl.updatedAt = 'Just now';
      const numericId = pl.dbId ?? Number(id.replace(/^pl-/, ''));
      if (Number.isFinite(numericId)) {
        void ipcInvoke('library_playlists_rename', { id: numericId, title: pl.name });
      }
    }
  }

  setPlaylistCustomCover(id: string, dataUrl: string) {
    const pl = this.playlists.find((p) => p.id === id);
    if (!pl) return;
    const clean = dataUrl.trim();
    pl.customCoverUrl = clean;
    const fallbackArt =
      this.tracksByIds(pl.trackIds)
        .map((t) => this.trackWithMetadata(t).artworkUrl)
        .find(Boolean) ?? '';
    pl.artworkUrl = clean || fallbackArt;
    pl.updatedAt = 'Just now';
    const numericId = pl.dbId ?? Number(id.replace(/^pl-/, ''));
    if (Number.isFinite(numericId)) {
      void ipcInvoke('library_playlists_set_custom_cover_data', {
        id: numericId,
        dataUrl: clean,
      });
    }
  }

  togglePinPlaylist(id: string) {
    const pl = this.playlists.find((p) => p.id === id);
    if (pl) {
      pl.pinned = !pl.pinned;
      // dbId covers the local Liked Songs row too ('pl-liked' has no number in its id).
      const numericId = pl.dbId ?? Number(id.replace(/^pl-/, ''));
      if (Number.isFinite(numericId)) {
        void ipcInvoke('library_playlists_set_pinned', { id: numericId, pinned: pl.pinned });
      }
    }
  }

  deletePlaylist(id: string) {
    if (id === 'pl-liked') return;
    this.playlists = this.playlists.filter((p) => p.id !== id);
    const numericId = Number(id.replace(/^pl-/, ''));
    if (Number.isFinite(numericId)) {
      void ipcInvoke('library_playlists_delete', { id: numericId });
    }
  }

  async addTrackToPlaylist(playlistId: string, track: Track): Promise<boolean> {
    const playlist = this.playlists.find((item) => item.id === playlistId);
    if (!playlist) return false;
    if (playlist.trackIds.includes(track.id)) return true;
    track = this.trackWithMetadata(track);
    if (!this.trackById(track.id)) this.upsertTracks([track]);

    const prevIds = playlist.trackIds;
    const prevUpdatedAt = playlist.updatedAt;
    playlist.trackIds = [...playlist.trackIds, track.id];
    playlist.updatedAt = 'Just now';

    if (isTauriRuntime()) {
      const id = Number(playlistId.replace(/^pl-/, ''));
      if (!Number.isSafeInteger(id)) {
        playlist.trackIds = prevIds;
        playlist.updatedAt = prevUpdatedAt;
        return false;
      }
      try {
        const saved = await ipcInvoke<boolean>('library_playlists_add_track', {
          id,
          track: toBackendStoredTrack(track),
        });
        if (!saved) {
          playlist.trackIds = prevIds;
          playlist.updatedAt = prevUpdatedAt;
          return false;
        }
      } catch {
        playlist.trackIds = prevIds;
        playlist.updatedAt = prevUpdatedAt;
        return false;
      }
    }
    return true;
  }

  async addTracksToPlaylist(playlistId: string, tracks: Track[]): Promise<number | null> {
    const playlist = this.playlists.find((item) => item.id === playlistId);
    if (!playlist) return null;
    if (tracks.length === 0) return 0;

    const seen = new Set<string>();
    for (const id of playlist.trackIds) {
      const existing = this.trackById(id);
      seen.add(existing ? storedTrackKey(existing) : id);
    }

    const prepared: Track[] = [];
    for (const raw of tracks) {
      const normalized = this.trackWithMetadata(raw);
      const key = storedTrackKey(normalized);
      if (seen.has(key) || playlist.trackIds.includes(normalized.id)) continue;
      seen.add(key);
      prepared.push(normalized);
    }

    if (prepared.length === 0) return 0;

    const missing = prepared.filter((track) => !this.trackById(track.id));
    if (missing.length > 0) this.upsertTracks(missing);

    const prevIds = playlist.trackIds;
    const prevUpdatedAt = playlist.updatedAt;
    const nextIds = new Set(prevIds);
    const addedIds: string[] = [];
    for (const track of prepared) {
      if (!nextIds.has(track.id)) {
        nextIds.add(track.id);
        addedIds.push(track.id);
      }
    }
    if (addedIds.length > 0) {
      playlist.trackIds = [...prevIds, ...addedIds];
      playlist.updatedAt = 'Just now';
    }

    if (isTauriRuntime()) {
      const id = Number(playlistId.replace(/^pl-/, ''));
      if (!Number.isSafeInteger(id)) {
        playlist.trackIds = prevIds;
        playlist.updatedAt = prevUpdatedAt;
        return null;
      }
      try {
        await ipcInvoke('library_playlists_apply_batch', {
          id,
          add: prepared.map(toBackendStoredTrack),
          removeKeys: [],
        });
      } catch {
        playlist.trackIds = prevIds;
        playlist.updatedAt = prevUpdatedAt;
        return null;
      }
    }

    return prepared.length;
  }

  removeTrackFromPlaylist(playlistId: string, trackId: string, trackHint?: Track) {
    const pl = this.playlists.find((p) => p.id === playlistId);
    if (!pl) return;
    const track = this.trackById(trackId) ?? trackHint;
    pl.trackIds = pl.trackIds.filter((id) => id !== trackId);
    pl.updatedAt = 'Just now';
    const match = /^pl-(\d+)$/.exec(playlistId);
    if (match && track) {
      void ipcInvoke('library_playlists_remove_track', {
        id: Number(match[1]),
        trackKey: storedTrackKey(track),
      });
    }
  }

  removeTracksFromPlaylist(playlistId: string, tracks: Track[]) {
    const pl = this.playlists.find((p) => p.id === playlistId);
    if (!pl || tracks.length === 0) return;
    const removeIds = new Set(tracks.map((t) => t.id));
    const removeKeys = Array.from(new Set(tracks.map((t) => storedTrackKey(t))));
    pl.trackIds = pl.trackIds.filter((id) => !removeIds.has(id));
    pl.updatedAt = 'Just now';
    const match = /^pl-(\d+)$/.exec(playlistId);
    if (match && removeKeys.length > 0) {
      void ipcInvoke('library_playlists_apply_batch', {
        id: Number(match[1]),
        add: [],
        removeKeys,
      });
    }
  }

  likeTracksLocalOnly(tracks: Track[]): number {
    let added = 0;
    const newIds: string[] = [];
    const seenIds = new Set(this.likedIdSet);
    const seenKeys = new Set(this.likedKeySet);
    for (const raw of tracks) {
      const track = this.trackWithMetadata(raw);
      const key = storedTrackKey(track);
      if (seenIds.has(track.id) || seenKeys.has(key)) continue;
      seenIds.add(track.id);
      seenKeys.add(key);
      if (!this.trackById(track.id)) this.upsertTracks([track]);
      newIds.push(track.id);
      this.enqueueLikeSync(track, true);
      added += 1;
    }
    if (newIds.length > 0) {
      this.likedIds = [...newIds, ...this.likedIds];
      const likedPl = this.playlists.find((p) => p.id === 'pl-liked');
      if (likedPl) {
        likedPl.trackIds = [...this.likedIds];
        likedPl.updatedAt = 'Just now';
      }
    }
    return added;
  }

  likeTracksYtOnly(tracks: Track[]): { added: number; skippedLocal: number } {
    if (!settingsStore.ytConnected) return { added: 0, skippedLocal: 0 };
    let skippedLocal = 0;
    const newIds: string[] = [];
    const seenIds = new Set(this.ytLikedIdSet);
    const seenKeys = new Set(this.ytLikedKeySet);
    for (const raw of tracks) {
      if (!raw.videoId) {
        skippedLocal += 1;
        continue;
      }
      const track = this.trackWithMetadata(raw);
      const key = storedTrackKey(track);
      if (seenIds.has(track.id) || seenKeys.has(key)) continue;
      seenIds.add(track.id);
      seenKeys.add(key);
      if (!this.trackById(track.id)) this.upsertTracks([track]);
      newIds.push(track.id);
      void ipcInvoke('yt_like_video', { videoId: track.videoId });
    }
    if (newIds.length > 0) {
      this.ytLikedIds = [...newIds, ...this.ytLikedIds];
    }
    return { added: newIds.length, skippedLocal };
  }

  addLocalFolder(path: string) {
    const clean = path.trim();
    if (clean && !this.localFolders.includes(clean)) {
      this.localFolders = [...this.localFolders, clean];
      void ipcInvoke('library_local_add_folder', { path: clean }).then(() =>
        ipcInvoke('library_local_rescan')
      );
    }
  }

  removeLocalFolder(path: string) {
    this.localFolders = this.localFolders.filter((f) => f !== path);
    void ipcInvoke('library_local_forget_folder', { path });
  }

  loadSearchHistory() {
    return this.searchHistoryLoad ??= (async () => {
      try {
        const saved = localStorage.getItem(SEARCH_HISTORY_KEY);
        if (saved) {
          const entries: SearchHistoryEntry[] = JSON.parse(saved);
          if (Array.isArray(entries)) {
            this.searchHistory = entries.filter((entry) => entry && typeof entry.key === 'string')
              .slice(0, SEARCH_HISTORY_LIMIT);
            return;
          }
        }
      } catch {
        // Fall back to the previous query history if the saved list cannot be read.
      }
      const queries = await ipcInvoke<string[]>('library_search_history_load', { limit: SEARCH_HISTORY_LIMIT });
      const unique = new Map<string, SearchHistoryEntry>();
      for (const query of queries ?? []) {
        const key = `query:${query.toLowerCase()}`;
        if (!unique.has(key)) unique.set(key, { kind: 'query', key, query });
      }
      this.searchHistory = [...unique.values()];
    })();
  }

  private saveSearchHistory() {
    try {
      localStorage.setItem(SEARCH_HISTORY_KEY, JSON.stringify(this.searchHistory));
    } catch {
      // Keep current-session history if WebView storage is unavailable.
    }
  }

  async recordSearchResult(result: SearchResult, query: string) {
    await this.loadSearchHistory();
    const key = `${result.kind}:${result.item.id}`;
    const queryKey = `query:${query.trim().toLowerCase()}`;
    this.searchHistory = [
      { ...result, key },
      ...this.searchHistory.filter((entry) => entry.key !== key && entry.key !== queryKey),
    ].slice(0, SEARCH_HISTORY_LIMIT);
    this.saveSearchHistory();
  }

  async recordSearchQuery(query: string) {
    const q = query.trim();
    if (!q) return;
    await this.loadSearchHistory();
    const key = `query:${q.toLowerCase()}`;
    this.searchHistory = [
      { kind: 'query' as const, key, query: q },
      ...this.searchHistory.filter((entry) => entry.key !== key),
    ].slice(0, SEARCH_HISTORY_LIMIT);
    this.saveSearchHistory();
  }

  async removeSearchHistory(entry: SearchHistoryEntry) {
    await this.loadSearchHistory();
    this.searchHistory = this.searchHistory.filter((item) => item.key !== entry.key);
    this.saveSearchHistory();
    if (entry.kind === 'query') void ipcInvoke('library_search_history_remove', { query: entry.query });
  }

  async clearSearchHistory() {
    await this.loadSearchHistory();
    this.searchHistory = [];
    this.saveSearchHistory();
    void ipcInvoke('library_search_history_clear');
  }

  async refreshDownloads() {
    if (!isTauriRuntime()) return;
    const downloads = await ipcInvoke<BackendDownloadEntry[]>('library_downloads_all');
    if (Array.isArray(downloads)) {
      this.downloads = downloads
        .filter((d) => Boolean(d.key || d.videoId || d.trackKey))
        .map(mapBackendDownloadEntry);
    }
  }

  enqueueDownload(track: Track) {
    const key = downloadEntryKey(track.title, track.artist);
    if (this.downloads.some((d) => d.trackId === track.id || (d.key && d.key === key))) return;
    this.downloads = [
      {
        trackId: track.id,
        key,
        title: track.title,
        artist: track.artist,
        artworkUrl: track.artworkUrl,
        status: 'queued',
        progress: 0,
        sizeMb: 0,
        format: [
          [track.codec, track.bitDepth > 0 ? `${track.bitDepth}-bit` : ''].filter(Boolean).join(' '),
          track.sampleRateHz > 0 ? `${(track.sampleRateHz / 1000).toFixed(1)} kHz` : '',
        ]
          .filter(Boolean)
          .join(' / '),
        localPath: '',
      },
      ...this.downloads,
    ];
    void ipcInvoke('library_downloads_enqueue', {
      args: {
        title: track.title,
        artist: track.artist,
        album: track.album,
        artworkUrl: track.artworkUrl,
        videoId: track.videoId,
      },
    }).then(() => this.refreshDownloads());
  }

  cancelDownload(itemOrKey: DownloadItem | string) {
    const target = typeof itemOrKey === 'string'
      ? this.downloads.find((d) => d.trackId === itemOrKey || d.key === itemOrKey)
      : itemOrKey;
    const key = target?.key || (typeof itemOrKey === 'string' ? itemOrKey : itemOrKey.trackId);
    this.downloads = this.downloads.filter(
      (d) => d.key !== key && d.trackId !== (target?.trackId ?? key),
    );
    void ipcInvoke('library_downloads_cancel', { key }).then(() => this.refreshDownloads());
  }

  cancelAllDownloads() {
    this.downloads = this.downloads.filter((d) => !isActiveDownload(d));
    void ipcInvoke('library_downloads_cancel_active').then(() => this.refreshDownloads());
  }

  retryDownload(item: DownloadItem) {
    const track = this.trackById(item.trackId) ?? {
      id: item.trackId,
      videoId: '',
      title: item.title || 'Unknown Title',
      artist: item.artist || 'Unknown Artist',
      artists: [item.artist || 'Unknown Artist'],
      album: '',
      durationSec: 0,
      artworkUrl: item.artworkUrl || '',
      accentColor: '#7c9bff',
      qualityTier: 'high' as const,
      sampleRateHz: 48000,
      bitDepth: 16,
      codec: 'FLAC',
      bitrateKbps: 256,
    };
    this.downloads = this.downloads.filter((d) => d.trackId !== item.trackId && (!item.key || d.key !== item.key));
    this.enqueueDownload(track);
  }

  removeDownload(trackIdOrKey: string) {
    const match = this.downloads.find((d) => d.trackId === trackIdOrKey || d.key === trackIdOrKey);
    const key = match?.key || trackIdOrKey;
    this.downloads = this.downloads.filter((d) => d.trackId !== trackIdOrKey && d.key !== key);
    void ipcInvoke('library_downloads_delete', { key });
  }

  toggleFollowArtist(artistId: string) {
    const artist = this.artists.find((a) => a.id === artistId);
    if (artist) artist.isFollowing = !artist.isFollowing;
  }
}

export const libraryStore = new LibraryStore();

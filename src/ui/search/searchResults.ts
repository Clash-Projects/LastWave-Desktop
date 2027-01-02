import { playTrackRadio } from '$src/app/trackActions';
import { t } from '$src/core/l10n/appLocalizations.svelte';
import { ipcInvokeOrThrow } from '$src/lib/ipc';
import { libraryStore, mapYtAlbum, mapYtArtist, mapYtTrack } from '$src/state/library.svelte';
import type { Album, Artist, SearchResult, Track } from '$src/state/types';
import { goAlbum, goArtist } from '$src/ui/navigation/waveNav';

export interface SearchResults {
  tracks: Track[];
  albums: Album[];
  artists: Artist[];
}

type RankedMatch = SearchResult & { score: number };

const exactNameScore = 4;
const exactArtistScore = exactNameScore + 1;
const normCache = new WeakMap<object, { a: string; b: string; c: string }>();
const filterHaystackCache = new WeakMap<Track, string>();

/** Fast substring filter over pre-lowered track fields cached by object identity. */
export function matchesTrackFilter(track: Track, lowerQuery: string): boolean {
  let hay = filterHaystackCache.get(track);
  if (hay === undefined) {
    hay = `${track.title}\0${track.artist}\0${track.album}`.toLowerCase();
    filterHaystackCache.set(track, hay);
  }
  return hay.includes(lowerQuery);
}

function searchText(value: string): string {
  // Fold Latin accents only; keep Indic matras, Hangul syllables, and Kana intact.
  return value.normalize('NFKC')
    .replace(/[\u00C0-\u024F\u1E00-\u1EFF]/gu, (ch) => ch.normalize('NFD').replace(/\p{M}+/gu, ''))
    .toLowerCase()
    .replace(/['’]/g, '')
    .replace(/[^\p{L}\p{N}\p{M}]+/gu, ' ')
    .trim();
}

function normTrack(t: Track) {
  let hit = normCache.get(t);
  if (!hit) {
    hit = { a: searchText(t.title), b: searchText(t.artist), c: searchText(t.album) };
    normCache.set(t, hit);
  }
  return hit;
}

function normArtist(a: Artist) {
  let hit = normCache.get(a);
  if (!hit) {
    hit = { a: searchText(a.name), b: '', c: '' };
    normCache.set(a, hit);
  }
  return hit;
}

function normAlbum(al: Album) {
  let hit = normCache.get(al);
  if (!hit) {
    hit = { a: searchText(al.title), b: searchText(al.artist), c: '' };
    normCache.set(al, hit);
  }
  return hit;
}

function rank(query: string, label: string, exactScore: number, prefixScore = 2): number {
  if (label === query) return exactScore;
  if (label.startsWith(query)) return prefixScore;
  return label.includes(query) ? 1 : 0;
}

function trackScore(query: string, track: Track): number {
  const { a: title, b: artist } = normTrack(track);
  if (query === `${title} ${artist}` || query === `${artist} ${title}`) return exactArtistScore + 1;
  return rank(query, title, exactNameScore);
}

function rankResults(query: string, results: SearchResults): RankedMatch[] {
  return [
    ...results.tracks.map((item) => ({ kind: 'track' as const, item, score: trackScore(query, item) })),
    ...results.artists.map((item) => ({ kind: 'artist' as const, item, score: rank(query, normArtist(item).a, exactArtistScore, 2.5) })),
    ...results.albums.map((item) => ({ kind: 'album' as const, item, score: rank(query, normAlbum(item).a, exactNameScore - 1) })),
  ];
}

export function searchMatches(input: string, remote?: SearchResults): RankedMatch[] {
  const query = searchText(input);
  if (!query) return [];

  const local: RankedMatch[] = [];
  for (const item of libraryStore.tracks) {
    const n = normTrack(item);
    let score = query === `${n.a} ${n.b}` || query === `${n.b} ${n.a}` ? exactArtistScore + 1 : rank(query, n.a, exactNameScore);
    if (score > 0 || n.b.includes(query) || n.c.includes(query)) {
      local.push({ kind: 'track', item, score });
    }
  }
  for (const item of libraryStore.artists) {
    const score = rank(query, normArtist(item).a, exactArtistScore, 2.5);
    if (score > 0) local.push({ kind: 'artist', item, score });
  }
  for (const item of libraryStore.albums) {
    const n = normAlbum(item);
    const score = rank(query, n.a, exactNameScore - 1);
    if (score > 0 || n.b.includes(query)) {
      local.push({ kind: 'album', item, score });
    }
  }
  const online = remote ? rankResults(query, remote) : [];
  const onlineKinds = new Set(online.map((match) => match.kind));
  const seen = new Set<string>();
  return [
    ...online,
    ...local.filter((match) => !onlineKinds.has(match.kind) || match.score >= exactNameScore),
  ].filter((match) => {
    const key = `${match.kind}:${match.item.id}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  }).sort((a, b) => b.score - a.score);
}

/** YouTube Music's own "Top result" for a query (backend `yt_search_top_result`). */
export interface TopResult {
  kind: 'artist' | 'album' | 'song' | 'video' | 'playlist';
  name: string;
  typeLabel: string;
  subtitle: string;
  artist: string;
  artistBrowseId: string;
  browseId: string;
  videoId: string;
  playlistId: string;
  artworkUrl: string;
}

export interface PlaylistResult {
  id: string;
  title: string;
  author: string;
  trackCountText: string;
  artworkUrl: string;
}

const TOP_CACHE_MAX = 64;
const topResultCache = new Map<string, TopResult | null>();
const playlistResultCache = new Map<string, PlaylistResult[]>();
const videoResultCache = new Map<string, Track[]>();
const searchResultsCache = new Map<string, SearchResults>();

function touchLru<T>(cache: Map<string, T>, key: string): T | undefined {
  if (!cache.has(key)) return undefined;
  const val = cache.get(key) as T;
  cache.delete(key);
  cache.set(key, val);
  return val;
}

function setLru<T>(cache: Map<string, T>, key: string, value: T) {
  cache.delete(key);
  if (cache.size >= TOP_CACHE_MAX) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(key, value);
}

export function peekTopResult(query: string): TopResult | null | undefined {
  return touchLru(topResultCache, query);
}

export function peekPlaylistResults(query: string, limit: number): PlaylistResult[] | undefined {
  return touchLru(playlistResultCache, `${query}|${limit}`);
}

export async function fetchTopResult(query: string): Promise<TopResult | null> {
  const hit = touchLru(topResultCache, query);
  if (hit !== undefined) return hit;
  const res = await ipcInvokeOrThrow<TopResult | null>('yt_search_top_result', { query });
  // Only real answers are remembered: a failed or empty one must be asked again.
  if (res) setLru(topResultCache, query, res);
  return res;
}

export async function fetchPlaylistResults(query: string, limit: number): Promise<PlaylistResult[]> {
  const key = `${query}|${limit}`;
  const hit = touchLru(playlistResultCache, key);
  if (hit !== undefined) return hit;
  const res = await ipcInvokeOrThrow<PlaylistResult[]>('yt_search_playlists', { query, limit });
  const mapped = Array.isArray(res) ? res.filter((p) => p.id) : [];
  if (mapped.length) setLru(playlistResultCache, key, mapped);
  return mapped;
}

export async function fetchVideoResults(query: string, limit: number): Promise<Track[]> {
  const key = `${query}|${limit}`;
  const hit = touchLru(videoResultCache, key);
  if (hit !== undefined) return hit;
  const res = await ipcInvokeOrThrow<Parameters<typeof mapYtTrack>[0][]>('yt_search_videos', { query, limit });
  const videos = (res ?? []).filter((video) => video.videoId).map(mapYtTrack);
  if (videos.length) setLru(videoResultCache, key, videos);
  return videos;
}

/** Turns the top result into the app's own entity so it opens/plays like any other result. */
export function topResultEntity(top: TopResult, results: SearchResults): SearchResult | null {
  if (top.kind === 'artist') {
    const item = results.artists.find((a) => a.id === top.browseId) ??
      mapYtArtist({ kind: 'artist', name: top.name, artist: '', subtitle: top.subtitle, browseId: top.browseId, playlistId: '', artworkUrl: top.artworkUrl });
    return { kind: 'artist', item };
  }
  if (top.kind === 'album') {
    const item = results.albums.find((a) => a.id === top.browseId) ??
      mapYtAlbum({ kind: 'album', name: top.name, artist: top.artist, subtitle: top.subtitle, browseId: top.browseId, playlistId: '', artworkUrl: top.artworkUrl });
    return { kind: 'album', item };
  }
  if ((top.kind === 'song' || top.kind === 'video') && top.videoId) {
    const item = results.tracks.find((t) => t.videoId === top.videoId) ??
      mapYtTrack({ videoId: top.videoId, title: top.name, artist: top.artist, album: '', artworkUrl: top.artworkUrl, durationSeconds: parseDuration(top.subtitle), albumBrowseId: '' });
    return { kind: 'track', item };
  }
  return null;
}

function parseDuration(subtitle: string): number {
  const m = subtitle.match(/(?:^|\s)(\d{1,2}):(\d{2})(?::(\d{2}))?(?:\s|$)/);
  if (!m) return 0;
  return m[3] ? Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3]) : Number(m[1]) * 60 + Number(m[2]);
}

export function peekSearchResults(query: string, limits: Record<keyof SearchResults, number>): SearchResults | undefined {
  return touchLru(searchResultsCache, `${query}|${limits.tracks}|${limits.albums}|${limits.artists}`);
}

/**
 * Songs, albums and artists for a query. `onPart` gets each group as it arrives, so one slow
 * request never holds back the others. Rejects only when all three fail.
 */
export async function fetchSearchResults(
  query: string,
  limits: Record<keyof SearchResults, number>,
  onPart?: (results: SearchResults) => void,
): Promise<SearchResults> {
  const key = `${query}|${limits.tracks}|${limits.albums}|${limits.artists}`;
  const hit = touchLru(searchResultsCache, key);
  if (hit !== undefined) return hit;
  let mapped: SearchResults = { tracks: [], albums: [], artists: [] };
  const add = (part: Partial<SearchResults>) => {
    mapped = { ...mapped, ...part };
    onPart?.(mapped);
  };
  const settled = await Promise.allSettled([
    ipcInvokeOrThrow<Parameters<typeof mapYtTrack>[0][]>('yt_search_songs', { query, limit: limits.tracks })
      .then((tracks) => add({ tracks: (tracks ?? []).map(mapYtTrack) })),
    ipcInvokeOrThrow<Parameters<typeof mapYtAlbum>[0][]>('yt_search_albums', { query, limit: limits.albums })
      .then((albums) => add({ albums: (albums ?? []).map(mapYtAlbum) })),
    ipcInvokeOrThrow<Parameters<typeof mapYtArtist>[0][]>('yt_search_artists', { query, limit: limits.artists })
      .then((artists) => add({ artists: (artists ?? []).filter((artist) => artist.browseId).map(mapYtArtist) })),
  ]);
  const failed = settled.filter((part) => part.status === 'rejected');
  if (failed.length === settled.length) throw failed[0].reason;
  if (!failed.length && mapped.tracks.length + mapped.albums.length + mapped.artists.length) {
    setLru(searchResultsCache, key, mapped);
  }
  return mapped;
}

export function rememberSearchResults(results: SearchResults) {
  libraryStore.upsertTracks(results.tracks);
  libraryStore.upsertAlbums(results.albums);
  libraryStore.upsertArtists(results.artists);
}

export function searchResultDetails(result: SearchResult) {
  if (result.kind === 'artist') {
    return { label: result.item.name, sub: t('searchBadgeArtist', 'Artist'), art: result.item.artworkUrl };
  }
  const { title, artist, artworkUrl } = result.item;
  const type = result.kind === 'track' ? t('searchBadgeSong', 'Song') : t('searchBadgeAlbum', 'Album');
  return { label: title, sub: artist ? `${type} · ${artist}` : type, art: artworkUrl };
}

export function openSearchResult(result: SearchResult, query = '', tracks?: Track[]) {
  const { item } = result;
  // Rebuild the entry here so a ranked result does not persist a query-specific score.
  if (result.kind === 'track') {
    void libraryStore.recordSearchResult({ kind: 'track', item: result.item }, query);
    playTrackRadio(result.item);
  } else if (result.kind === 'album') {
    void libraryStore.recordSearchResult({ kind: 'album', item: result.item }, query);
    if (!libraryStore.albums.some((album) => album.id === item.id)) libraryStore.upsertAlbums([result.item]);
    goAlbum(item.id);
  } else {
    void libraryStore.recordSearchResult({ kind: 'artist', item: result.item }, query);
    if (!libraryStore.artists.some((artist) => artist.id === item.id)) libraryStore.upsertArtists([result.item]);
    goArtist(item.id);
  }
}

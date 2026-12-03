import { playTrackRadio } from '$src/app/trackActions';
import { t } from '$src/core/l10n/appLocalizations.svelte';
import { ipcInvoke } from '$src/lib/ipc';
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

function searchText(value: string): string {
  // Fold Latin accents only; keep Indic matras, Hangul syllables, and Kana intact.
  return value.normalize('NFKC')
    .replace(/[\u00C0-\u024F\u1E00-\u1EFF]/gu, (ch) => ch.normalize('NFD').replace(/\p{M}+/gu, ''))
    .toLowerCase()
    .replace(/['’]/g, '')
    .replace(/[^\p{L}\p{N}\p{M}]+/gu, ' ')
    .trim();
}

function rank(query: string, label: string, exactScore: number, prefixScore = 2): number {
  if (label === query) return exactScore;
  if (label.startsWith(query)) return prefixScore;
  return label.includes(query) ? 1 : 0;
}

function trackScore(query: string, track: Track): number {
  const title = searchText(track.title);
  const artist = searchText(track.artist);
  if (query === `${title} ${artist}` || query === `${artist} ${title}`) return exactArtistScore + 1;
  return rank(query, title, exactNameScore);
}

function rankResults(query: string, results: SearchResults): RankedMatch[] {
  return [
    ...results.tracks.map((item) => ({ kind: 'track' as const, item, score: trackScore(query, item) })),
    ...results.artists.map((item) => ({ kind: 'artist' as const, item, score: rank(query, searchText(item.name), exactArtistScore, 2.5) })),
    ...results.albums.map((item) => ({ kind: 'album' as const, item, score: rank(query, searchText(item.title), exactNameScore - 1) })),
  ];
}

export function searchMatches(input: string, remote?: SearchResults): RankedMatch[] {
  const query = searchText(input);
  if (!query) return [];

  const local = rankResults(query, libraryStore).filter((match) => {
    if (match.score > 0) return true;
    if (match.kind === 'artist') return false;
    return searchText(match.item.artist).includes(query) ||
      (match.kind === 'track' && searchText(match.item.album).includes(query));
  });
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

export async function fetchTopResult(query: string): Promise<TopResult | null> {
  return (await ipcInvoke<TopResult | null>('yt_search_top_result', { query })) ?? null;
}

export async function fetchPlaylistResults(query: string, limit: number): Promise<PlaylistResult[]> {
  const res = await ipcInvoke<PlaylistResult[]>('yt_search_playlists', { query, limit });
  return Array.isArray(res) ? res.filter((p) => p.id) : [];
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

export async function fetchSearchResults(query: string, limits: Record<keyof SearchResults, number>): Promise<SearchResults> {
  const [tracks, albums, artists] = await Promise.all([
    ipcInvoke<Parameters<typeof mapYtTrack>[0][]>('yt_search_songs', { query, limit: limits.tracks }),
    ipcInvoke<Parameters<typeof mapYtAlbum>[0][]>('yt_search_albums', { query, limit: limits.albums }),
    ipcInvoke<Parameters<typeof mapYtArtist>[0][]>('yt_search_artists', { query, limit: limits.artists }),
  ]);
  return {
    tracks: Array.isArray(tracks) ? tracks.map(mapYtTrack) : [],
    albums: Array.isArray(albums) ? albums.map(mapYtAlbum) : [],
    artists: Array.isArray(artists) ? artists.filter((artist) => artist.browseId).map(mapYtArtist) : [],
  };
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

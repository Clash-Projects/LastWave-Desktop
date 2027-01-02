import type { Track } from '../state/types';

export const RADIO_BATCH_SIZE = 10;
export const RADIO_REFILL_THRESHOLD = 6;
export const RADIO_FETCH_LIMIT = 25;

const DISALLOWED_RADIO_TERMS = [
  'mashup',
  'jukebox',
  'megamix',
  'nonstop',
  'all songs',
  'compilation',
];

export interface RawYtRadioTrack {
  videoId: string;
  title: string;
  artist: string;
  album?: string;
  artworkUrl?: string;
  durationSeconds?: number;
  albumBrowseId?: string;
}

export interface RawSpotifyRadioTrack {
  name: string;
  artist: string;
  album?: string;
  artworkUrl?: string;
  durationSeconds?: number;
}

export interface RadioToast {
  title: string;
  subtitle?: string;
  severity: 'info' | 'success' | 'warning' | 'error';
}

export interface RadioFetchDeps {
  recommendationSource: 'youtube' | 'spotify';
  spotifyConnected: boolean;
  fetchSpotifyRadio?: (track: Track) => Promise<Track[]>;
  findBestMatch: (track: Track) => Promise<string | null>;
  fetchRelated: (videoId: string, limit: number) => Promise<Track[]>;
}

export interface StartSongRadioDeps extends RadioFetchDeps {
  isSameAsCurrent: (track: Track) => boolean;
  playRadio: (track: Track, sourceLabel?: string) => void;
  beginGeneration: () => number;
  isGenerationCurrent: (generation: number) => boolean;
  replaceUpcomingWithRadio: (
    seedTrack: Track,
    tracks: Track[],
    seedKey: string,
    generation: number
  ) => Promise<boolean>;
  showToast: (toast: RadioToast) => void;
}

export interface RefillSongRadioDeps extends RadioFetchDeps {
  isStillActive: () => boolean;
  appendTracks: (tracks: Track[]) => void;
}

export type RadioFetchResult =
  | { status: 'ok'; tracks: Track[] }
  | { status: 'no_source'; tracks: [] }
  | { status: 'error'; tracks: [] };

export type StartSongRadioResult =
  | { ok: true; mode: 'play' }
  | { ok: true; mode: 'seed'; addedCount: number }
  | { ok: false; mode: 'unsupported' | 'empty' | 'error' | 'cancelled' };

export function isSameTrack(a: Track | null | undefined, b: Track | null | undefined): boolean {
  if (!a || !b) return false;
  const aId = a.id?.trim();
  const bId = b.id?.trim();
  if (aId && bId && aId === bId) return true;
  const aVid = a.videoId?.trim();
  const bVid = b.videoId?.trim();
  if (aVid && bVid && aVid === bVid) return true;
  const aPath = a.localPath?.trim();
  const bPath = b.localPath?.trim();
  if (aPath && bPath && aPath === bPath) return true;
  return false;
}

export function trackRadioSeedKey(track: Track): string {
  const vid = track.videoId?.trim();
  if (vid) return vid;
  const localPath = track.localPath?.trim();
  if (localPath) return localPath;
  return `${track.title.trim().toLowerCase()}|${track.artist.trim().toLowerCase()}`;
}

export function isDisallowedRadioTitle(title: string): boolean {
  const lower = title.toLowerCase();
  return DISALLOWED_RADIO_TERMS.some((term) => lower.includes(term));
}

export function normalizeRadioBaseTitle(title: string): string {
  const lower = title.trim().toLowerCase();
  const stripped = lower
    .replace(/[\(\[][^\)\]]*[\)\]]/g, ' ')
    .replace(
      /\s+(?:-\s+)?(?:explicit|clean|single version|single|radio edit|club mix|dub mix|extended mix|live|unplugged|acoustic|demo|remaster(?:ed)?(?:\s+\d{4})?|mono|stereo|slowed|reverb|spee?d up|nightcore|lo[\s-]?fi|remix(?:es|ed)?|rmx|instrumental|karaoke)\s*$/g,
      ''
    )
    .replace(/[^\p{L}\p{N}\s]+/gu, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  return stripped || lower;
}

export function primaryRadioArtist(artist: string): string {
  return (
    artist
      .split(/\s*(?:,|&|\bfeat\.?|\bft\.?|\bx\b)\s*/i)[0]
      ?.trim()
      .toLowerCase() ?? ''
  );
}

export function isDuplicateRadioTrack(candidate: Track, existing: Track[]): boolean {
  const candVid = candidate.videoId?.trim() ?? '';
  const candKey = `${candidate.title.trim().toLowerCase()}|${candidate.artist.trim().toLowerCase()}`;
  const candBase = normalizeRadioBaseTitle(candidate.title);
  const candArtist = primaryRadioArtist(candidate.artist);

  return existing.some((item) => {
    const itemVid = item.videoId?.trim() ?? '';
    if (candVid && itemVid && candVid === itemVid) return true;
    const itemKey = `${item.title.trim().toLowerCase()}|${item.artist.trim().toLowerCase()}`;
    if (candKey === itemKey) return true;
    const itemArtist = primaryRadioArtist(item.artist);
    if (!candBase || !candArtist || !itemArtist) return false;
    return candArtist === itemArtist && normalizeRadioBaseTitle(item.title) === candBase;
  });
}

export function selectRadioTracks(
  candidates: Track[],
  existingTracks: Track[],
  excludedSeedKeys: Set<string>,
  limit = RADIO_BATCH_SIZE
): Track[] {
  const cap = Math.max(0, limit);
  if (cap === 0) return [];
  const picked: Track[] = [];
  const seen: Track[] = [...existingTracks];

  for (const candidate of candidates) {
    if (picked.length >= cap) break;
    if (!candidate.title?.trim() || candidate.isPodcast) continue;
    if (isDisallowedRadioTitle(candidate.title)) continue;
    const vid = candidate.videoId?.trim();
    const seedKey = trackRadioSeedKey(candidate);
    if (excludedSeedKeys.has(seedKey) || (vid && excludedSeedKeys.has(vid))) continue;
    if (isDuplicateRadioTrack(candidate, seen)) continue;
    picked.push(candidate);
    seen.push(candidate);
  }
  return picked;
}

export function shouldRefillRadio(
  queueLength: number,
  currentIndex: number,
  remainingThreshold = RADIO_REFILL_THRESHOLD
): boolean {
  if (queueLength <= 0 || currentIndex < 0 || currentIndex >= queueLength) return false;
  const remaining = queueLength - currentIndex - 1;
  return remaining <= remainingThreshold;
}

export function mapRadioYtTrack(raw: RawYtRadioTrack): Track {
  const id = raw.videoId || `${raw.title}-${raw.artist}`;
  return {
    id,
    videoId: raw.videoId,
    title: raw.title || 'Unknown Title',
    artist: raw.artist || 'Unknown Artist',
    artists: raw.artist ? raw.artist.split(/,\s*/).filter(Boolean) : ['Unknown Artist'],
    album: raw.album?.trim() || '',
    albumId: raw.albumBrowseId || undefined,
    durationSec: Math.max(0, Number(raw.durationSeconds) || 0),
    artworkUrl: raw.artworkUrl || '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

export function mapRadioSpotifyTrack(row: RawSpotifyRadioTrack): Track {
  return {
    id: `sp:${row.name}|${row.artist}`,
    videoId: '',
    title: row.name || 'Unknown Title',
    artist: row.artist || 'Unknown Artist',
    artists: row.artist ? row.artist.split(/,\s*/).filter(Boolean) : ['Unknown Artist'],
    album: row.album?.trim() || '',
    durationSec: Math.max(0, Number(row.durationSeconds) || 0),
    artworkUrl: row.artworkUrl || '',
    accentColor: '#1db954',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

export async function fetchRadioRecommendations(
  track: Track,
  deps: RadioFetchDeps
): Promise<RadioFetchResult> {
  let sawError = false;

  if (deps.recommendationSource === 'spotify' && deps.spotifyConnected && deps.fetchSpotifyRadio) {
    try {
      const picks = await deps.fetchSpotifyRadio(track);
      if (picks.length > 0) {
        return { status: 'ok', tracks: picks };
      }
    } catch {
      sawError = true;
    }
  }

  let videoId = track.videoId?.trim() ?? '';
  if (!videoId) {
    if (!track.title?.trim() && !track.artist?.trim()) {
      return { status: sawError ? 'error' : 'no_source', tracks: [] };
    }
    try {
      videoId = (await deps.findBestMatch(track))?.trim() ?? '';
    } catch {
      return { status: 'error', tracks: [] };
    }
    if (!videoId) {
      return { status: sawError ? 'error' : 'no_source', tracks: [] };
    }
  }

  try {
    const related = await deps.fetchRelated(videoId, RADIO_FETCH_LIMIT);
    return { status: 'ok', tracks: related };
  } catch {
    return { status: 'error', tracks: [] };
  }
}

export async function startSongRadio(
  track: Track,
  deps: StartSongRadioDeps
): Promise<StartSongRadioResult> {
  if (track.isPodcast) {
    deps.showToast({
      title: 'Radio unavailable for podcasts',
      subtitle: track.title,
      severity: 'warning',
    });
    return { ok: false, mode: 'unsupported' };
  }

  if (!deps.isSameAsCurrent(track)) {
    deps.playRadio(track, 'Radio');
    deps.showToast({
      title: 'Started radio',
      subtitle: track.title,
      severity: 'info',
    });
    return { ok: true, mode: 'play' };
  }

  const generation = deps.beginGeneration();
  const seedKey = trackRadioSeedKey(track);
  const fetched = await fetchRadioRecommendations(track, deps);

  if (!deps.isGenerationCurrent(generation) || !deps.isSameAsCurrent(track)) {
    return { ok: false, mode: 'cancelled' };
  }

  if (fetched.status === 'error') {
    deps.showToast({
      title: 'Could not start radio',
      subtitle: track.title,
      severity: 'warning',
    });
    return { ok: false, mode: 'error' };
  }

  if (fetched.status === 'no_source') {
    deps.showToast({
      title: 'Could not start radio',
      subtitle: 'No similar tracks found for this song',
      severity: 'warning',
    });
    return { ok: false, mode: 'empty' };
  }

  const seedExclusions = new Set<string>([seedKey]);
  const vid = track.videoId?.trim();
  if (vid) seedExclusions.add(vid);
  const selected = selectRadioTracks(fetched.tracks, [track], seedExclusions, RADIO_BATCH_SIZE);

  if (selected.length === 0) {
    deps.showToast({
      title: 'No similar tracks found',
      subtitle: track.title,
      severity: 'warning',
    });
    return { ok: false, mode: 'empty' };
  }

  const applied = await deps.replaceUpcomingWithRadio(track, selected, seedKey, generation);
  if (!applied) {
    return { ok: false, mode: 'cancelled' };
  }

  deps.showToast({
    title: 'Started radio',
    subtitle: `Queued ${selected.length} similar tracks from ${track.title}`,
    severity: 'success',
  });
  return { ok: true, mode: 'seed', addedCount: selected.length };
}

export async function refillSongRadio(
  currentTrack: Track | null | undefined,
  queue: Track[],
  currentIndex: number,
  usedSeedKeys: Set<string>,
  deps: RefillSongRadioDeps
): Promise<Track[]> {
  if (!currentTrack || currentTrack.isPodcast) return [];
  if (!shouldRefillRadio(queue.length, currentIndex)) return [];

  const seedKey = trackRadioSeedKey(currentTrack);
  if (usedSeedKeys.has(seedKey)) return [];
  usedSeedKeys.add(seedKey);

  const fetched = await fetchRadioRecommendations(currentTrack, deps);
  if (fetched.status !== 'ok' || !deps.isStillActive()) return [];

  const fresh = selectRadioTracks(fetched.tracks, queue, usedSeedKeys, RADIO_BATCH_SIZE);
  if (fresh.length === 0 || !deps.isStillActive()) return [];

  deps.appendTracks(fresh);
  return fresh;
}

import { splitArtistNames } from '../../lib/artistNames.ts';
import type { PlayLog } from '$src/features/stats/statsEngine';
import type { Track } from '$src/state/types';

export interface ScrobblerRecentTrack {
  name: string;
  artist: string;
  artworkUrl?: string;
  timestampMillis?: number | null;
}

export interface LocalRecentArtwork {
  title: string;
  artist: string;
  artworkUrl?: string;
}

export interface MergeHistoryInput {
  ytTracks: Track[];
  scrobblerTracks: ScrobblerRecentTrack[];
  playLog: PlayLog | null;
  knownTracks: Track[];
  cachedArtworks?: LocalRecentArtwork[];
  limit?: number;
}

interface TimestampedPlay {
  track: Track;
  timestampMs: number;
  key: string;
}

const SAME_PLAY_WINDOW_MS = 5 * 60 * 1000;

function trackKey(title: string, artist: string): string {
  return `${title.trim().toLowerCase()}|${artist.trim().toLowerCase()}`;
}

function mergeTrackInfo(primary: Track, fallback?: Track): Track {
  if (!fallback) return primary;
  return {
    ...primary,
    videoId: primary.videoId || fallback.videoId,
    album: primary.album || fallback.album,
    albumId: primary.albumId || fallback.albumId,
    artworkUrl: primary.artworkUrl || fallback.artworkUrl,
    durationSec: primary.durationSec > 0 ? primary.durationSec : fallback.durationSec,
    localPath: primary.localPath || fallback.localPath,
    isLocal: primary.isLocal ?? fallback.isLocal,
    artists: primary.artists.length > 0 ? primary.artists : fallback.artists,
  };
}

function infoScore(track: Track): number {
  let score = 0;
  if (track.videoId) score += 4;
  if (track.artworkUrl) score += 2;
  if (track.album) score += 1;
  if (track.durationSec > 0) score += 1;
  return score;
}

function makeFallbackTrack(
  title: string,
  artist: string,
  album: string,
  artworkUrl: string,
  durationSec: number,
  artists?: string[],
): Track {
  const safeTitle = title.trim() || 'Unknown Title';
  const safeArtist = artist.trim() || 'Unknown Artist';
  return {
    id: `hist-${trackKey(safeTitle, safeArtist)}`,
    videoId: '',
    title: safeTitle,
    artist: safeArtist,
    artists:
      artists && artists.length > 0
        ? artists
        : splitArtistNames(safeArtist),
    album: album.trim(),
    durationSec: Math.max(0, Math.round(durationSec || 0)),
    artworkUrl,
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
  };
}

/**
 * Merges YouTube Music history, scrobbler recent tracks, and the local SQLite
 * play log into a single deduplicated, most-recent-first Track list.
 */
export function mergeUnifiedHistory({
  ytTracks,
  scrobblerTracks,
  playLog,
  knownTracks,
  cachedArtworks = [],
  limit = 150,
}: MergeHistoryInput): Track[] {
  const knownByKey = new Map<string, Track>();
  for (const t of knownTracks) {
    const k = trackKey(t.title, t.artist);
    knownByKey.set(k, mergeTrackInfo(knownByKey.get(k) ?? t, t));
  }
  for (const t of ytTracks) {
    const k = trackKey(t.title, t.artist);
    knownByKey.set(k, mergeTrackInfo(t, knownByKey.get(k)));
  }

  const artByKey = new Map<string, string>();
  for (const item of cachedArtworks) {
    if (item.artworkUrl) {
      artByKey.set(trackKey(item.title, item.artist), item.artworkUrl);
    }
  }

  const timestamped: TimestampedPlay[] = [];

  if (playLog) {
    for (let i = playLog.track.length - 1; i >= 0; i--) {
      const trackIdx = playLog.track[i];
      const tuple = playLog.tracks[trackIdx];
      if (!tuple) continue;
      const [title, artist, album] = tuple;
      if (!title) continue;
      const k = trackKey(title, artist);
      const known = knownByKey.get(k);
      const art = known?.artworkUrl || artByKey.get(k) || '';
      const base = makeFallbackTrack(
        title,
        artist,
        album,
        art,
        playLog.dur[i] ?? 0,
        playLog.artists?.[trackIdx],
      );
      const enriched = mergeTrackInfo(known ? { ...known, ...base, id: known.id } : base, known);
      timestamped.push({
        track: enriched,
        timestampMs: (playLog.at[i] ?? 0) * 1000,
        key: k,
      });
    }
  }

  for (const sc of scrobblerTracks) {
    if (!sc.name) continue;
    const k = trackKey(sc.name, sc.artist);
    const known = knownByKey.get(k);
    const art = sc.artworkUrl || known?.artworkUrl || artByKey.get(k) || '';
    const base = makeFallbackTrack(sc.name, sc.artist, '', art, 0);
    const enriched = mergeTrackInfo(known ? { ...known, artworkUrl: art || known.artworkUrl } : base, known);
    timestamped.push({
      track: enriched,
      timestampMs: sc.timestampMillis ?? 0,
      key: k,
    });
  }

  timestamped.sort((a, b) => b.timestampMs - a.timestampMs);

  const merged: Track[] = [];
  const lastSeenAtByKey = new Map<string, number>();
  const seenKeys = new Set<string>();

  for (const entry of timestamped) {
    const prevTs = lastSeenAtByKey.get(entry.key);
    if (prevTs !== undefined && Math.abs(prevTs - entry.timestampMs) <= SAME_PLAY_WINDOW_MS) {
      const idx = merged.findIndex((t) => trackKey(t.title, t.artist) === entry.key);
      if (idx >= 0) {
        merged[idx] =
          infoScore(entry.track) > infoScore(merged[idx])
            ? mergeTrackInfo(entry.track, merged[idx])
            : mergeTrackInfo(merged[idx], entry.track);
      }
      continue;
    }
    lastSeenAtByKey.set(entry.key, entry.timestampMs);
    seenKeys.add(entry.key);
    merged.push(entry.track);
    if (merged.length >= limit) return merged;
  }

  for (const yt of ytTracks) {
    const k = trackKey(yt.title, yt.artist);
    if (seenKeys.has(k)) continue;
    seenKeys.add(k);
    merged.push(yt);
    if (merged.length >= limit) break;
  }

  return merged;
}

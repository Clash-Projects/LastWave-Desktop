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
  title: string;
  artist: string;
  artists?: string[];
  album: string;
  durationSec: number;
  artworkUrl: string;
  timestampMs: number;
  key: string;
}

const SAME_PLAY_WINDOW_MS = 5 * 60 * 1000;

function trackKey(title: string, artist: string): string {
  return JSON.stringify([title.trim().toLowerCase(), artist.trim().toLowerCase()]);
}

function compatibleRecording(a: TimestampedPlay, b: Pick<Track, 'album' | 'durationSec'>): boolean {
  if (a.album && b.album && a.album.trim().toLowerCase() !== b.album.trim().toLowerCase()) return false;
  // Allow a few seconds of variation in the length reported by different sources.
  return !a.durationSec || !b.durationSec || Math.abs(a.durationSec - b.durationSec) < 5;
}

function resolveRecording(play: TimestampedPlay, candidates: Track[] = []): Track {
  const matches = candidates.filter((track) => compatibleRecording(play, track));
  // A file path takes precedence over a video ID in the player. Take all playback
  // fields from one recording, or leave the play unresolved when it is ambiguous.
  if (matches.length !== 1) return makeFallbackTrack(play);
  const source = matches[0];
  return {
    ...source,
    album: play.album || source.album,
    artworkUrl: play.artworkUrl || source.artworkUrl,
    durationSec: play.durationSec || source.durationSec,
    artists: play.artists?.length ? play.artists : source.artists,
  };
}

function makeFallbackTrack({ title, artist, album, durationSec, artworkUrl, artists }: TimestampedPlay): Track {
  const safeTitle = title.trim() || 'Unknown Title';
  const safeArtist = artist.trim() || 'Unknown Artist';
  const identity = [safeTitle.toLowerCase(), safeArtist.toLowerCase(), album.trim().toLowerCase(), durationSec];
  return {
    id: `hist-${JSON.stringify(identity)}`,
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
  const knownByKey = new Map<string, Track[]>();
  for (const track of [...ytTracks, ...knownTracks]) {
    if (!track.videoId && !track.localPath) continue;
    const key = trackKey(track.title, track.artist);
    const candidates = knownByKey.get(key) ?? [];
    if (!candidates.some((t) => t.id === track.id)) candidates.push(track);
    knownByKey.set(key, candidates);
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
      timestamped.push({
        title,
        artist,
        artists: playLog.artists?.[trackIdx],
        album: album.trim(),
        durationSec: playLog.dur[i] ?? 0,
        artworkUrl: '',
        timestampMs: (playLog.at[i] ?? 0) * 1000,
        key: trackKey(title, artist),
      });
    }
  }

  for (const sc of scrobblerTracks) {
    if (!sc.name) continue;
    timestamped.push({
      title: sc.name,
      artist: sc.artist,
      album: '',
      durationSec: 0,
      artworkUrl: sc.artworkUrl || '',
      timestampMs: sc.timestampMillis ?? 0,
      key: trackKey(sc.name, sc.artist),
    });
  }

  timestamped.sort((a, b) => b.timestampMs - a.timestampMs);

  // Combine a scrobble with the play log before looking up a source. Only the
  // log can distinguish releases with the same title and artist.
  const plays: TimestampedPlay[] = [];
  const recent = new Map<string, TimestampedPlay>();
  for (const entry of timestamped) {
    const prev = recent.get(entry.key);
    if (
      prev && prev.timestampMs - entry.timestampMs <= SAME_PLAY_WINDOW_MS &&
      compatibleRecording(prev, entry)
    ) {
      prev.album ||= entry.album;
      prev.durationSec ||= entry.durationSec;
      prev.artworkUrl ||= entry.artworkUrl;
      prev.artists ??= entry.artists;
      continue;
    }
    if (plays.length >= limit) break;
    recent.set(entry.key, entry);
    plays.push(entry);
  }

  const merged = plays.map((play) => {
    const row = resolveRecording(play, knownByKey.get(play.key));
    row.artworkUrl ||= artByKey.get(play.key) || '';
    return row;
  });
  const seenIds = new Set(merged.map((track) => track.id));
  for (const yt of ytTracks) {
    if (merged.length >= limit) break;
    if (seenIds.has(yt.id)) continue;
    seenIds.add(yt.id);
    merged.push(yt);
  }
  return merged;
}

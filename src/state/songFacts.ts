import { setBoundedMap } from '../lib/boundedCache';
import type { Track } from './types';

/** What YouTube Music says about a song that queues, playlists and history don't store. */
interface SongFacts {
  explicit?: boolean;
  plays?: string;
}

const cacheKey = 'lw_song_facts';
const cacheLimit = 3000;
let saveTimer: ReturnType<typeof setTimeout> | null = null;

function readFacts(): Map<string, SongFacts> {
  try {
    const entries: unknown = JSON.parse(localStorage.getItem(cacheKey) ?? '[]');
    if (Array.isArray(entries)) return new Map(entries.slice(-cacheLimit) as [string, SongFacts][]);
  } catch {
    // Refilled as songs are listed again.
  }
  return new Map();
}

const facts = readFacts();

function save() {
  saveTimer = null;
  try {
    localStorage.setItem(cacheKey, JSON.stringify([...facts]));
  } catch {
    // Still available for this session.
  }
}

export function rememberSongFacts(videoId: string, explicit?: boolean, plays?: string) {
  if (!videoId || (!explicit && !plays)) return;
  const known = facts.get(videoId);
  const next = { explicit: explicit || known?.explicit, plays: plays || known?.plays };
  if (known && known.explicit === next.explicit && known.plays === next.plays) return;
  setBoundedMap(facts, videoId, next, cacheLimit);
  saveTimer ??= setTimeout(save, 2000);
}

export function isExplicit(track: Pick<Track, 'videoId' | 'isExplicit'>): boolean {
  return Boolean(track.isExplicit || facts.get(track.videoId)?.explicit);
}

export function playCountText(track: Pick<Track, 'videoId' | 'playCount'>): string {
  return track.playCount || facts.get(track.videoId)?.plays || '';
}

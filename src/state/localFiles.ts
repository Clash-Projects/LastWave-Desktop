import type { DownloadItem, Track } from './types';

export interface LocalDeleteFailure {
  path: string;
  error: string;
}

export interface LocalDeleteResult {
  deletedPaths: string[];
  failed: LocalDeleteFailure[];
}

export interface LocalDeleteTarget {
  track: Track;
  path: string;
}

export function isHttpUrl(path: string): boolean {
  return /^https?:\/\//i.test(path.trim());
}

/**
 * Mirrors Rust `PlaylistRepository::normalize_track_path` for matching
 * local filesystem paths consistently across OSes and `file://` URIs.
 */
export function normalizeLocalPath(path: string): string {
  const trimmed = path.trim();
  if (!trimmed) return '';
  let cleaned = trimmed;
  if (trimmed.toLowerCase().startsWith('file://')) {
    try {
      const parsed = new URL(trimmed);
      let pathname = decodeURIComponent(parsed.pathname);
      if (/^\/[a-zA-Z]:/.test(pathname)) pathname = pathname.slice(1);
      cleaned = pathname;
    } catch {
      cleaned = trimmed.slice('file://'.length);
    }
  }
  const normalized = cleaned.replace(/\\/g, '/');
  // Preserve exact casing on POSIX paths so distinct files never collide.
  if (/^[a-zA-Z]:\//.test(normalized) || trimmed.includes('\\')) {
    return normalized.toLowerCase();
  }
  return normalized;
}

function downloadKeyOf(title: string, artist: string): string {
  return `${artist.toLowerCase().trim()}|${title.toLowerCase().trim()}`;
}

/**
 * Returns the on-disk file path for a local or downloaded track, or `null`
 * for streaming-only tracks.
 */
export function resolveTrackLocalPath(
  track: Pick<Track, 'id' | 'title' | 'artist' | 'localPath'>,
  downloads: ReadonlyArray<Pick<DownloadItem, 'trackId' | 'key' | 'status' | 'localPath'>>,
): string | null {
  const direct = track.localPath?.trim();
  if (direct && !isHttpUrl(direct)) {
    return direct;
  }
  const key = downloadKeyOf(track.title, track.artist);
  for (const dl of downloads) {
    if (dl.status !== 'completed') continue;
    const dlPath = dl.localPath?.trim();
    if (!dlPath || isHttpUrl(dlPath)) continue;
    if (dl.trackId === track.id || (dl.key && dl.key === key)) {
      return dlPath;
    }
  }
  return null;
}

/**
 * Extracts unique deletable local file targets from a selection of tracks,
 * counting any streaming-only tracks that will be skipped.
 */
export function extractDeletableLocalTargets(
  tracks: ReadonlyArray<Track>,
  downloads: ReadonlyArray<Pick<DownloadItem, 'trackId' | 'key' | 'status' | 'localPath'>>,
): { targets: LocalDeleteTarget[]; skippedCount: number } {
  const seen = new Set<string>();
  const targets: LocalDeleteTarget[] = [];
  let skippedCount = 0;

  for (const track of tracks) {
    const path = resolveTrackLocalPath(track, downloads);
    if (!path) {
      skippedCount += 1;
      continue;
    }
    const norm = normalizeLocalPath(path);
    if (!norm || seen.has(norm)) continue;
    seen.add(norm);
    targets.push({ track, path });
  }

  return { targets, skippedCount };
}

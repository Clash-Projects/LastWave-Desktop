import type { Track } from '$src/state/types';

export type PlaylistLinkSource = 'youtube' | 'spotify' | 'appleMusic';
export type PlaylistSortBy = 'custom' | 'title' | 'artist' | 'duration';

export interface PlaylistFileRow {
  title: string;
  artist: string;
  album?: string | null;
  videoId?: string | null;
}

export interface PlaylistImportStoredTrack {
  name: string;
  artist: string;
  artworkUrl: string;
  videoId: string;
  album: string;
  durationSeconds: number;
  playbackUrl: string;
  addedAtMillis: number;
}

export interface PlaylistImportPreview {
  title: string;
  totalRows: number;
  matchedTracks: PlaylistImportStoredTrack[];
}

/**
 * Mirrors backend `detect_playlist_link` for instant provider feedback before
 * invoking Tauri IPC (and when running UI previews in a standalone browser).
 */
export function detectPlaylistLinkSource(raw: string): PlaylistLinkSource | null {
  const value = raw.trim().toLowerCase();
  if (!value) return null;
  if (
    value.includes('spotify.com')
    || value.includes('spotify.link')
    || value.startsWith('spotify:')
  ) {
    return 'spotify';
  }
  if (value.includes('music.apple.com')) {
    return 'appleMusic';
  }
  if (
    value.includes('list=')
    || value.includes('playlist/')
    || value.includes('youtu.be')
    || value.includes('youtube.com')
    || value.includes('music.youtube.com')
  ) {
    return 'youtube';
  }
  return null;
}

export function playlistLinkSourceLabel(source: PlaylistLinkSource | null): string {
  switch (source) {
    case 'youtube':
      return 'YouTube';
    case 'spotify':
      return 'Spotify';
    case 'appleMusic':
      return 'Apple Music';
    default:
      return 'Playlist link';
  }
}

/**
 * YouTube `list=RD...` URLs represent dynamic mixes/radio rather than fixed playlists.
 */
export function isMixOrRadioPlaylistUrl(raw: string): boolean {
  const match = /[?&#]list=([^&#\s]+)/i.exec(raw.trim());
  if (!match) return false;
  return match[1].toUpperCase().startsWith('RD');
}

export function toSafePlaylistFilename(title: string, ext: 'm3u' | 'csv'): string {
  const cleaned = title.replace(/[\\/:*?"<>|]/g, '_').trim();
  const base = cleaned || 'playlist';
  return `${base}.${ext}`;
}

export type PlaylistExportFormat = 'm3u' | 'csv';

type SavePickerWindow = Window & {
  showSaveFilePicker?: (options: {
    id: string;
    startIn: 'music';
    suggestedName: string;
    types: { description: string; accept: Record<string, string[]> }[];
  }) => Promise<FileSystemFileHandle>;
};

export async function savePlaylistFile(
  title: string,
  format: PlaylistExportFormat,
  getContent: () => Promise<string>,
): Promise<{ name: string; saved: boolean } | null> {
  const name = toSafePlaylistFilename(title, format);
  const mime = format === 'csv' ? 'text/csv' : 'audio/x-mpegurl';
  const picker = window as SavePickerWindow;
  if (typeof picker.showSaveFilePicker === 'function') {
    let file: FileSystemFileHandle;
    try {
      // Ask during the click, before waiting for IPC. Both formats remember the same directory.
      file = await picker.showSaveFilePicker({
        id: 'lastwave-playlists',
        startIn: 'music',
        suggestedName: name,
        types: [{
          description: format === 'csv' ? 'CSV spreadsheet' : 'M3U playlist',
          accept: { [mime]: ['.' + format] },
        }],
      });
    } catch (err) {
      if (err instanceof DOMException && err.name === 'AbortError') return null;
      throw err;
    }
    const content = await getContent();
    const stream = await file.createWritable();
    try {
      await stream.write(content);
      await stream.close();
    } catch (err) {
      await stream.abort().catch(() => {});
      throw err;
    }
    return { name: file.name, saved: true };
  }

  const blob = new Blob([await getContent()], { type: mime + ';charset=utf-8' });
  const url = URL.createObjectURL(blob);
  try {
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = name;
    anchor.click();
  } finally {
    URL.revokeObjectURL(url);
  }
  return { name, saved: false };
}

export function toPlaylistFileRows(tracks: readonly Track[]): PlaylistFileRow[] {
  return tracks.map((track) => ({
    title: track.title,
    artist: track.artist,
    album: track.album || null,
    videoId: track.videoId || null,
  }));
}

function escapeCsvCell(value: string): string {
  if (/[",\r\n]/.test(value)) {
    return `"${value.replace(/"/g, '""')}"`;
  }
  return value;
}

/**
 * Non-Tauri fallback M3U formatter; Tauri desktop delegates to `playlist_export_m3u`.
 */
export function formatM3uFallback(title: string, rows: readonly PlaylistFileRow[]): string {
  const lines = ['#EXTM3U'];
  const cleanTitle = title.trim();
  if (cleanTitle) lines.push(`#PLAYLIST:${cleanTitle}`);
  for (const row of rows) {
    const label = row.artist ? `${row.artist} - ${row.title}` : row.title;
    lines.push(`#EXTINF:-1,${label}`);
    lines.push(row.videoId ? `https://music.youtube.com/watch?v=${row.videoId}` : label);
  }
  return `${lines.join('\n')}\n`;
}

/**
 * Non-Tauri fallback CSV formatter; Tauri desktop delegates to `playlist_export_csv`.
 */
export function formatCsvFallback(rows: readonly PlaylistFileRow[]): string {
  const lines = ['Title,Artist,Album,Video ID'];
  for (const row of rows) {
    lines.push(
      [row.title, row.artist, row.album ?? '', row.videoId ?? '']
        .map(escapeCsvCell)
        .join(','),
    );
  }
  return `${lines.join('\n')}\n`;
}

export function sortPlaylistTracks(
  tracks: readonly Track[],
  sortBy: PlaylistSortBy,
  ascending = true,
): Track[] {
  if (tracks.length <= 1) return [...tracks];
  const copy = [...tracks];

  if (sortBy === 'title') {
    copy.sort((a, b) =>
      a.title.localeCompare(b.title, undefined, { sensitivity: 'base' })
      || a.artist.localeCompare(b.artist, undefined, { sensitivity: 'base' }),
    );
  } else if (sortBy === 'artist') {
    copy.sort((a, b) =>
      a.artist.localeCompare(b.artist, undefined, { sensitivity: 'base' })
      || a.title.localeCompare(b.title, undefined, { sensitivity: 'base' }),
    );
  } else if (sortBy === 'duration') {
    copy.sort((a, b) =>
      a.durationSec - b.durationSec
      || a.title.localeCompare(b.title, undefined, { sensitivity: 'base' }),
    );
  }

  return ascending ? copy : copy.reverse();
}

export function playlistTransferError(err: unknown, fallback: string): string {
  if (typeof err === 'string' && err.trim()) return err.trim();
  if (err instanceof Error && err.message.trim()) return err.message.trim();
  return fallback;
}

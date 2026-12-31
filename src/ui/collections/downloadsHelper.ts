import type { DownloadItem, Track } from '$src/state/types';

export interface BackendDownloadEntry {
  key?: string;
  title?: string;
  artist?: string;
  status?: string;
  progress?: number;
  badge?: string;
  tagNote?: string;
  filePath?: string | null;
  error?: string | null;
  artworkUrl?: string;
  playlistFolder?: string | null;
  // Legacy optional fields kept for compatibility
  videoId?: string;
  trackKey?: string;
  sizeBytes?: number;
  localPath?: string;
}

/**
 * Exact mirror of Rust `DownloadManager::key_of(title, artist)`.
 */
export function downloadEntryKey(title: string, artist: string): string {
  return `${artist.toLowerCase().trim()}|${title.toLowerCase().trim()}`;
}

export function mapDownloadStatus(rawStatus?: string): DownloadItem['status'] {
  switch ((rawStatus ?? '').toLowerCase()) {
    case 'done':
    case 'completed':
      return 'completed';
    case 'downloading':
      return 'downloading';
    case 'error':
    case 'failed':
      return 'failed';
    default:
      return 'queued';
  }
}

export function mapBackendDownloadEntry(d: BackendDownloadEntry): DownloadItem {
  const key = d.key || d.trackKey || (d.title || d.artist ? downloadEntryKey(d.title ?? '', d.artist ?? '') : '');
  const trackId = d.videoId || key;
  const status = mapDownloadStatus(d.status);
  const progress = typeof d.progress === 'number' && Number.isFinite(d.progress)
    ? Math.max(0, Math.min(1, d.progress))
    : status === 'completed' ? 1 : 0;

  return {
    trackId,
    key: key || undefined,
    title: d.title || undefined,
    artist: d.artist || undefined,
    artworkUrl: d.artworkUrl || undefined,
    error: d.error || undefined,
    status,
    progress,
    sizeMb: typeof d.sizeBytes === 'number' ? d.sizeBytes / (1024 * 1024) : 0,
    format: d.badge || 'FLAC / OPUS',
    localPath: d.filePath || d.localPath || '',
    playlistFolder: d.playlistFolder || undefined,
  };
}

export function isActiveDownload(item: Pick<DownloadItem, 'status'>): boolean {
  return item.status === 'queued' || item.status === 'downloading';
}

export function downloadStatusLabel(item: Pick<DownloadItem, 'status' | 'progress' | 'error'>): string {
  if (item.status === 'downloading') {
    return `Downloading · ${Math.round(Math.max(0, Math.min(1, item.progress)) * 100)}%`;
  }
  if (item.status === 'queued') return 'Queued…';
  if (item.status === 'failed') return item.error?.trim() || 'Download failed';
  return 'Offline';
}

export function downloadFallbackTrack(item: DownloadItem): Track {
  const title = item.title || 'Unknown Title';
  const artist = item.artist || 'Unknown Artist';
  return {
    id: item.trackId,
    videoId: '',
    title,
    artist,
    artists: [artist],
    album: '',
    durationSec: 0,
    artworkUrl: item.artworkUrl || '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'FLAC',
    bitrateKbps: 256,
    isLocal: Boolean(item.localPath),
    localPath: item.localPath || undefined,
    isDownloaded: item.status === 'completed',
  };
}

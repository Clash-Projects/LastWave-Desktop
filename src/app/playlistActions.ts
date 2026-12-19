import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import type { Track } from '$src/state/types';

export interface PlaylistDownloadResult {
  queued: number;
  skipped: number;
  folder?: string;
}

/** Folder name sent for an opted-in playlist download, or undefined for the current layout. */
export function playlistDownloadFolder(playlistName: string, createFolder: boolean): string | undefined {
  if (!createFolder) return undefined;
  return playlistName.trim() || 'Playlist';
}

/**
 * Queues every track of a playlist offline. When `createFolder` is true the
 * backend puts the tracks directly in a folder named after the playlist;
 * otherwise tracks use the configured download layout exactly as before.
 */
export function enqueuePlaylistDownload(
  playlistName: string,
  tracks: readonly Track[],
  createFolder: boolean,
): PlaylistDownloadResult {
  const label = playlistName.trim() || 'Playlist';
  const folder = playlistDownloadFolder(playlistName, createFolder);
  let queued = 0;
  for (const track of tracks) {
    if (libraryStore.enqueueDownload(track, folder)) queued += 1;
  }
  const skipped = tracks.length - queued;
  const result: PlaylistDownloadResult = { queued, skipped, folder };
  if (tracks.length === 0) return result;

  if (queued > 0) {
    featuresStore.showToast({
      title: `Queued ${queued} ${queued === 1 ? 'track' : 'tracks'} for offline playback`,
      subtitle: folder ? `${label}. Stored in folder "${folder}"` : label,
      severity: 'success',
    });
  } else {
    featuresStore.showToast({
      title: 'Already saved offline',
      subtitle: skipped === 1 ? `${label}. 1 track is already downloaded` : `${label}. All ${skipped} tracks are already downloaded`,
      severity: 'info',
    });
  }
  return result;
}

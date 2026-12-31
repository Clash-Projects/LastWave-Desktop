import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import { playerStore } from '$src/state/player.svelte';
import type { Track } from '$src/state/types';
import { isActiveDownload } from '$src/ui/collections/downloadsHelper';

export function playTrackNow(track: Track, list?: Track[]) {
  playerStore.playTrack(track, list);
}

export function playTrackRadio(track: Track, sourceLabel = 'Radio') {
  playerStore.playRadio(track, sourceLabel);
}

export function playTrackNext(track: Track) {
  playerStore.playNext(track);
  featuresStore.showToast({ title: 'Playing next', subtitle: track.title, severity: 'info' });
}

export function enqueueTrack(track: Track) {
  playerStore.addToQueue(track);
  featuresStore.showToast({ title: 'Added to queue', subtitle: track.title, severity: 'info' });
}

export function toggleTrackLike(track: Track) {
  const wasLiked = libraryStore.isLiked(track.id, track);
  libraryStore.toggleLike(track.id, track);
  featuresStore.showToast({
    title: wasLiked ? 'Removed from Liked Songs' : 'Added to Liked Songs',
    subtitle: track.title,
    severity: wasLiked ? 'info' : 'success',
  });
}

export async function downloadTrack(track: Track) {
  let existing = libraryStore.downloadForTrack(track);
  // The Downloads page stops polling while the user is browsing a playlist.
  if (existing && isActiveDownload(existing)) {
    if (!await libraryStore.refreshDownloads(existing)) {
      featuresStore.showToast({ title: "Couldn't confirm download status", subtitle: track.title, severity: 'warning' });
      return;
    }
    existing = libraryStore.downloadForTrack(track);
  }
  const queued = libraryStore.enqueueDownload(track, existing?.playlistFolder);
  featuresStore.showToast({
    title: queued ? 'Queued for offline playback'
      : existing?.status === 'completed' ? 'Already downloaded' : 'Download already in progress',
    subtitle: existing?.localPath || track.title,
    severity: queued ? 'success' : 'info',
  });
}

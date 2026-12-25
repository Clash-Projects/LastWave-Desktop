import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import { createRadioFetchDeps, playerStore } from '$src/state/player.svelte';
import type { Track } from '$src/state/types';
import { startSongRadio } from './songRadio';

export function playTrackNow(track: Track, list?: Track[]) {
  playerStore.playTrack(track, list);
}

export function playTrackRadio(track: Track, sourceLabel = 'Radio') {
  playerStore.playRadio(track, sourceLabel);
}

export function startTrackRadio(track: Track) {
  return startSongRadio(track, {
    ...createRadioFetchDeps(),
    isSameAsCurrent: (candidate) => playerStore.isCurrentTrack(candidate),
    playRadio: (candidate, sourceLabel = 'Radio') => playerStore.playRadio(candidate, sourceLabel),
    beginGeneration: () => playerStore.beginRadioGeneration(),
    isGenerationCurrent: (gen) => playerStore.isRadioGenerationCurrent(gen),
    replaceUpcomingWithRadio: (seedTrack, tracks, seedKey, gen) =>
      playerStore.replaceUpcomingWithRadio(seedTrack, tracks, seedKey, gen),
    showToast: (toast) => featuresStore.showToast(toast),
  });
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

export function downloadTrack(track: Track) {
  libraryStore.enqueueDownload(track);
  featuresStore.showToast({
    title: 'Saved for offline playback',
    subtitle: track.codec ? `${track.title} · ${track.codec}` : track.title,
    severity: 'success',
  });
}

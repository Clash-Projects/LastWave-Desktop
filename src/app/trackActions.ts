import { featuresStore } from '$src/state/features.svelte';
import { libraryStore } from '$src/state/library.svelte';
import { playerStore } from '$src/state/player.svelte';
import type { Track } from '$src/state/types';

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

export function toggleTracksLike(tracks: ReadonlyArray<Track>) {
  if (tracks.length === 0) return;
  if (tracks.length === 1) {
    toggleTrackLike(tracks[0]);
    return;
  }
  const allLiked = tracks.every((t) => libraryStore.isLiked(t.id, t));
  let changed = 0;
  for (const track of tracks) {
    const liked = libraryStore.isLiked(track.id, track);
    if (allLiked && liked) {
      libraryStore.toggleLike(track.id, track);
      changed += 1;
    } else if (!allLiked && !liked) {
      libraryStore.toggleLike(track.id, track);
      changed += 1;
    }
  }
  if (changed === 0) return;
  featuresStore.showToast({
    title: allLiked
      ? `Removed ${changed} ${changed === 1 ? 'track' : 'tracks'} from Liked Songs`
      : `Added ${changed} ${changed === 1 ? 'track' : 'tracks'} to Liked Songs`,
    severity: allLiked ? 'info' : 'success',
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

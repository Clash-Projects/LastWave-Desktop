import { ipcInvoke } from '$src/lib/ipc';
import { playCountText, rememberSongFacts } from './songFacts';
import type { Track } from './types';

interface BackendSongMoments {
  bestPartSec: number | null;
  durationSec: number;
  viewCount: number;
}

const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });

/** The most replayed part and play count of the song that is playing. */
class SongMoments {
  private videoId = '';
  bestPartSec = $state<number | null>(null);
  plays = $state('');

  async load(track: Track | null) {
    const videoId = track && !track.isPodcast ? track.videoId : '';
    if (videoId === this.videoId) return;
    this.videoId = videoId;
    this.bestPartSec = null;
    this.plays = track ? playCountText(track) : '';
    if (!track || !videoId) return;
    const found = await ipcInvoke<BackendSongMoments>('yt_song_moments', { videoId });
    if (!found || this.videoId !== videoId) return;
    // Another edit of the song has its best part somewhere else.
    if (track.durationSec <= 0 || Math.abs(found.durationSec - track.durationSec) < 5) {
      this.bestPartSec = found.bestPartSec;
    }
    if (!this.plays && found.viewCount > 0) {
      this.plays = `${compact.format(found.viewCount)} plays`;
      rememberSongFacts(videoId, false, this.plays);
    }
  }
}

export const songMoments = new SongMoments();

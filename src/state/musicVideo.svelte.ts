import { setBoundedMap } from '$src/lib/boundedCache';
import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { settingsStore } from './settings.svelte';
import type { Track } from './types';
import {
  formatVideoQualityLabel,
  pickVideoStreamForQuality,
  type MusicVideoStreamOption,
} from './videoQuality';

interface CacheEntry {
  streams: MusicVideoStreamOption[];
  at: number;
}

const MAX_CACHE_ENTRIES = 64;
const HIT_TTL_MS = 2 * 60 * 60 * 1000;
const MISS_TTL_MS = 5 * 60 * 1000;

class MusicVideoStore {
  trackId = $state<string | null>(null);
  streams = $state<MusicVideoStreamOption[]>([]);
  loading = $state(false);
  resolved = $state(false);
  /** `null` follows `settingsStore.videoQuality`; number overrides for this track. */
  selectedHeight = $state<number | null>(null);
  userHidden = $state(false);
  failedUrls = $state<string[]>([]);
  playingUrl = $state('');
  videoDimensions = $state<{ width: number; height: number } | null>(null);

  private cache = new Map<string, CacheEntry>();
  private resolveSeq = 0;

  hasVideo = $derived(this.streams.length > 0);
  enabled = $derived(settingsStore.musicVideoEnabled && !this.userHidden);

  targetHeight = $derived(this.selectedHeight ?? settingsStore.videoQuality);

  activeStream = $derived.by<MusicVideoStreamOption | null>(() => {
    if (!this.enabled || this.streams.length === 0) return null;
    const failed = this.failedUrls.length > 0 ? new Set(this.failedUrls) : undefined;
    return pickVideoStreamForQuality(this.streams, this.targetHeight, failed);
  });

  /** True only once a matching music video is found AND actively rendering frames. */
  isVideoVisible = $derived(
    Boolean(this.activeStream && this.playingUrl && this.playingUrl === this.activeStream.url)
  );

  isLandscape = $derived(
    this.isVideoVisible &&
      Boolean(
        this.videoDimensions &&
          this.videoDimensions.width > 0 &&
          this.videoDimensions.height > 0 &&
          this.videoDimensions.width / this.videoDimensions.height >= 1.25
      )
  );

  aspectRatio = $derived.by<string | null>(() => {
    if (!this.isVideoVisible || !this.videoDimensions) return null;
    const { width, height } = this.videoDimensions;
    if (width <= 0 || height <= 0) return null;
    return `${width} / ${height}`;
  });

  activeQualityLabel = $derived(
    this.activeStream ? formatVideoQualityLabel(this.activeStream.height) : formatVideoQualityLabel(this.targetHeight)
  );

  resolveForTrack(track: Track | null) {
    const nextId = track?.id ?? null;
    const enabled = settingsStore.musicVideoEnabled;

    if (!track || !enabled) {
      this.resolveSeq += 1;
      this.trackId = nextId;
      this.streams = [];
      this.loading = false;
      this.resolved = false;
      this.selectedHeight = null;
      this.failedUrls = [];
      this.playingUrl = '';
      this.videoDimensions = null;
      return;
    }

    const cacheKey = `${track.id}|${track.videoId || ''}`;
    if (this.trackId === nextId && (this.loading || this.resolved)) {
      return;
    }

    this.trackId = nextId;
    this.selectedHeight = null;
    this.failedUrls = [];
    this.playingUrl = '';
    this.videoDimensions = null;
    this.streams = [];
    this.resolved = false;

    const cached = this.cache.get(cacheKey);
    if (cached) {
      const ttl = cached.streams.length > 0 ? HIT_TTL_MS : MISS_TTL_MS;
      if (Date.now() - cached.at < ttl) {
        this.streams = cached.streams;
        this.loading = false;
        this.resolved = true;
        return;
      }
      this.cache.delete(cacheKey);
    }

    if (!isTauriRuntime()) {
      this.loading = false;
      this.resolved = true;
      return;
    }

    const seq = ++this.resolveSeq;
    this.loading = true;

    void ipcInvoke<MusicVideoStreamOption[]>('yt_resolve_music_video', {
      videoId: track.videoId || '',
      title: track.title || null,
      artist: track.artist || null,
      durationSec: track.durationSec > 0 ? Math.round(track.durationSec) : null,
    })
      .then((res) => {
        if (seq !== this.resolveSeq || this.trackId !== nextId) return;
        const list = Array.isArray(res) ? res.filter((s) => Boolean(s?.url)) : [];
        setBoundedMap(this.cache, cacheKey, { streams: list, at: Date.now() }, MAX_CACHE_ENTRIES);
        this.streams = list;
        this.loading = false;
        this.resolved = true;
      })
      .catch(() => {
        if (seq !== this.resolveSeq || this.trackId !== nextId) return;
        this.streams = [];
        this.loading = false;
        this.resolved = true;
      });
  }

  selectQuality(height: number | null) {
    this.selectedHeight = height;
    this.userHidden = false;
    this.failedUrls = [];
  }

  toggleVideo() {
    if (!settingsStore.musicVideoEnabled) {
      settingsStore.musicVideoEnabled = true;
      settingsStore.saveBoolPref('lw_music_video_enabled', true);
      this.userHidden = false;
      return;
    }
    this.userHidden = !this.userHidden;
    if (this.userHidden) {
      this.playingUrl = '';
      this.videoDimensions = null;
    }
  }

  markPlaying(url: string, width = 0, height = 0) {
    if (this.activeStream?.url !== url) return;
    this.playingUrl = url;
    if (width > 0 && height > 0) {
      this.videoDimensions = { width, height };
    }
  }

  markDimensions(url: string, width: number, height: number) {
    if (this.activeStream?.url !== url) return;
    if (width > 0 && height > 0) {
      this.videoDimensions = { width, height };
    }
  }

  markFailed(url: string) {
    if (!url || this.failedUrls.includes(url)) return;
    this.failedUrls = [...this.failedUrls, url];
    if (this.playingUrl === url) {
      this.playingUrl = '';
    }
  }

  clearPlaybackVisual() {
    this.playingUrl = '';
    this.videoDimensions = null;
  }

  reset() {
    this.resolveSeq += 1;
    this.trackId = null;
    this.streams = [];
    this.loading = false;
    this.resolved = false;
    this.selectedHeight = null;
    this.userHidden = false;
    this.failedUrls = [];
    this.playingUrl = '';
    this.videoDimensions = null;
  }
}

export const musicVideoStore = new MusicVideoStore();

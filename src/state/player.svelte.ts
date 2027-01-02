import { untrack } from 'svelte';
import { ipcInvoke, ipcInvokeOrThrow, ipcListen, isTauriRuntime } from '$src/lib/ipc';
import {
  isSameTrack,
  mapRadioSpotifyTrack,
  mapRadioYtTrack,
  refillSongRadio,
  shouldRefillRadio,
  trackRadioSeedKey,
  type RadioFetchDeps,
  type RawSpotifyRadioTrack,
  type RawYtRadioTrack,
} from '$src/app/songRadio';
import { settingsStore } from './settings.svelte';
import type { RepeatMode, Track } from './types';
import { renderGovernor } from '$src/app/renderGovernor.svelte';
import { splitArtistNames } from '$src/lib/artistNames';
import { isExplicit } from './songFacts';
import { upcomingIndices } from './upNext';

interface BackendPlayableTrack {
  title: string;
  artist: string;
  album: string;
  artworkUrl: string;
  videoId: string;
  playbackUrl: string;
  playbackMimeType: string;
  durationMs: number;
  isPodcast?: boolean;
  isExplicit?: boolean;
}

interface BackendPlayerSnapshot {
  current?: BackendPlayableTrack | null;
  queue?: BackendPlayableTrack[];
  currentIndex?: number;
  shuffleOrder?: number[];
  isPlaying?: boolean;
  isBuffering?: boolean;
  positionMs?: number;
  durationMs?: number;
  volume?: number;
  shuffleEnabled?: boolean;
  repeatMode?: RepeatMode;
  speed?: number;
  pitch?: number;
  sleepMinutes?: number | null;
  sourceLabel?: string;
  error?: string | null;
  /** Live ticks: what is actually playing. */
  quality?: BackendStreamQuality | null;
  /** Full `player_snapshot`: the resolved stream (same data, different field names). */
  stream?: {
    audioCodec?: string;
    bitrateKbps?: number;
    isLossless?: boolean;
    bitDepth?: number;
    samplingRateKhz?: number;
  } | null;
}

interface BackendStreamQuality {
  codec?: string;
  bitrateKbps?: number;
  isLossless?: boolean;
  bitDepth?: number;
  sampleRateKhz?: number;
}

/** Overwrite the placeholder quality fields with what the backend says is playing. */
function applyStreamQuality(track: Track, q: BackendStreamQuality) {
  const codec = (q.codec || '').trim().toUpperCase() || track.codec;
  const lossless = Boolean(q.isLossless);
  const reportedHz = Math.round((q.sampleRateKhz || 0) * 1000);
  // Lossy YouTube streams carry no real rate/depth: Opus always decodes at 48 kHz, AAC here is 44.1 kHz.
  const sampleRateHz = lossless
    ? reportedHz
    : codec.includes('OPUS')
      ? 48000
      : codec.includes('AAC') || codec.includes('MP4A')
        ? 44100
        : reportedHz;
  const bitDepth = lossless ? Math.max(0, q.bitDepth || 0) : 0;
  const bitrateKbps = Math.max(0, q.bitrateKbps || 0);
  const qualityTier: Track['qualityTier'] = codec.includes('ATMOS') || codec.includes('EC-3')
    ? 'atmos'
    : !lossless
      ? 'high'
      : sampleRateHz > 96000
        ? 'hiRes192'
        : bitDepth >= 24 || sampleRateHz > 48000
          ? 'hiRes96'
          : 'cdFlac';
  // Ticks arrive ~5x/s: only write what changed so nothing re-renders needlessly.
  if (track.codec !== codec) track.codec = codec;
  if (track.sampleRateHz !== sampleRateHz) track.sampleRateHz = sampleRateHz;
  if (track.bitDepth !== bitDepth) track.bitDepth = bitDepth;
  if (track.bitrateKbps !== bitrateKbps) track.bitrateKbps = bitrateKbps;
  if (track.qualityTier !== qualityTier) track.qualityTier = qualityTier;
}

export function toPlayableTrack(track: Track): BackendPlayableTrack {
  return {
    title: track.title,
    artist: track.artist,
    album: track.album,
    artworkUrl: track.artworkUrl,
    videoId: track.videoId,
    // A local or downloaded file plays from disk (backend local_stream); without the path the
    // backend only had title/artist and streamed a matching song from the internet instead.
    playbackUrl: track.localPath ?? '',
    playbackMimeType: '',
    durationMs: Math.round(track.durationSec * 1000),
    ...(track.isPodcast ? { isPodcast: true } : {}),
    ...(isExplicit(track) ? { isExplicit: true } : {}),
  };
}

function fromPlayableTrack(item: BackendPlayableTrack, fallbackIdx: number): Track {
  const id = item.videoId || item.playbackUrl || `track-${fallbackIdx}`;
  return {
    id,
    videoId: item.videoId,
    title: item.title || 'Unknown Title',
    artist: item.artist || 'Unknown Artist',
    artists: item.artist ? splitArtistNames(item.artist) : ['Unknown Artist'],
    album: item.album || '',
    durationSec: Math.max(0, Math.round((item.durationMs || 0) / 1000)),
    artworkUrl: item.artworkUrl || '',
    accentColor: '#7c9bff',
    // Unknown until the backend reports the resolved stream (applyStreamQuality); fake
    // OPUS/16-bit/256 kbps values used to show in plugins and on tracks restored while paused.
    qualityTier: 'high',
    sampleRateHz: 0,
    bitDepth: 0,
    codec: '',
    bitrateKbps: 0,
    isLocal: Boolean(item.playbackUrl),
    localPath: item.playbackUrl || undefined,
    ...(item.isPodcast ? { isPodcast: true } : {}),
    ...(item.isExplicit ? { isExplicit: true } : {}),
  };
}

export type PlayerEventType = 'trackChange' | 'playState' | 'progress' | 'queueUpdate';
type Listener<T = unknown> = (payload: T) => void;

class PlayerStore {
  queue = $state<Track[]>([]);
  currentIndex = $state(0);
  isPlaying = $state(false);
  isBuffering = $state(false);
  positionSec = $state(0);
  seekRevision = $state(0);
  backendDurationSec = $state(0);
  seeking = $state(false);
  lastError = $state<string | null>(null);
  volume = $state(0.82);
  muted = $state(false);
  shuffle = $state(false);
  /** The backend's shuffled play order (queue indices). */
  private shuffleOrder = $state.raw<number[]>([]);
  repeat = $state<RepeatMode>('off');
  speed = $state(1.0);
  pitch = $state(1.0);
  crossfadeSec = $state(4);
  automixEnabled = $state(true);
  skipSilence = $state(false);
  sleepTimerMin = $state<number | null>(null);
  private preMuteVolume = 0.82;
  private snapAnchorMs = 0;
  private snapAnchorTime = 0;
  private listeners = new Map<PlayerEventType, Set<Listener>>();
  private frontendRadioActive = false;
  private backendRadioActive = false;
  private radioSeedKeys = new Set<string>();
  private radioGeneration = 0;
  private radioRefillInFlight = false;

  currentTrack = $derived<Track | null>(this.queue[this.currentIndex] ?? null);
  /** Songs after the current one, in the order they will play (shuffled when shuffle is on). */
  upcoming = $derived(
    upcomingIndices(this.queue.length, this.currentIndex, this.shuffle ? this.shuffleOrder : null)
      .map((queueIndex) => ({ queueIndex, track: this.queue[queueIndex] }))
  );
  nextTrack = $derived<Track | null>(this.upcoming[0]?.track ?? null);
  durationSec = $derived(
    this.backendDurationSec > 0 ? this.backendDurationSec : (this.currentTrack?.durationSec ?? 0)
  );
  progress = $derived(this.durationSec > 0 ? Math.min(1, this.positionSec / this.durationSec) : 0);

  hydrateFromPrefs(all: Record<string, unknown> | null) {
    if (!all) return;
    if (typeof all.crossfadeEnabled === 'boolean') {
      if (!all.crossfadeEnabled) {
        this.crossfadeSec = 0;
      } else if (typeof all.crossfadeSeconds === 'number') {
        this.crossfadeSec = all.crossfadeSeconds;
      }
    }
    if (typeof all.autoMixEnabled === 'boolean') {
      this.automixEnabled = all.autoMixEnabled;
    }
  }

  async connectBackend(): Promise<() => void> {
    if (!isTauriRuntime()) return () => {};
    let syncSmoothTimer: (() => void) | undefined;
    const applySnap = (snap: BackendPlayerSnapshot | null) => {
      if (!snap) return;
      // Plugin events must also fire for changes the backend makes on its own (a song ending,
      // media keys, the OS media flyout), not only for actions taken in the UI. Compare before/after
      // so UI actions that already emitted optimistically don't fire twice.
      const prevTrackId = this.currentTrack?.id ?? null;
      const prevPlaying = this.isPlaying;
      const prevIndex = this.currentIndex;
      let queueChanged = false;
      if (Array.isArray(snap.queue)) {
        const incoming = snap.queue.map(fromPlayableTrack);
        const sameQueue =
          incoming.length === this.queue.length &&
          incoming.every((t, i) => t.id === this.queue[i]?.id);
        if (!sameQueue) {
          this.queue = incoming;
          queueChanged = true;
        }
      }
      const incomingCurrent =
        Array.isArray(snap.queue) && typeof snap.currentIndex === 'number'
          ? snap.queue[snap.currentIndex]
          : snap.current;
      const incomingId = incomingCurrent?.videoId || incomingCurrent?.playbackUrl || '';
      const sameTrack = !incomingId || incomingId === this.currentTrack?.id;
      const wasContinuous =
        sameTrack &&
        Boolean(snap.isPlaying) &&
        this.isPlaying &&
        !snap.isBuffering &&
        !this.isBuffering &&
        !this.seeking &&
        this.snapAnchorTime > 0;

      if (typeof snap.isPlaying === 'boolean') this.isPlaying = snap.isPlaying;
      if (typeof snap.isBuffering === 'boolean') this.isBuffering = snap.isBuffering;
      if (typeof snap.durationMs === 'number' && snap.durationMs > 0) {
        this.backendDurationSec = snap.durationMs / 1000;
      }
      if (typeof snap.positionMs === 'number') {
        const now = performance.now();
        const predictedMs =
          this.snapAnchorMs + (now - this.snapAnchorTime) * (snap.speed && snap.speed > 0 ? snap.speed : this.speed);
        // Ignore routine <=220ms snapshot/poll lag during continuous playback so seekbar & lyrics never step backward.
        if (!wasContinuous || Math.abs(snap.positionMs - predictedMs) > 220) {
          this.snapAnchorMs = snap.positionMs;
          this.snapAnchorTime = now;
          if (!this.seeking) {
            this.positionSec = snap.positionMs / 1000;
          }
        }
      }
      // While the user is dragging, a snapshot carries an older volume and would
      // pull the slider back; the local value wins until the last write lands.
      if (typeof snap.volume === 'number' && Date.now() - this.volumeTouchedAt > 600) {
        this.volume = Math.max(0, Math.min(1, snap.volume));
        this.muted = this.volume === 0;
      }
      if (typeof snap.shuffleEnabled === 'boolean') this.shuffle = snap.shuffleEnabled;
      if (Array.isArray(snap.shuffleOrder)) this.shuffleOrder = snap.shuffleOrder;
      if (typeof snap.speed === 'number' && snap.speed > 0) this.speed = snap.speed;
      if (typeof snap.pitch === 'number' && snap.pitch > 0) this.pitch = snap.pitch;
      if (snap.sleepMinutes !== undefined) this.sleepTimerMin = snap.sleepMinutes;
      if (
        typeof snap.currentIndex === 'number' &&
        snap.currentIndex >= 0 &&
        snap.currentIndex < this.queue.length
      ) {
        this.currentIndex = snap.currentIndex;
      }
      if (snap.repeatMode === 'off' || snap.repeatMode === 'all' || snap.repeatMode === 'one') {
        this.repeat = snap.repeatMode;
      }
      if (typeof snap.sourceLabel === 'string') {
        this.backendRadioActive = snap.sourceLabel === 'Radio';
        if (this.backendRadioActive) this.frontendRadioActive = false;
      }
      const quality: BackendStreamQuality | null | undefined =
        snap.quality ??
        (snap.stream
          ? {
              codec: snap.stream.audioCodec,
              bitrateKbps: snap.stream.bitrateKbps,
              isLossless: snap.stream.isLossless,
              bitDepth: snap.stream.bitDepth,
              sampleRateKhz: snap.stream.samplingRateKhz,
            }
          : undefined);
      if (quality && this.currentTrack) applyStreamQuality(this.currentTrack, quality);
      if (snap.error !== undefined) {
        this.lastError = snap.error || null;
      }

      if (queueChanged) this.emit('queueUpdate', this.queue);
      if ((this.currentTrack?.id ?? null) !== prevTrackId) this.emit('trackChange', this.currentTrack);
      if (this.isPlaying !== prevPlaying) this.emit('playState', { isPlaying: this.isPlaying });
      if (typeof snap.positionMs === 'number') {
        this.emit('progress', { positionSec: this.positionSec, durationSec: this.durationSec });
      }
      if (
        queueChanged ||
        (this.currentTrack?.id ?? null) !== prevTrackId ||
        this.currentIndex !== prevIndex
      ) {
        this.maybeRefillFrontendRadio();
      }
      syncSmoothTimer?.();
    };

    const unlisten = await ipcListen<BackendPlayerSnapshot>('player:snapshot', applySnap);
    let initial = await ipcInvoke<BackendPlayerSnapshot>('player_snapshot');
    if (!initial?.current && (!initial?.queue || initial.queue.length === 0)) {
      await ipcInvoke('player_restore_session');
      initial = await ipcInvoke<BackendPlayerSnapshot>('player_snapshot');
    }
    applySnap(initial);

    let lastUnfocusedSync = 0;
    const syncInterpolatedPosition = () => {
      if (!this.isPlaying || this.isBuffering || this.seeking || this.snapAnchorTime === 0) return;
      // Unfocused: the seek bar is glanced at, not watched; 1 Hz instead of 10 Hz.
      if (!renderGovernor.focused) {
        const now = performance.now();
        if (now - lastUnfocusedSync < 1000) return;
        lastUnfocusedSync = now;
      }
      const elapsedSec = ((performance.now() - this.snapAnchorTime) / 1000) * this.speed;
      const next = this.snapAnchorMs / 1000 + elapsedSec;
      this.positionSec = this.durationSec > 0 ? Math.min(this.durationSec, next) : next;
    };

    // Smoothly interpolate the seekbar between 200ms backend ticks only while playing & visible.
    let smoothTimer: ReturnType<typeof setInterval> | null = null;
    const updateSmoothTimer = () => {
      const hidden = typeof document !== 'undefined' && document.hidden;
      const shouldRun = this.isPlaying && !this.isBuffering && !hidden;
      if (shouldRun && !smoothTimer) {
        smoothTimer = setInterval(syncInterpolatedPosition, 100);
      } else if (!shouldRun && smoothTimer) {
        clearInterval(smoothTimer);
        smoothTimer = null;
      }
    };
    syncSmoothTimer = updateSmoothTimer;
    updateSmoothTimer();

    const onVisibilityChange = () => {
      updateSmoothTimer();
      if (typeof document !== 'undefined' && !document.hidden) {
        syncInterpolatedPosition();
      }
    };
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }

    return () => {
      if (smoothTimer) clearInterval(smoothTimer);
      syncSmoothTimer = undefined;
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      unlisten?.();
    };
  }

  on(event: PlayerEventType, fn: Listener): () => void {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(fn);
    return () => set?.delete(fn);
  }

  off(event: PlayerEventType, fn: Listener) {
    this.listeners.get(event)?.delete(fn);
  }

  private emit(event: PlayerEventType, payload: unknown) {
    const set = this.listeners.get(event);
    if (!set) return;
    for (const fn of set) {
      try {
        // Listeners (plugins) read state; untracked so they never subscribe the effect that emitted.
        untrack(() => fn(payload));
      } catch {
        // Isolate subscriber errors.
      }
    }
  }

  private resetPlaybackState(track: Track) {
    this.positionSec = 0;
    this.backendDurationSec = track.durationSec || 0;
    this.snapAnchorMs = 0;
    this.snapAnchorTime = 0;
    this.isPlaying = true;
    this.emit('trackChange', this.currentTrack);
    this.emit('playState', { isPlaying: true });
  }

  private clearFrontendRadio() {
    this.frontendRadioActive = false;
    this.radioSeedKeys.clear();
    this.radioGeneration += 1;
    this.radioRefillInFlight = false;
  }

  isCurrentTrack(track: Track): boolean {
    return isSameTrack(this.currentTrack, track);
  }

  beginRadioGeneration(): number {
    this.radioGeneration += 1;
    this.radioRefillInFlight = false;
    return this.radioGeneration;
  }

  isRadioGenerationCurrent(generation: number): boolean {
    return this.radioGeneration === generation;
  }

  async replaceUpcomingWithRadio(
    seedTrack: Track,
    tracks: Track[],
    seedKey: string,
    expectedGeneration?: number
  ): Promise<boolean> {
    if (tracks.length === 0) return false;
    if (expectedGeneration !== undefined && this.radioGeneration !== expectedGeneration) {
      return false;
    }
    if (!this.isCurrentTrack(seedTrack)) return false;

    this.replaceUpcomingLocally(tracks);
    // If backend endless_radio already owns refills for this playback session, do not run
    // a second frontend refiller alongside it (both would race and append duplicate tracks).
    this.frontendRadioActive = !this.backendRadioActive;
    this.radioSeedKeys = new Set([seedKey]);
    const vid = seedTrack.videoId?.trim();
    if (vid) this.radioSeedKeys.add(vid);
    this.radioRefillInFlight = true;
    this.emit('queueUpdate', this.queue);

    try {
      await ipcInvoke('player_clear_upcoming');
      if (expectedGeneration !== undefined && this.radioGeneration !== expectedGeneration) {
        return false;
      }
      await ipcInvoke('player_add_to_queue_all', { tracks: tracks.map(toPlayableTrack) });
      return true;
    } finally {
      if (expectedGeneration === undefined || this.radioGeneration === expectedGeneration) {
        this.radioRefillInFlight = false;
      }
    }
  }

  private maybeRefillFrontendRadio() {
    if (!this.frontendRadioActive || this.radioRefillInFlight) return;
    const playPosition = this.queue.length - this.upcoming.length - 1;
    if (!shouldRefillRadio(this.queue.length, playPosition)) return;
    const current = this.currentTrack;
    if (!current || current.isPodcast) return;
    if (this.radioSeedKeys.has(trackRadioSeedKey(current))) return;

    const generation = this.radioGeneration;
    this.radioRefillInFlight = true;
    void refillSongRadio(current, this.queue, playPosition, this.radioSeedKeys, {
      ...createRadioFetchDeps(),
      isStillActive: () => this.frontendRadioActive && this.radioGeneration === generation,
      appendTracks: (fresh) => {
        if (!this.frontendRadioActive || this.radioGeneration !== generation) return;
        this.addToQueueAll(fresh);
      },
    }).finally(() => {
      if (this.radioGeneration === generation) {
        this.radioRefillInFlight = false;
      }
    });
  }

  playTrack(track: Track, list?: Track[]) {
    if (list && list.length > 0) {
      this.clearFrontendRadio();
      this.backendRadioActive = false;
      this.queue = [...list];
      const idx = this.queue.findIndex((t) => t.id === track.id);
      this.currentIndex = idx >= 0 ? idx : 0;
      this.emit('queueUpdate', this.queue);
      void ipcInvoke('player_play_queue', {
        tracks: this.queue.map(toPlayableTrack),
        startIndex: this.currentIndex
      });
    } else {
      const idx = this.queue.findIndex((t) => t.id === track.id);
      if (idx < 0) {
        // A lone song gets a radio queue so Next/Up next work (player_play alone wipes the queue to 1 track).
        this.playRadio(track);
        return;
      }
      // Already queued: jump to it and keep the queue intact.
      this.currentIndex = idx;
      void ipcInvoke('player_seek_to_queue_item', { index: idx });
      this.maybeRefillFrontendRadio();
    }
    this.resetPlaybackState(track);
  }

  playRadio(track: Track, sourceLabel = 'Radio') {
    this.clearFrontendRadio();
    this.backendRadioActive = true;
    this.queue = [track];
    this.currentIndex = 0;
    this.emit('queueUpdate', this.queue);
    void ipcInvoke('player_play', {
      track: toPlayableTrack(track),
      sourceLabel,
      startRadio: true
    });
    this.resetPlaybackState(track);
  }

  togglePlay() {
    this.isPlaying = !this.isPlaying;
    void ipcInvoke('player_toggle');
    this.emit('playState', { isPlaying: this.isPlaying });
  }

  play() {
    if (this.isPlaying) return;
    this.isPlaying = true;
    void ipcInvoke('player_resume');
    this.emit('playState', { isPlaying: true });
  }

  pause() {
    if (!this.isPlaying) return;
    this.isPlaying = false;
    void ipcInvoke('player_pause');
    this.emit('playState', { isPlaying: false });
  }

  seek(sec: number) {
    const clamped = Math.max(0, Math.min(this.durationSec, sec));
    this.positionSec = clamped;
    this.seekRevision += 1;
    this.snapAnchorMs = Math.round(clamped * 1000);
    this.snapAnchorTime = performance.now();
    void ipcInvoke('player_seek', { positionMs: this.snapAnchorMs });
    this.emit('progress', { positionSec: this.positionSec, durationSec: this.durationSec });
  }

  next() {
    if (this.queue.length === 0) return;
    void ipcInvoke('player_next');
    const next = this.upcoming[0]?.queueIndex;
    if (next !== undefined) {
      this.currentIndex = next;
    } else if (this.repeat === 'all') {
      this.currentIndex = (this.shuffle ? this.shuffleOrder[0] : 0) ?? 0;
    } else {
      this.isPlaying = false;
      this.emit('playState', { isPlaying: false });
      return;
    }
    this.positionSec = 0;
    this.emit('trackChange', this.currentTrack);
    this.maybeRefillFrontendRadio();
  }

  previous() {
    void ipcInvoke('player_previous');
    if (this.positionSec > 3) {
      this.seek(0);
      return;
    }
    if (this.queue.length === 0) return;
    if (this.shuffle && this.shuffleOrder.length) {
      this.currentIndex = this.shuffleOrder[this.shuffleOrder.indexOf(this.currentIndex) - 1] ?? this.currentIndex;
    } else {
      this.currentIndex = this.currentIndex > 0 ? this.currentIndex - 1 : this.queue.length - 1;
    }
    this.positionSec = 0;
    this.emit('trackChange', this.currentTrack);
    this.maybeRefillFrontendRadio();
  }

  private volumeTouchedAt = 0;
  private volumeSendTimer: ReturnType<typeof setTimeout> | null = null;

  setVolume(val: number) {
    const clamped = Math.max(0, Math.min(1, val));
    this.volume = clamped;
    this.muted = clamped === 0;
    if (clamped > 0) this.preMuteVolume = clamped;
    this.volumeTouchedAt = Date.now();
    // A drag fires hundreds of moves; each backend write rebuilds the audio
    // path, so send only the latest value, at most every 50 ms.
    this.volumeSendTimer ??= setTimeout(() => {
      this.volumeSendTimer = null;
      void ipcInvoke('audio_output_set_volume', { volume: this.muted ? 0 : this.volume }).then(() => {
        if (typeof window !== 'undefined') {
          window.dispatchEvent(new Event('lw:audio-path-refresh'));
        }
      });
    }, 50);
  }

  toggleMute() {
    if (!this.muted) this.preMuteVolume = this.volume;
    this.setVolume(this.muted ? this.preMuteVolume || 0.7 : 0);
  }

  toggleShuffle() {
    this.shuffle = !this.shuffle;
    void ipcInvoke('player_toggle_shuffle');
  }

  cycleRepeat() {
    this.repeat = this.repeat === 'off' ? 'all' : this.repeat === 'all' ? 'one' : 'off';
    void ipcInvoke('player_cycle_repeat');
  }

  playNext(track: Track) {
    const copy = [...this.queue];
    copy.splice(this.currentIndex + 1, 0, track);
    this.queue = copy;
    void ipcInvoke('player_play_next', { track: toPlayableTrack(track) });
    this.emit('queueUpdate', this.queue);
  }

  addToQueue(track: Track) {
    this.queue = [...this.queue, track];
    void ipcInvoke('player_add_to_queue', { track: toPlayableTrack(track) });
    this.emit('queueUpdate', this.queue);
  }

  playNextAll(tracks: Track[]) {
    if (tracks.length === 0) return;
    const copy = [...this.queue];
    copy.splice(this.currentIndex + 1, 0, ...tracks);
    this.queue = copy;
    void ipcInvoke('player_play_next_all', { tracks: tracks.map(toPlayableTrack) });
    this.emit('queueUpdate', this.queue);
  }

  addToQueueAll(tracks: Track[]) {
    if (tracks.length === 0) return;
    this.queue = [...this.queue, ...tracks];
    void ipcInvoke('player_add_to_queue_all', { tracks: tracks.map(toPlayableTrack) });
    this.emit('queueUpdate', this.queue);
  }

  removeFromQueue(index: number) {
    if (index < 0 || index >= this.queue.length) return;
    const copy = [...this.queue];
    copy.splice(index, 1);
    this.queue = copy;
    if (this.queue.length === 0) this.clearFrontendRadio();
    if (index < this.currentIndex) this.currentIndex -= 1;
    if (this.currentIndex >= this.queue.length) this.currentIndex = Math.max(0, this.queue.length - 1);
    void ipcInvoke('player_remove_at', { index });
    this.emit('queueUpdate', this.queue);
    this.maybeRefillFrontendRadio();
  }

  moveQueueItem(from: number, to: number) {
    if (from === to || from < 0 || to < 0 || from >= this.queue.length || to >= this.queue.length) return;
    const copy = [...this.queue];
    const [item] = copy.splice(from, 1);
    copy.splice(to, 0, item);
    if (this.currentIndex === from) this.currentIndex = to;
    this.queue = copy;
    // Backend takes a Flutter-style insertion point counted before removal, so a move down
    // to final slot `to` is "insert before to + 1" (sending `to` was a no-op for +1 moves and
    // one short otherwise, and the next snapshot snapped the queue back).
    void ipcInvoke('player_move_in_queue', { oldIndex: from, newIndex: to > from ? to + 1 : to });
    this.emit('queueUpdate', this.queue);
  }

  /** Reorders Up next; both arguments are offsets in `upcoming`. */
  moveUpcoming(from: number, to: number) {
    if (!this.shuffle) {
      this.moveQueueItem(this.currentIndex + 1 + from, this.currentIndex + 1 + to);
      return;
    }
    const base = this.shuffleOrder.indexOf(this.currentIndex) + 1;
    const order = [...this.shuffleOrder];
    order.splice(base + to, 0, ...order.splice(base + from, 1));
    this.shuffleOrder = order;
    void ipcInvoke('player_move_in_shuffle_order', { from, to });
    this.emit('queueUpdate', this.queue);
  }

  private replaceUpcomingLocally(tracks: Track[]) {
    const position = this.shuffle ? this.shuffleOrder.indexOf(this.currentIndex) : -1;
    if (position < 0) {
      this.queue = [...this.queue.slice(0, this.currentIndex + 1), ...tracks];
      return;
    }

    // Match the backend: keep played tracks in queue order and remap their shuffle indices.
    const cleared = new Set(this.upcoming.map((item) => item.queueIndex));
    const kept: Track[] = [];
    const newIndex = new Map<number, number>();
    this.queue.forEach((track, index) => {
      if (cleared.has(index)) return;
      newIndex.set(index, kept.length);
      kept.push(track);
    });
    const played = this.shuffleOrder.slice(0, position + 1).filter((i) => newIndex.has(i));
    this.shuffleOrder = [
      ...played.map((i) => newIndex.get(i)!),
      ...tracks.map((_, i) => kept.length + i),
    ];
    this.currentIndex = newIndex.get(this.currentIndex)!;
    this.queue = [...kept, ...tracks];
  }

  clearUpcoming() {
    this.clearFrontendRadio();
    this.replaceUpcomingLocally([]);
    void ipcInvoke('player_clear_upcoming');
    this.emit('queueUpdate', this.queue);
  }

  restoreClearedUpcoming(tracks: Track[], expectedCurrentId?: string): boolean {
    if (tracks.length === 0) return false;
    if (expectedCurrentId !== undefined && this.currentTrack?.id !== expectedCurrentId) {
      return false;
    }
    this.replaceUpcomingLocally(tracks);
    void ipcInvoke('player_add_to_queue_all', { tracks: tracks.map(toPlayableTrack) });
    this.emit('queueUpdate', this.queue);
    return true;
  }

  cycleSpeed() {
    const steps = [0.75, 1.0, 1.25, 1.5, 2.0];
    const idx = steps.findIndex((s) => Math.abs(s - this.speed) < 0.05);
    const next = steps[(idx + 1) % steps.length];
    this.setSpeed(next);
  }

  setSpeed(nextSpeed: number) {
    const clamped = Math.max(0.5, Math.min(2.5, Math.round(nextSpeed * 100) / 100));
    this.speed = clamped;
    void ipcInvoke('player_set_speed', { speed: clamped });
  }

  setPitch(nextPitch: number) {
    const clamped = Math.max(0.5, Math.min(1.5, Math.round(nextPitch * 100) / 100));
    this.pitch = clamped;
    void ipcInvoke('player_set_pitch', { pitch: clamped });
  }

  setSleepTimer(minutes: number | null) {
    this.sleepTimerMin = minutes;
    void ipcInvoke('player_set_sleep_timer', { minutes });
  }
}

export function createRadioFetchDeps(): RadioFetchDeps {
  return {
    recommendationSource: settingsStore.recommendationSource,
    spotifyConnected: settingsStore.spotifyConnected,
    fetchSpotifyRadio: async (track) => {
      if (!isTauriRuntime()) return [];
      const rows = await ipcInvokeOrThrow<RawSpotifyRadioTrack[]>('spotify_song_radio', {
        title: track.title,
        artist: track.artist,
        durationMs: Math.round(Math.max(0, track.durationSec) * 1000),
      });
      return (rows ?? []).map(mapRadioSpotifyTrack);
    },
    findBestMatch: async (track) => {
      if (!isTauriRuntime()) return null;
      const matched = await ipcInvokeOrThrow<RawYtRadioTrack>('yt_find_best_match', {
        title: track.title,
        artist: track.artist,
      });
      return matched?.videoId?.trim() || null;
    },
    fetchRelated: async (videoId, limit) => {
      if (!isTauriRuntime()) throw new Error('Radio recommendations require desktop runtime');
      const rows = await ipcInvokeOrThrow<RawYtRadioTrack[]>('yt_fetch_related_songs', {
        videoId,
        limit,
      });
      return (rows ?? []).map(mapRadioYtTrack);
    },
  };
}

export const playerStore = new PlayerStore();

export function formatDuration(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${m}:${rem.toString().padStart(2, '0')}`;
}

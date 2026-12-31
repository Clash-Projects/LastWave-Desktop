import { untrack } from 'svelte';
import { ipcInvoke, ipcInvokeOrThrow, ipcListen, isTauriRuntime } from '$src/lib/ipc';
import type { ExternalTrack } from '$src/lib/plugins/types';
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

interface ExternalQueue {
  owner: AbortSignal;
  urls: Map<string, string>;
  audio: HTMLAudioElement | null;
  native: { queue: Track[]; index: number; position: number; duration: number; order: number[] };
}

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
  private external: ExternalQueue | null = null;
  private playbackRequest = 0;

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
      // The paused native deck still sends ticks. A native resume (e.g. a media key)
      // can omit the queue, so keep its last known rows separate from the streams.
      if (this.external) {
        const native = this.external.native;
        if (snap.queue) native.queue = snap.queue.map(fromPlayableTrack);
        if (snap.shuffleOrder) native.order = snap.shuffleOrder;
        if (typeof snap.currentIndex === 'number') native.index = Math.max(0, snap.currentIndex);
        if (typeof snap.positionMs === 'number') native.position = snap.positionMs / 1000;
        if (typeof snap.durationMs === 'number') native.duration = snap.durationMs / 1000;
        if (!snap.isPlaying) return;
        this.releaseExternal();
      }
      // Plugin events must also fire for changes the backend makes on its own (a song ending,
      // media keys, the OS media flyout), not only for actions taken in the UI. Compare before/after
      // so UI actions that already emitted optimistically don't fire twice.
      const prevTrackId = this.currentTrack?.id ?? null;
      const prevPlaying = this.isPlaying;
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
      if (this.external || !this.isPlaying || this.isBuffering || this.seeking || this.snapAnchorTime === 0) return;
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

  // Native playbackUrl is a filesystem path. Sending an HTTP URL there would
  // search for a different recording by title. Keep URLs out of Track and IPC.
  async playExternalQueue(entries: Required<ExternalTrack>[], startIndex: number, owner: AbortSignal) {
    owner.throwIfAborted();
    const audio = new Audio();
    if (entries.some(entry => entry.mimeType && !audio.canPlayType(entry.mimeType))) {
      throw new TypeError('Unsupported stream MIME type.');
    }
    const urls = new Map<string, string>();
    const queue = entries.map(({ url, mimeType, ...metadata }, index) => {
      const track = fromPlayableTrack({ ...metadata, videoId: '', playbackUrl: '', playbackMimeType: mimeType }, index);
      track.id = 'external:' + crypto.randomUUID();
      track.durationSec = metadata.durationMs / 1000;
      urls.set(track.id, url);
      return track;
    });
    const request = ++this.playbackRequest;
    const checkRequest = () => {
      owner.throwIfAborted();
      if (request !== this.playbackRequest) throw new DOMException('Playback superseded', 'AbortError');
    };
    // A failed script startup revokes its handle before it can pause the native deck.
    await Promise.resolve();
    checkRequest();
    if (!this.external && isTauriRuntime()) {
      await ipcInvokeOrThrow('player_pause');
      checkRequest();
    }

    const native = this.external?.native ?? {
      queue: this.queue, index: this.currentIndex, position: this.positionSec,
      duration: this.backendDurationSec, order: this.shuffleOrder,
    };
    this.releaseExternal(false);
    this.external = { owner, urls, native, audio: null };
    owner.addEventListener('abort', this.onOwnerStopped, { once: true });
    this.queue = queue;
    this.currentIndex = startIndex;
    this.shuffleExternal();
    this.emit('queueUpdate', this.queue);
    checkRequest();
    await this.openExternal(startIndex, audio);
  }

  private onOwnerStopped = () => this.releaseExternal();

  private closeAudio() {
    const session = this.external;
    if (!session?.audio) return;
    const audio = session.audio;
    session.audio = null;
    audio.pause();
    audio.removeAttribute('src');
    audio.load();
  }

  private releaseExternal(restore = true) {
    if (!this.external) return;
    const { owner, native } = this.external;
    owner.removeEventListener('abort', this.onOwnerStopped);
    this.closeAudio();
    this.external = null;
    this.isBuffering = false;
    this.lastError = null;
    this.shuffleOrder = native.order;
    if (!restore) return;
    this.queue = native.queue;
    this.currentIndex = native.index;
    this.positionSec = native.position;
    this.backendDurationSec = native.duration;
    this.isPlaying = false;
    this.emit('queueUpdate', this.queue);
    this.emit('trackChange', this.currentTrack);
    this.emit('playState', { isPlaying: false });
  }

  private async openExternal(index: number, audio = new Audio()) {
    const session = this.external;
    const track = this.queue[index];
    const url = track && session?.urls.get(track.id);
    if (!session || !url) throw new DOMException('Stream no longer available', 'AbortError');
    this.closeAudio();
    session.audio = audio;
    this.currentIndex = index;
    this.snapAnchorTime = 0;
    this.positionSec = 0;
    this.backendDurationSec = track.durationSec;
    this.isPlaying = false;
    this.isBuffering = true;
    this.lastError = null;
    const active = () => session.audio === audio;
    audio.onplaying = () => {
      if (!active()) return;
      this.isBuffering = false;
      if (!this.isPlaying) {
        this.isPlaying = true;
        this.emit('playState', { isPlaying: true });
      }
    };
    audio.onwaiting = () => { if (active() && !audio.paused) this.isBuffering = true; };
    audio.onpause = () => { if (active()) this.externalPaused(); };
    audio.ondurationchange = () => {
      if (active() && Number.isFinite(audio.duration)) this.backendDurationSec = audio.duration;
    };
    audio.ontimeupdate = () => {
      if (!active()) return;
      this.positionSec = audio.currentTime;
      this.emit('progress', { positionSec: this.positionSec, durationSec: this.durationSec });
    };
    audio.onended = () => {
      if (!active()) return;
      if (this.repeat === 'one') this.playTrack(track);
      else this.next();
    };
    audio.onerror = () => { if (active()) this.streamFailed(); };
    audio.volume = this.muted ? 0 : this.volume;
    audio.src = url;
    audio.playbackRate = this.speed;
    this.emit('trackChange', track);
    if (!active()) throw new DOMException('Playback superseded', 'AbortError');
    await this.resumeExternal(audio);
  }

  private externalPaused() {
    this.isBuffering = false;
    if (!this.isPlaying) return;
    this.isPlaying = false;
    this.emit('playState', { isPlaying: false });
  }

  private streamFailed() {
    const message = 'Unable to play the external audio stream.';
    this.lastError = message;
    this.externalPaused();
    return message;
  }

  private async resumeExternal(audio: HTMLAudioElement) {
    this.lastError = null;
    try {
      await audio.play();
    } catch (error) {
      if (this.external?.audio !== audio || (error instanceof DOMException && error.name === 'AbortError')) {
        throw new DOMException('Playback cancelled', 'AbortError');
      }
      throw new Error(this.streamFailed());
    }
    if (this.external?.audio !== audio) throw new DOMException('Playback superseded', 'AbortError');
  }

  playTrack(track: Track, list?: Track[]) {
    this.playbackRequest++;
    const session = this.external;
    if (session) {
      const index = this.queue.findIndex(item => item.id === track.id);
      if (index >= 0 && session.urls.has(track.id)) {
        void this.openExternal(index).catch(() => {});
        return;
      }
      // A library song added after the plugin queue hands control back to the native deck.
      if (!list && index >= 0) list = this.queue.filter(item => !session.urls.has(item.id));
      this.releaseExternal(false);
    }
    if (list && list.length > 0) {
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
    }
    this.resetPlaybackState(track);
  }

  playRadio(track: Track, sourceLabel = 'Radio') {
    this.playbackRequest++;
    this.releaseExternal(false);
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
    if (this.external) return this.isPlaying || this.isBuffering ? this.pause() : this.play();
    this.isPlaying = !this.isPlaying;
    void ipcInvoke('player_toggle');
    this.emit('playState', { isPlaying: this.isPlaying });
  }

  play() {
    if (this.isPlaying) return;
    if (this.external?.audio) {
      void this.resumeExternal(this.external.audio).catch(() => {});
      return;
    }
    this.isPlaying = true;
    void ipcInvoke('player_resume');
    this.emit('playState', { isPlaying: true });
  }

  pause() {
    if (this.external?.audio) {
      this.external.audio.pause();
      this.externalPaused();
      return;
    }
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
    if (this.external?.audio) this.external.audio.currentTime = clamped;
    else void ipcInvoke('player_seek', { positionMs: this.snapAnchorMs });
    this.emit('progress', { positionSec: this.positionSec, durationSec: this.durationSec });
  }

  next() {
    if (this.queue.length === 0) return;
    if (!this.external) void ipcInvoke('player_next');
    const next = this.upcoming[0]?.queueIndex;
    if (next !== undefined) {
      this.currentIndex = next;
    } else if (this.repeat === 'all') {
      this.currentIndex = (this.shuffle ? this.shuffleOrder[0] : 0) ?? 0;
    } else {
      if (this.external) return this.pause();
      this.isPlaying = false;
      this.emit('playState', { isPlaying: false });
      return;
    }
    if (this.external) return this.playTrack(this.queue[this.currentIndex]);
    this.positionSec = 0;
    this.emit('trackChange', this.currentTrack);
  }

  previous() {
    if (!this.external) void ipcInvoke('player_previous');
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
    if (this.external) return this.playTrack(this.queue[this.currentIndex]);
    this.positionSec = 0;
    this.emit('trackChange', this.currentTrack);
  }

  private volumeTouchedAt = 0;
  private volumeSendTimer: ReturnType<typeof setTimeout> | null = null;

  setVolume(val: number) {
    const clamped = Math.max(0, Math.min(1, val));
    this.volume = clamped;
    this.muted = clamped === 0;
    if (this.external?.audio) this.external.audio.volume = clamped;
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
    if (this.external) this.shuffleExternal();
    void ipcInvoke('player_toggle_shuffle');
  }

  private shuffleExternal() {
    if (!this.shuffle) {
      this.shuffleOrder = [];
      return;
    }
    const order = this.queue.map((_, i) => i).filter(i => i !== this.currentIndex);
    for (let i = order.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [order[i], order[j]] = [order[j], order[i]];
    }
    this.shuffleOrder = [this.currentIndex, ...order];
  }

  cycleRepeat() {
    this.repeat = this.repeat === 'off' ? 'all' : this.repeat === 'all' ? 'one' : 'off';
    void ipcInvoke('player_cycle_repeat');
  }

  playNext(track: Track) {
    const copy = [...this.queue];
    copy.splice(this.currentIndex + 1, 0, track);
    this.queue = copy;
    if (this.external) this.insertInExternalOrder(1, true);
    else void ipcInvoke('player_play_next', { track: toPlayableTrack(track) });
    this.emit('queueUpdate', this.queue);
  }

  addToQueue(track: Track) {
    this.queue = [...this.queue, track];
    if (this.external) this.insertInExternalOrder(1, false);
    else void ipcInvoke('player_add_to_queue', { track: toPlayableTrack(track) });
    this.emit('queueUpdate', this.queue);
  }

  playNextAll(tracks: Track[]) {
    if (tracks.length === 0) return;
    const copy = [...this.queue];
    copy.splice(this.currentIndex + 1, 0, ...tracks);
    this.queue = copy;
    if (this.external) this.insertInExternalOrder(tracks.length, true);
    else void ipcInvoke('player_play_next_all', { tracks: tracks.map(toPlayableTrack) });
    this.emit('queueUpdate', this.queue);
  }

  addToQueueAll(tracks: Track[]) {
    if (tracks.length === 0) return;
    this.queue = [...this.queue, ...tracks];
    if (this.external) this.insertInExternalOrder(tracks.length, false);
    else void ipcInvoke('player_add_to_queue_all', { tracks: tracks.map(toPlayableTrack) });
    this.emit('queueUpdate', this.queue);
  }

  private insertInExternalOrder(count: number, next: boolean) {
    if (!this.shuffle) return;
    const start = next ? this.currentIndex + 1 : this.queue.length - count;
    const order = this.shuffleOrder.map(i => i >= start ? i + count : i);
    const at = next ? order.indexOf(this.currentIndex) + 1 : order.length;
    order.splice(at, 0, ...Array.from({ length: count }, (_, i) => start + i));
    this.shuffleOrder = order;
  }

  removeFromQueue(index: number) {
    if (index < 0 || index >= this.queue.length) return;
    const wasCurrent = index === this.currentIndex;
    const copy = [...this.queue];
    copy.splice(index, 1);
    this.queue = copy;
    if (index < this.currentIndex) this.currentIndex -= 1;
    if (this.currentIndex >= this.queue.length) this.currentIndex = Math.max(0, this.queue.length - 1);
    if (this.external) {
      this.shuffleOrder = this.shuffleOrder.filter(i => i !== index).map(i => i > index ? i - 1 : i);
      if (!this.queue.length) return this.releaseExternal();
      if (wasCurrent) this.playTrack(this.queue[this.currentIndex]);
    } else void ipcInvoke('player_remove_at', { index });
    this.emit('queueUpdate', this.queue);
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
    if (!this.external) void ipcInvoke('player_move_in_queue', { oldIndex: from, newIndex: to > from ? to + 1 : to });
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
    if (!this.external) void ipcInvoke('player_move_in_shuffle_order', { from, to });
    this.emit('queueUpdate', this.queue);
  }

  clearUpcoming() {
    const cleared = new Set(this.upcoming.map((item) => item.queueIndex));
    const clearedBefore = [...cleared].filter((index) => index < this.currentIndex).length;
    this.queue = this.queue.filter((_, index) => !cleared.has(index));
    this.currentIndex -= clearedBefore;
    if (this.external) {
      const kept = this.shuffleOrder.filter(i => !cleared.has(i));
      const sorted = [...kept].sort((a, b) => a - b);
      this.shuffleOrder = kept.map(i => sorted.indexOf(i));
    } else void ipcInvoke('player_clear_upcoming');
    this.emit('queueUpdate', this.queue);
  }

  restoreClearedUpcoming(tracks: Track[], expectedCurrentId?: string): boolean {
    if (tracks.length === 0) return false;
    if (expectedCurrentId !== undefined && this.currentTrack?.id !== expectedCurrentId) {
      return false;
    }
    const keepCount = this.external && this.shuffle ? this.queue.length : Math.min(this.queue.length, this.currentIndex + 1);
    this.queue = [...this.queue.slice(0, keepCount), ...tracks];
    if (this.external) this.insertInExternalOrder(tracks.length, false);
    else void ipcInvoke('player_add_to_queue_all', { tracks: tracks.map(toPlayableTrack) });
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
    if (this.external?.audio) this.external.audio.playbackRate = clamped;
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

export const playerStore = new PlayerStore();

export function formatDuration(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${m}:${rem.toString().padStart(2, '0')}`;
}

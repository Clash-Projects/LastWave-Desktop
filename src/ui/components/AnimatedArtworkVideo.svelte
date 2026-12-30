<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { musicVideoStore, releaseWebviewMemory } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { renderGovernor } from '$src/app/renderGovernor.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import Artwork from './Artwork.svelte';

  interface Props {
    posterUrl?: string;
    title?: string;
    artist?: string;
    album?: string;
    videoUrls?: readonly string[];
    musicVideoUrl?: string | null;
    fit?: 'cover' | 'contain';
    aspectRatio?: string | null;
    size?: number;
    maxEdge?: number;
    radius?: number;
    class?: string;
    cover?: boolean;
    active?: boolean;
    onArtworkLoad?: (url: string) => void;
  }

  let {
    posterUrl,
    title,
    artist,
    album,
    videoUrls = [],
    musicVideoUrl = null,
    fit = 'cover',
    aspectRatio = null,
    size,
    maxEdge = 1024,
    radius = 12,
    class: className = '',
    cover = false,
    active = true,
    onArtworkLoad,
  }: Props = $props();
  let failedUrls = $state<string[]>([]);
  let playingUrl = $state('');
  let videoEl = $state<HTMLVideoElement | null>(null);
  let boxW = $state(0);
  let boxH = $state(0);
  let lastSeekRevision = -1;
  let docHidden = $state(typeof document !== 'undefined' ? document.hidden : false);
  let playbackActive = $derived(active && !docHidden);
  let watched = $derived(playbackActive && renderGovernor.focused && renderGovernor.visible);
  let lastPlaybackActive = true;
  let pendingSeekTimer: ReturnType<typeof setTimeout> | null = null;
  let canvasAllowed = $derived(settingsStore.canvasEnabled && !settingsStore.performanceMode && playbackActive);
  let isSyncedVideo = $derived(Boolean(musicVideoUrl));
  let endedVideo = $state<{ url: string; at: number } | null>(null);
  let pastVideoEnd = $derived(
    endedVideo && endedVideo.url === musicVideoUrl && playerStore.positionSec >= endedVideo.at
  );
  let activeUrl = $derived(
    !playbackActive || pastVideoEnd
      ? undefined
      : isSyncedVideo
        ? musicVideoUrl!
        : canvasAllowed
          ? videoUrls.find((url) => !failedUrls.includes(url))
          : undefined
  );
  let barFillScale = $derived.by(() => {
    const crop = musicVideoStore.letterboxCrop;
    const dims = musicVideoStore.videoDimensions;
    if (!isSyncedVideo || aspectRatio || fit !== 'cover' || crop < 0.04 || !dims || dims.height <= 0 || boxH <= 0) {
      return 1;
    }
    const videoRatio = dims.width / dims.height;
    const activeRatio = videoRatio / Math.max(0.65, 1 - 2 * crop);
    const coveredRatio = Math.max(boxW / boxH, videoRatio);
    if (coveredRatio >= activeRatio) return 1;
    return Math.min(1.24, activeRatio / coveredRatio);
  });

  function sampleLetterboxCrop(el: HTMLVideoElement, probeCanvas: HTMLCanvasElement): number | null {
    if (el.readyState < 2 || el.videoWidth < 320 || el.videoHeight < 180) return null;
    const w = 64;
    const h = 36;
    if (probeCanvas.width !== w) probeCanvas.width = w;
    if (probeCanvas.height !== h) probeCanvas.height = h;
    try {
      const ctx = probeCanvas.getContext('2d', { willReadFrequently: true });
      if (!ctx) return null;
      ctx.drawImage(el, 0, 0, w, h);
      const data = ctx.getImageData(0, 0, w, h).data;

      let centerSum = 0;
      let centerCount = 0;
      for (let y = 11; y <= 24; y++) {
        for (let x = 10; x <= 53; x++) {
          const idx = (y * w + x) * 4;
          centerSum += Math.max(data[idx], data[idx + 1], data[idx + 2]);
          centerCount += 1;
        }
      }
      if (centerCount === 0 || centerSum / centerCount < 26) return null;

      const isDarkRow = (y: number) => {
        let dark = 0;
        const total = 60;
        for (let x = 2; x < 62; x++) {
          const idx = (y * w + x) * 4;
          if (Math.max(data[idx], data[idx + 1], data[idx + 2]) <= 18) dark += 1;
        }
        return dark >= total * 0.92;
      };

      const maxScan = 7;
      let topRows = 0;
      while (topRows < maxScan && isDarkRow(topRows)) topRows += 1;
      let bottomRows = 0;
      while (bottomRows < maxScan && isDarkRow(h - 1 - bottomRows)) bottomRows += 1;

      if (topRows < 2 || bottomRows < 2 || Math.abs(topRows - bottomRows) > 2) return 0;
      return Math.max(0, (Math.min(topRows, bottomRows) - 0.25) / h);
    } catch {
      return null;
    }
  }

  $effect(() => {
    const el = videoEl;
    const url = playingUrl;
    if (!el || !isSyncedVideo || !url || url !== activeUrl) return;
    const probeCanvas = document.createElement('canvas');
    let samples = 0;
    let minPositiveCrop: number | null = null;
    const runProbe = () => {
      samples += 1;
      const frac = sampleLetterboxCrop(el, probeCanvas);
      if (frac === 0) {
        musicVideoStore.markLetterboxCrop(url, 0);
        clearInterval(timer);
        return;
      }
      if (frac !== null && frac > 0) {
        minPositiveCrop = minPositiveCrop === null ? frac : Math.min(minPositiveCrop, frac);
        if (samples >= 2) {
          musicVideoStore.markLetterboxCrop(url, minPositiveCrop);
        }
      }
      if (samples >= 6) {
        clearInterval(timer);
      }
    };
    const quickTimer = setTimeout(runProbe, 120);
    const timer = setInterval(runProbe, 500);
    runProbe();
    return () => {
      clearTimeout(quickTimer);
      clearInterval(timer);
    };
  });

  onMount(() => {
    const onVisibility = () => {
      docHidden = document.hidden;
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
      if (pendingSeekTimer) clearTimeout(pendingSeekTimer);
    };
  });

  function clearPendingReveal() {
    if (pendingSeekTimer) {
      clearTimeout(pendingSeekTimer);
      pendingSeekTimer = null;
    }
  }

  // Drop a short clip until a seek or repeat brings the song back into its range.
  function finishShortVideo(el: HTMLVideoElement) {
    const url = el.getAttribute('src');
    if (!isSyncedVideo || el !== videoEl || !url || url !== activeUrl) return false;
    const end = Number.isFinite(el.duration) && el.duration > 0 ? el.duration : el.currentTime;
    // Avoid flashing the cover during the normal transition to the next song.
    if (end <= 0 || (playerStore.durationSec > 0 && playerStore.durationSec <= end + 0.55)) return false;
    if (!el.paused) el.pause();
    clearPendingReveal();
    endedVideo = { url, at: Math.min(playerStore.positionSec, end) };
    playingUrl = '';
    musicVideoStore.clearPlaybackVisual();
    return true;
  }

  function revealSyncedVideo(el: HTMLVideoElement, url: string, force = false) {
    if (!url || activeUrl !== url || !isSyncedVideo || el !== videoEl || !watched) return;
    if (el.readyState < 2) return;
    if (el.seeking && !force) {
      clearPendingReveal();
      pendingSeekTimer = setTimeout(() => {
        pendingSeekTimer = null;
        if (videoEl === el) revealSyncedVideo(el, url, true);
      }, 320);
      return;
    }
    clearPendingReveal();
    playingUrl = url;
    musicVideoStore.markPlaying(url, el.videoWidth, el.videoHeight);
  }

  function syncVideoWithPlayer(el: HTMLVideoElement, forceSeek = false) {
    if (!isSyncedVideo || el !== videoEl || !activeUrl) return;
    // Seeking a paused video still decodes frames. Catch up once focus returns.
    if (!watched) {
      if (!el.paused) el.pause();
      return;
    }
    if (el.duration > 0 && playerStore.positionSec >= el.duration && finishShortVideo(el)) return;
    const rate = playerStore.speed > 0 ? playerStore.speed : 1;
    if (Math.abs(el.playbackRate - rate) > 0.01) {
      el.playbackRate = rate;
    }
    const targetSec = Math.max(0, playerStore.positionSec);
    const dur = Number.isFinite(el.duration) && el.duration > 0 ? el.duration : 0;
    const pastEnd = dur > 0 && targetSec >= Math.max(0, dur - 0.15);

    if (el.readyState >= 1) {
      const clampedTarget = dur > 0 ? Math.min(targetSec, Math.max(0, dur - 0.1)) : targetSec;
      const drift = Math.abs(el.currentTime - clampedTarget);
      if (forceSeek || drift > 0.55) {
        try {
          el.currentTime = clampedTarget;
        } catch {
          // Ignore seek errors before media buffer is ready.
        }
      }
    }

    // Video decode is the costliest thing on screen: hold the frame while nobody is looking.
    const shouldPlay =
      playbackActive && playerStore.isPlaying && !playerStore.isBuffering && !pastEnd && renderGovernor.focused && renderGovernor.visible;
    if (shouldPlay) {
      if (el.paused) {
        void el.play().catch(() => {});
      }
    } else if (!el.paused) {
      el.pause();
    }
  }

  // Drift check at 1 Hz, not on every 100 ms clock tick; seeks still sync at once via seekRevision.
  // Looping artwork never reads the clock at all.
  let syncTick = $derived(isSyncedVideo ? Math.floor(playerStore.positionSec) : 0);

  $effect(() => {
    const el = videoEl;
    const synced = isSyncedVideo;
    const url = activeUrl;
    const playing = playerStore.isPlaying;
    const buffering = playerStore.isBuffering;
    const speed = playerStore.speed;
    const pos = syncTick;
    const seekRev = playerStore.seekRevision;
    const activeNow = watched;
    void playing;
    void buffering;
    void speed;
    void pos;
    const resumed = activeNow && !lastPlaybackActive;
    lastPlaybackActive = activeNow;
    if (!el || !synced || !url) return;
    const forceSeek = seekRev !== lastSeekRevision || resumed;
    lastSeekRevision = seekRev;
    untrack(() => syncVideoWithPlayer(el, forceSeek));
  });

  // Looping (non-synced) artwork: hold the current frame while nobody is looking.
  $effect(() => {
    const el = videoEl;
    if (!el || isSyncedVideo || !activeUrl) return;
    if (!watched) el.pause();
    else if (el.paused) void el.play().catch(() => {});
  });

  // A music video is off while playback is paused: the <video> (decoder and frame buffers) is
  // dropped and the cover shows instead; it reloads and re-syncs on play. The short delay keeps
  // a quick pause/play from reloading. Looping cover art is not tied to playback.
  let pausedOff = $state(false);
  $effect(() => {
    const watching = !isSyncedVideo || playerStore.isPlaying || playerStore.isBuffering;
    if (watching) {
      pausedOff = false;
      return;
    }
    const timer = setTimeout(() => {
      pausedOff = true;
      musicVideoStore.clearPlaybackVisual();
      releaseWebviewMemory();
    }, 1500);
    return () => clearTimeout(timer);
  });

  function releaseVideo(node: HTMLVideoElement) {
    return {
      destroy() {
        node.pause();
        node.removeAttribute('src');
        node.load();
      },
    };
  }
</script>

<div
  bind:clientWidth={boxW}
  bind:clientHeight={boxH}
  class="relative overflow-hidden {activeUrl && playingUrl === activeUrl ? 'bg-black' : ''} {className}"
  style:width={size ? `${size}px` : undefined}
  style:height={size ? `${size}px` : undefined}
  style:aspect-ratio={aspectRatio ?? undefined}
  style:border-radius="{radius}px"
>
  {#if posterUrl !== undefined}
    <div
      class="h-full w-full transition-opacity duration-150 {activeUrl && playingUrl === activeUrl
        ? 'pointer-events-none opacity-0 delay-300'
        : 'opacity-100'}"
    >
      <Artwork
        src={posterUrl}
        label={title || album}
        kind={title ? 'track' : 'album'}
        {artist}
        {album}
        {size}
        {radius}
        {onArtworkLoad}
        highResolution
        {maxEdge}
        cover={cover || fit === 'cover'}
        class="h-full w-full"
      />
    </div>
  {/if}
  <!-- Hidden window or paused music video: drop the <video> so its decoder and frame buffers are freed. -->
  {#if activeUrl && renderGovernor.visible && !pausedOff}
    {#key activeUrl}
      <video
        bind:this={videoEl}
        use:releaseVideo
        src={activeUrl}
        crossorigin={isSyncedVideo ? 'anonymous' : undefined}
        autoplay={!isSyncedVideo}
        loop={!isSyncedVideo}
        muted
        playsinline
        preload="auto"
        onloadstart={() => {
          clearPendingReveal();
          endedVideo = null;
          playingUrl = '';
        }}
        onended={({ currentTarget }) => {
          if (currentTarget.ended) finishShortVideo(currentTarget);
        }}
        onloadedmetadata={({ currentTarget }) => {
          const url = currentTarget.getAttribute('src') ?? '';
          if (isSyncedVideo) {
            musicVideoStore.markDimensions(url, currentTarget.videoWidth, currentTarget.videoHeight);
            syncVideoWithPlayer(currentTarget, true);
          }
        }}
        oncanplay={({ currentTarget }) => {
          const url = currentTarget.getAttribute('src') ?? '';
          if (isSyncedVideo) {
            syncVideoWithPlayer(currentTarget, false);
            revealSyncedVideo(currentTarget, url);
          } else if (playbackActive && currentTarget.paused) {
            void currentTarget.play().catch(() => {});
          }
        }}
        onseeked={({ currentTarget }) => {
          const url = currentTarget.getAttribute('src') ?? '';
          if (isSyncedVideo) {
            revealSyncedVideo(currentTarget, url);
          }
        }}
        onplaying={(event) => {
          const el = event.currentTarget;
          const url = el.getAttribute('src') ?? '';
          if (isSyncedVideo) {
            revealSyncedVideo(el, url);
          } else {
            playingUrl = url;
          }
        }}
        onerror={(event) => {
          clearPendingReveal();
          const failed = event.currentTarget.getAttribute('src');
          if (!failed) return;
          if (isSyncedVideo) {
            musicVideoStore.markFailed(failed);
          } else {
            failedUrls = [...failedUrls, failed];
          }
        }}
        class="absolute {cover ? '-inset-[1px] h-[calc(100%+2px)] w-[calc(100%+2px)] max-w-none' : 'inset-0 h-full w-full'} transition-[opacity,transform] duration-[420ms] ease-[cubic-bezier(0.22,1,0.36,1)] {fit === 'contain'
          ? 'bg-black object-contain'
          : 'object-cover'}"
        style:transform={barFillScale > 1.005 ? `scale(${barFillScale.toFixed(3)})` : undefined}
        class:opacity-0={playingUrl !== activeUrl}
      ></video>
    {/key}
  {/if}
</div>

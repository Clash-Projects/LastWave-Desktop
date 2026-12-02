<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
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
    radius?: number;
    class?: string;
    cover?: boolean;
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
    radius = 12,
    class: className = '',
    cover = false,
    onArtworkLoad,
  }: Props = $props();
  let failedUrls = $state<string[]>([]);
  let playingUrl = $state('');
  let videoEl = $state<HTMLVideoElement | null>(null);
  let lastSeekRevision = -1;
  let docHidden = $state(typeof document !== 'undefined' ? document.hidden : false);
  let canvasAllowed = $derived(settingsStore.canvasEnabled && !settingsStore.performanceMode && !docHidden);
  let isSyncedVideo = $derived(Boolean(musicVideoUrl) && !docHidden);
  let activeUrl = $derived(
    isSyncedVideo
      ? musicVideoUrl!
      : canvasAllowed
        ? videoUrls.find((url) => !failedUrls.includes(url))
        : undefined
  );

  onMount(() => {
    const onVisibility = () => {
      docHidden = document.hidden;
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
  });

  function syncVideoWithPlayer(el: HTMLVideoElement, forceSeek = false) {
    if (!isSyncedVideo) return;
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

    const shouldPlay = playerStore.isPlaying && !playerStore.isBuffering && !docHidden && !pastEnd;
    if (shouldPlay) {
      if (el.paused) {
        void el.play().catch(() => {});
      }
    } else if (!el.paused) {
      el.pause();
    }
  }

  $effect(() => {
    const el = videoEl;
    const synced = isSyncedVideo;
    const url = activeUrl;
    const playing = playerStore.isPlaying;
    const buffering = playerStore.isBuffering;
    const speed = playerStore.speed;
    const pos = playerStore.positionSec;
    const seekRev = playerStore.seekRevision;
    const hidden = docHidden;
    void playing;
    void buffering;
    void speed;
    void pos;
    void hidden;
    if (!el || !synced || !url) return;
    const forceSeek = seekRev !== lastSeekRevision;
    lastSeekRevision = seekRev;
    untrack(() => syncVideoWithPlayer(el, forceSeek));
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
  class="relative overflow-hidden {className}"
  style:width={size ? `${size}px` : undefined}
  style:height={size ? `${size}px` : undefined}
  style:aspect-ratio={aspectRatio ?? undefined}
  style:border-radius="{radius}px"
>
  {#if posterUrl !== undefined}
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
      {cover}
      class="h-full w-full"
    />
  {/if}
  {#if activeUrl}
    {#key activeUrl}
      <video
        bind:this={videoEl}
        use:releaseVideo
        src={activeUrl}
        autoplay={!isSyncedVideo || (playerStore.isPlaying && !playerStore.isBuffering)}
        loop={!isSyncedVideo}
        muted
        playsinline
        preload="auto"
        onloadstart={() => { playingUrl = ''; }}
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
            if (currentTarget.readyState >= 2) {
              playingUrl = url;
              musicVideoStore.markPlaying(url, currentTarget.videoWidth, currentTarget.videoHeight);
            }
          } else if (currentTarget.paused) {
            void currentTarget.play().catch(() => {});
          }
        }}
        onplaying={(event) => {
          const el = event.currentTarget;
          const url = el.getAttribute('src') ?? '';
          playingUrl = url;
          if (isSyncedVideo) {
            musicVideoStore.markPlaying(url, el.videoWidth, el.videoHeight);
          }
        }}
        onerror={(event) => {
          const failed = event.currentTarget.getAttribute('src');
          if (!failed) return;
          if (isSyncedVideo) {
            musicVideoStore.markFailed(failed);
          } else {
            failedUrls = [...failedUrls, failed];
          }
        }}
        class="absolute inset-0 h-full w-full transition-opacity duration-300 {fit === 'contain'
          ? 'bg-black object-contain'
          : 'object-cover'}"
        class:opacity-0={playingUrl !== activeUrl}
      ></video>
    {/key}
  {/if}
</div>

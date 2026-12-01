<script lang="ts">
  import { onMount } from 'svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import Artwork from './Artwork.svelte';

  interface Props {
    posterUrl?: string;
    title?: string;
    artist?: string;
    album?: string;
    videoUrls?: readonly string[];
    size?: number;
    radius?: number;
    class?: string;
    cover?: boolean;
    onArtworkLoad?: (url: string) => void;
  }

  let { posterUrl, title, artist, album, videoUrls = [], size, radius = 12, class: className = '', cover = false, onArtworkLoad }: Props = $props();
  let failedUrls = $state<string[]>([]);
  let playingUrl = $state('');
  let docHidden = $state(typeof document !== 'undefined' ? document.hidden : false);
  let videoEnabled = $derived(settingsStore.canvasEnabled && !settingsStore.performanceMode && !docHidden);
  let activeUrl = $derived(videoEnabled ? videoUrls.find((url) => !failedUrls.includes(url)) : undefined);

  onMount(() => {
    const onVisibility = () => {
      docHidden = document.hidden;
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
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
        use:releaseVideo
        src={activeUrl}
        autoplay
        loop
        muted
        playsinline
        onloadstart={() => { playingUrl = ''; }}
        oncanplay={({ currentTarget }) => {
          // A hidden first frame can prevent native autoplay from starting.
          if (currentTarget.paused) void currentTarget.play().catch(() => {});
        }}
        onplaying={(event) => { playingUrl = event.currentTarget.getAttribute('src') ?? ''; }}
        onerror={(event) => {
          const failed = event.currentTarget.getAttribute('src');
          if (failed) failedUrls = [...failedUrls, failed];
        }}
        class="absolute inset-0 h-full w-full object-cover"
        class:opacity-0={playingUrl !== activeUrl}
      ></video>
    {/key}
  {/if}
</div>

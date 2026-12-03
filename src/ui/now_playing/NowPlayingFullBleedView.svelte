<script lang="ts">
  import KaraokeLyricsView from '$src/features/lyrics/KaraokeLyricsView.svelte';
  import { featuresStore } from '$src/state/features.svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import AmbientStage from '$src/ui/components/AmbientStage.svelte';
  import AnimatedArtworkVideo from '$src/ui/components/AnimatedArtworkVideo.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { immersiveState } from './immersive.svelte';
  import NowPlayingOverflowMenu from './NowPlayingOverflowMenu.svelte';

  interface Props {
    active?: boolean;
    lyricsVisible?: boolean;
    videoUrls: readonly string[];
    ambientArtworkUrl: string;
    onArtworkLoad: (url: string) => void;
    onToggleLyrics?: () => void;
  }

  let { active = true, lyricsVisible = true, videoUrls, ambientArtworkUrl, onArtworkLoad, onToggleLyrics }: Props = $props();

  let track = $derived(playerStore.currentTrack);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let lyricsMissing = $derived(
    !featuresStore.lyricsLoading &&
      (!doc || Boolean(doc.isInstrumental) || doc.lines.length === 0)
  );
  let isInstrumental = $derived(Boolean(doc?.isInstrumental));
  let musicVideoUrl = $derived(musicVideoStore.activeStream?.url ?? null);
  let fullscreenVideo = $derived(musicVideoStore.isVideoVisible);
  let hideLyricsPane = $derived(!lyricsVisible || lyricsMissing);

  let videoScrimGradient = $derived.by(() => {
    if (hideLyricsPane) return null;
    switch (settingsStore.videoLyricsScrim) {
      case 'off':
        return null;
      case 'low':
        return 'linear-gradient(to right, rgba(0,0,0,0) 0%, rgba(0,0,0,0.02) 42%, rgba(0,0,0,0.14) 64%, rgba(0,0,0,0.28) 84%, rgba(0,0,0,0.34) 100%)';
      case 'high':
        return 'linear-gradient(to right, rgba(0,0,0,0) 0%, rgba(0,0,0,0.08) 32%, rgba(0,0,0,0.34) 54%, rgba(0,0,0,0.62) 76%, rgba(0,0,0,0.76) 100%)';
      case 'medium':
      default:
        return 'linear-gradient(to right, rgba(0,0,0,0) 0%, rgba(0,0,0,0.04) 36%, rgba(0,0,0,0.22) 56%, rgba(0,0,0,0.44) 78%, rgba(0,0,0,0.56) 100%)';
    }
  });
</script>

{#if track}
  <div class="relative h-full w-full overflow-hidden" class:lw-dark-stage={fullscreenVideo}>
    <!-- 0. Full-Stage Color-Adaptive Ambient Backdrop -->
    {#if active}
      <AmbientStage artworkUrl={ambientArtworkUrl} />
    {/if}

    <!-- 1. Cover Art / Canvas Layer (keeps its feathered mask or centered card shape intact and cleanly
         dissolves out when music video dissolves in, never snapping aspect-ratio or mask-image). -->
    <div
      class="pointer-events-none absolute overflow-hidden transition-[opacity,width,left,top,border-radius,box-shadow] duration-[460ms] ease-[cubic-bezier(0.22,1,0.36,1)] {fullscreenVideo
        ? 'opacity-0'
        : 'opacity-100'}"
      style={hideLyricsPane
        ? 'top: 50%; left: 50%; width: min(68vh, 68vw); aspect-ratio: 1 / 1; transform: translate(-50%, -50%); border-radius: 14px; box-shadow: var(--lw-shadow-artwork);'
        : `
        top: 0;
        bottom: 0;
        left: 0;
        width: round(nearest, clamp(240px, max(44%, 96vh), 52%), var(--lw-px-step, 1px));
        -webkit-mask-image: linear-gradient(
          to right,
          #fff 0%,
          #fff 40%,
          rgba(255, 255, 255, 0.92) 50%,
          rgba(255, 255, 255, 0.74) 60%,
          rgba(255, 255, 255, 0.48) 70%,
          rgba(255, 255, 255, 0.24) 80%,
          rgba(255, 255, 255, 0.07) 89%,
          transparent 95%,
          transparent 100%
        );
        mask-image: linear-gradient(
          to right,
          #fff 0%,
          #fff 40%,
          rgba(255, 255, 255, 0.92) 50%,
          rgba(255, 255, 255, 0.74) 60%,
          rgba(255, 255, 255, 0.48) 70%,
          rgba(255, 255, 255, 0.24) 80%,
          rgba(255, 255, 255, 0.07) 89%,
          transparent 95%,
          transparent 100%
        );
      `}
    >
      {#key track.id}
        <AnimatedArtworkVideo
          active={active && !fullscreenVideo}
          posterUrl={track.artworkUrl}
          title={track.title}
          artist={track.artist}
          album={track.album}
          {onArtworkLoad}
          {videoUrls}
          musicVideoUrl={null}
          fit="cover"
          radius={0}
          cover
          class="h-full w-full"
        />
      {/key}
    </div>

    <!-- 1b. Full-Bleed Music Video Layer (fixed inset-0 without width/mask transitions so both
         cover->video dissolve and video->fullscreen window resize stay silky and tear-free). -->
    {#if musicVideoUrl}
      <div
        class="pointer-events-none absolute inset-0 overflow-hidden bg-black transition-opacity duration-[460ms] ease-[cubic-bezier(0.22,1,0.36,1)] {fullscreenVideo
          ? 'opacity-100'
          : 'opacity-0'}"
      >
        {#key track.id}
          <AnimatedArtworkVideo
            {active}
            posterUrl={undefined}
            title={track.title}
            artist={track.artist}
            album={track.album}
            {videoUrls}
            {musicVideoUrl}
            fit="cover"
            radius={0}
            cover
            class="h-full w-full"
          />
        {/key}
        {#if videoScrimGradient}
          <div
            class="pointer-events-none absolute inset-0 transition-opacity duration-[460ms] ease-[cubic-bezier(0.22,1,0.36,1)] {fullscreenVideo
              ? 'opacity-100'
              : 'opacity-0'}"
            style:background={videoScrimGradient}
          ></div>
        {/if}
      </div>
    {/if}

    <!-- 2. Lyrics Overlay (right pane over fullscreen video, or right column beside cover art) -->
    {#if !hideLyricsPane}
      <div
        class="absolute top-0 right-0 bottom-0 z-10 flex flex-col pt-[56px] pr-[36px] pb-[24px] pl-[20px]"
        style="left: round(nearest, min(44%, clamp(240px, max(44%, 96vh), 52%) * 0.90), var(--lw-px-step, 1px));"
      >
        <div class="h-full min-h-0 flex-1 overflow-hidden">
          <KaraokeLyricsView fontSize={34} showHeaderControls={false} overVideo={fullscreenVideo} {active} />
        </div>
      </div>
    {:else if !fullscreenVideo && lyricsVisible && lyricsMissing}
      <div
        class="lw-player-controls pointer-events-none absolute inset-x-0 bottom-24 z-10 flex justify-center"
        data-idle={immersiveState.controlsIdle}
      >
        <span class="text-[14px] font-medium tracking-[-0.1px] text-[var(--lw-text-secondary)]">
          {isInstrumental ? 'Instrumental' : 'Lyrics not found'}
        </span>
      </div>
    {/if}

    <!-- 3. Top-Left Exit Fullscreen button (only in immersive fullscreen, fades on idle) -->
    {#if immersiveState.isImmersive}
      <div
        class="lw-player-controls absolute top-[18px] left-[20px] z-30"
        data-idle={immersiveState.controlsIdle}
      >
        <button
          type="button"
          use:waveTooltip={'Exit fullscreen (F11)'}
          aria-label="Exit fullscreen"
          onclick={() => {
            immersiveState.ping();
            void immersiveState.setImmersive(false);
          }}
          class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[6px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] text-[var(--lw-text-primary)] transition hover:bg-[var(--lw-wash-hover)]"
        >
          <WaveIcon name="chevronLeft" size={15} />
        </button>
      </div>
    {/if}

    <!-- 4. Unified Top-Right Control Bar (fades on idle) -->
    <div
      class="lw-player-controls absolute top-[18px] right-[20px] z-30"
      data-idle={immersiveState.controlsIdle}
    >
      <NowPlayingOverflowMenu showAmbientToggle={false} {lyricsVisible} {onToggleLyrics} />
    </div>
  </div>
{/if}

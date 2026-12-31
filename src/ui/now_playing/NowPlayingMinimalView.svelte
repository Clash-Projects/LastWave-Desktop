<script lang="ts">
  import KaraokeLyricsView from '$src/features/lyrics/KaraokeLyricsView.svelte';
  import { uiSlots } from '$src/lib/plugins/uiSlots.svelte';
  import { featuresStore } from '$src/state/features.svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import AmbientStage from '$src/ui/components/AmbientStage.svelte';
  import AnimatedArtworkVideo from '$src/ui/components/AnimatedArtworkVideo.svelte';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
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
    onClose?: () => void;
  }

  let { active = true, lyricsVisible = true, videoUrls, ambientArtworkUrl, onArtworkLoad, onToggleLyrics, onClose }: Props = $props();

  let track = $derived(playerStore.currentTrack);
  let display = $derived(uiSlots.displayMetadata);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let lyricsMissing = $derived(
    !featuresStore.lyricsLoading &&
      (!doc || Boolean(doc.isInstrumental) || doc.lines.length === 0)
  );
  let showLyrics = $derived(lyricsVisible && !lyricsMissing);
  let ambientEnabled = $state(true);
  let musicVideoUrl = $derived(musicVideoStore.activeStream?.url ?? null);
  let videoAspect = $derived(musicVideoStore.isVideoVisible ? musicVideoStore.aspectRatio : null);
  let landscapeVideo = $derived(musicVideoStore.isLandscape);
</script>

{#if track && display}
  <div class="relative h-full w-full overflow-hidden">
    <!-- 1. Backdrop -->
    {#if ambientEnabled && active}
      <AmbientStage artworkUrl={ambientArtworkUrl} />
    {/if}

    <!-- 2. Main Layout: Centers cover smoothly when lyrics are hidden or unavailable -->
    <div class="relative z-10 flex h-full w-full items-center justify-center px-[56px] py-[40px]">
      <div
        class="flex h-full w-full items-center justify-center transition-[gap] duration-[420ms] ease-[cubic-bezier(0.4,0,0.2,1)]"
        style:gap={showLyrics ? '48px' : '0px'}
      >
        <!-- Cover + Centered Track Info -->
        <div
          class="flex shrink-0 flex-col items-center transition-[width] duration-[420ms] ease-[cubic-bezier(0.4,0,0.2,1)]"
          style:width={landscapeVideo
            ? showLyrics
              ? 'min(48%, 540px)'
              : 'min(100%, 720px)'
            : showLyrics
              ? 'min(42%, 440px)'
              : 'min(100%, 440px)'}
        >
          <div
            class="w-full overflow-hidden rounded-[2px] shadow-[var(--lw-shadow-artwork)] transition-[max-width] duration-[420ms] ease-[cubic-bezier(0.4,0,0.2,1)]"
            style:max-width={landscapeVideo
              ? showLyrics
                ? '540px'
                : '720px'
              : showLyrics
                ? '420px'
                : '440px'}
          >
            {#key track.id}
              <AnimatedArtworkVideo
                {active}
                posterUrl={track.artworkUrl}
                title={track.title}
                artist={track.artist}
                album={track.album}
                {onArtworkLoad}
                {videoUrls}
                {musicVideoUrl}
                aspectRatio={videoAspect ?? '1 / 1'}
                fit="cover"
                maxEdge={1200}
                radius={2}
                class="w-full"
              />
            {/key}
          </div>

          <h1 class="mt-[18px] line-clamp-2 text-center text-[18px] font-bold tracking-[-0.2px] text-[var(--lw-text-primary)]">
            {display.title}<ExplicitBadge {track} />
          </h1>
          <p class="mt-1 truncate text-center text-[13.5px] text-[var(--lw-text-secondary)]">
            <ArtistLine artists={display.artists} class="" />
          </p>
        </div>

        <!-- Right Column: Synced Lyrics (collapses smoothly when hidden or not found) -->
        <div
          class="h-full min-h-0 overflow-hidden transition-[width] duration-[420ms] ease-[cubic-bezier(0.4,0,0.2,1)]"
          style:width={showLyrics ? 'round(nearest, 54%, var(--lw-px-step, 1px))' : '0px'}
          style:opacity={showLyrics ? 1 : 0}
          class:pointer-events-none={!showLyrics}
        >
          <div class="h-full min-h-0 min-w-[320px] overflow-hidden">
            <KaraokeLyricsView fontSize={34} showHeaderControls={false} active={active && showLyrics} />
          </div>
        </div>
      </div>
    </div>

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
            onClose?.();
          }}
          class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[6px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] text-[var(--lw-text-primary)] transition hover:bg-[var(--lw-wash-hover)]"
        >
          <WaveIcon name="chevronLeft" size={15} />
        </button>
      </div>
    {/if}

    <!-- 4. Unified Top-Right Control Bar (Fullscreen, Overflow — fades on idle) -->
    <div
      class="lw-player-controls absolute top-[18px] right-[20px] z-30"
      data-idle={immersiveState.controlsIdle}
    >
      <NowPlayingOverflowMenu
        showAmbientToggle={true}
        {ambientEnabled}
        onToggleAmbient={() => (ambientEnabled = !ambientEnabled)}
        {lyricsVisible}
        {onToggleLyrics}
      />
    </div>
  </div>
{/if}

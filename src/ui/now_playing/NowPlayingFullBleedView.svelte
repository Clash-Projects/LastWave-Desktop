<script lang="ts">
  import KaraokeLyricsView from '$src/features/lyrics/KaraokeLyricsView.svelte';
  import { featuresStore } from '$src/state/features.svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import AmbientStage from '$src/ui/components/AmbientStage.svelte';
  import AnimatedArtworkVideo from '$src/ui/components/AnimatedArtworkVideo.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { immersiveState } from './immersive.svelte';
  import NowPlayingOverflowMenu from './NowPlayingOverflowMenu.svelte';

  interface Props {
    videoUrls: readonly string[];
    ambientArtworkUrl: string;
    onArtworkLoad: (url: string) => void;
  }

  let { videoUrls, ambientArtworkUrl, onArtworkLoad }: Props = $props();

  let track = $derived(playerStore.currentTrack);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let lyricsMissing = $derived(
    !featuresStore.lyricsLoading &&
      (!doc || Boolean(doc.isInstrumental) || doc.lines.length === 0)
  );
  let isInstrumental = $derived(Boolean(doc?.isInstrumental));
  let musicVideoUrl = $derived(musicVideoStore.activeStream?.url ?? null);
  let fullscreenVideo = $derived(musicVideoStore.isVideoVisible);
</script>

{#if track}
  <div class="relative h-full w-full overflow-hidden" class:lw-dark-stage={fullscreenVideo}>
    <!-- 0. Full-Stage Color-Adaptive Ambient Backdrop -->
    <AmbientStage artworkUrl={ambientArtworkUrl} />

    <!-- 1. Left Full-Bleed Canvas / Hi-Res Cover with Wide Smoothstep Feather (or Full-Stage video when music video plays).
         Sizes are rounded to whole device pixels: a half-pixel edge made the cover stretch and the
         lyrics shake 1-2px whenever a new frame was drawn (lyrics, cursor movement). -->
    <div
      class="pointer-events-none absolute top-0 bottom-0 left-0 overflow-hidden transition-all duration-[420ms] ease-[cubic-bezier(0.4,0,0.2,1)]"
      style={fullscreenVideo
        ? 'right: 0; width: 100%;'
        : `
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
          posterUrl={track.artworkUrl}
          title={track.title}
          artist={track.artist}
          album={track.album}
          {onArtworkLoad}
          {videoUrls}
          {musicVideoUrl}
          fit="cover"
          radius={0}
          cover
          class="h-full w-full"
        />
      {/key}
      {#if fullscreenVideo}
        <div
          class="pointer-events-none absolute inset-0"
          style={lyricsMissing
            ? 'background: radial-gradient(circle at center, rgba(0,0,0,0.06) 0%, rgba(0,0,0,0.28) 100%);'
            : 'background: linear-gradient(to right, rgba(0,0,0,0) 0%, rgba(0,0,0,0.04) 36%, rgba(0,0,0,0.22) 56%, rgba(0,0,0,0.44) 78%, rgba(0,0,0,0.56) 100%);'}
        ></div>
      {/if}
    </div>

    <!-- 2. Lyrics Overlay (right pane over fullscreen video, or right column beside cover art) -->
    {#if !(fullscreenVideo && lyricsMissing)}
      <div
        class="absolute top-0 right-0 bottom-0 z-10 flex flex-col pt-[56px] pr-[36px] pb-[24px] pl-[20px]"
        style="left: round(nearest, min(44%, clamp(240px, max(44%, 96vh), 52%) * 0.90), var(--lw-px-step, 1px));"
      >
        {#if lyricsMissing}
          <div
            class="lw-player-controls flex h-full items-center justify-center"
            data-idle={immersiveState.controlsIdle}
          >
            <span class="text-[16px] font-medium tracking-[-0.1px] text-[var(--lw-text-secondary)]">
              {isInstrumental ? 'Instrumental' : 'Lyrics not found'}
            </span>
          </div>
        {:else}
          <div class="h-full min-h-0 flex-1 overflow-hidden">
            <KaraokeLyricsView fontSize={34} showHeaderControls={false} overVideo={fullscreenVideo} />
          </div>
        {/if}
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
      <NowPlayingOverflowMenu showAmbientToggle={false} />
    </div>
  </div>
{/if}

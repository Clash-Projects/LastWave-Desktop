<script lang="ts">
  import { toggleTrackLike } from '$src/app/trackActions';
  import { libraryStore } from '$src/state/library.svelte';
  import { formatDuration, playerStore } from '$src/state/player.svelte';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import AutoMixWaveform from '$src/ui/player_dock/AutoMixWaveform.svelte';
  import BestPartButton from '$src/ui/player_dock/BestPartButton.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import WaveSlider from '$src/ui/components/WaveSlider.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon, { type WaveIconName } from '$src/ui/theme/WaveIcon.svelte';
  import { immersiveState } from './immersive.svelte';

  let track = $derived(playerStore.currentTrack);
  let liked = $derived(track ? libraryStore.isLiked(track.id, track) : false);

  let seekDragSec = $state<number | null>(null);
  let position = $derived(seekDragSec ?? playerStore.positionSec);
  let duration = $derived(playerStore.durationSec);

  let volRatio = $derived(playerStore.muted ? 0 : Math.min(1, Math.max(0, playerStore.volume)));
  let volumeIcon = $derived<WaveIconName>(
    playerStore.muted || playerStore.volume === 0 ? 'volumeMute' : 'volume'
  );

  function pingControls() {
    immersiveState.ping();
  }
</script>

{#if track}
  <div class="pointer-events-none absolute inset-x-0 bottom-5 z-30 flex justify-center px-5">
    <BestPartButton />
    <div
      data-lw="immersive-player-dock"
      data-idle={immersiveState.controlsIdle}
      class="immersive-dock lw-player-controls"
      class:pointer-events-auto={!immersiveState.controlsIdle}
      onmousedown={(e) => {
        if ((e.target as HTMLElement | null)?.closest('button')) e.preventDefault();
      }}
      onpointermove={(e) => immersiveState.pingPointerMove(e)}
      onpointerdown={pingControls}
      onfocusin={pingControls}
    >
      <!-- Track identity + like -->
      <div class="immersive-dock-left">
        <Artwork
          src={track.artworkUrl}
          label={track.title}
          alt={`Cover art for ${track.title}`}
          size={36}
          radius={8}
        />
        <div class="min-w-0 flex-1">
          <div class="truncate text-[12.5px] font-semibold leading-tight text-[var(--lw-text-primary)]">
            {track.title}<ExplicitBadge {track} />
          </div>
          <div class="truncate text-[11px] leading-tight text-[var(--lw-text-secondary)]">
            <ArtistLine artists={track.artists} class="" />
          </div>
        </div>
        <button
          type="button"
          class="immersive-glyph"
          aria-label={liked ? 'Unlike' : 'Like'}
          use:waveTooltip={liked ? 'Unlike' : 'Like'}
          aria-pressed={liked}
          onclick={() => {
            pingControls();
            if (track) toggleTrackLike(track);
          }}
        >
          <WaveIcon name="heart" size={14} filled={liked} />
        </button>
      </div>

      <!-- Transport + Seekbar -->
      <div data-lw="player-controls" class="immersive-dock-center">
        <div class="immersive-transport">
          <button
            type="button"
            class="immersive-glyph"
            onclick={() => {
              pingControls();
              playerStore.toggleShuffle();
            }}
            use:waveTooltip={'Shuffle'}
            aria-label="Shuffle"
            aria-pressed={playerStore.shuffle}
          >
            <WaveIcon name="shuffle" size={14} />
          </button>

          <button
            type="button"
            class="immersive-glyph"
            onclick={() => {
              pingControls();
              playerStore.previous();
            }}
            use:waveTooltip={'Previous'}
            aria-label="Previous"
          >
            <WaveIcon name="prev" size={16} />
          </button>

          <button
            type="button"
            class="immersive-play"
            onclick={() => {
              pingControls();
              playerStore.togglePlay();
            }}
            use:waveTooltip={playerStore.isPlaying ? 'Pause (Space)' : 'Play (Space)'}
            aria-label={playerStore.isPlaying ? 'Pause' : 'Play'}
          >
            {#if playerStore.isBuffering}
              <span class="immersive-spinner" aria-hidden="true"></span>
            {:else}
              <WaveIcon name={playerStore.isPlaying ? 'pause' : 'play'} size={15} filled />
            {/if}
          </button>

          <button
            type="button"
            class="immersive-glyph"
            onclick={() => {
              pingControls();
              playerStore.next();
            }}
            use:waveTooltip={'Next'}
            aria-label="Next"
          >
            <WaveIcon name="next" size={16} />
          </button>

          <button
            type="button"
            class="immersive-glyph"
            onclick={() => {
              pingControls();
              playerStore.cycleRepeat();
            }}
            use:waveTooltip={`Repeat ${playerStore.repeat}`}
            aria-label={`Repeat ${playerStore.repeat}`}
            aria-pressed={playerStore.repeat !== 'off'}
          >
            <WaveIcon name={playerStore.repeat === 'one' ? 'repeatOne' : 'repeat'} size={14} />
          </button>
        </div>

        <div data-lw="player-seekbar" class="immersive-progress tabular-nums">
          <span class="lw-live-text immersive-time text-right">{formatDuration(position)}</span>
          <div
            role="group"
            class="relative min-w-0 flex-1"
            onpointercancel={() => (seekDragSec = null)}
            onfocusout={() => (seekDragSec = null)}
          >
            {#if !immersiveState.controlsIdle}
              <AutoMixWaveform scrubbing={seekDragSec !== null} />
            {/if}
            <WaveSlider
              value={position}
              min={0}
              max={duration > 0 ? duration : 100}
              step={0.5}
              disabled={duration <= 0}
              label="Seek track position"
              valuetext={formatDuration(position)}
              oninput={(val) => {
                pingControls();
                seekDragSec = val;
              }}
              onchange={(val) => {
                pingControls();
                seekDragSec = null;
                if (duration > 0) playerStore.seek(val);
              }}
            />
          </div>
          <span class="lw-live-text immersive-time">{duration > 0 ? formatDuration(duration) : '--:--'}</span>
        </div>
      </div>

      <!-- Volume -->
      <div class="immersive-dock-right">
        <button
          type="button"
          class="immersive-glyph"
          onclick={() => {
            pingControls();
            playerStore.toggleMute();
          }}
          use:waveTooltip={playerStore.muted ? 'Unmute' : 'Mute'}
          aria-label={playerStore.muted ? 'Unmute' : 'Mute'}
          aria-pressed={playerStore.muted}
        >
          <WaveIcon name={volumeIcon} size={15} />
        </button>
        <div class="w-[74px]">
          <WaveSlider
            value={Math.round(volRatio * 100)}
            min={0}
            max={100}
            step={1}
            label="Volume"
            valuetext={`${Math.round(volRatio * 100)}%`}
            oninput={(val) => {
              pingControls();
              playerStore.setVolume(val / 100);
            }}
          />
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  .immersive-dock {
    display: flex;
    width: min(760px, 100%);
    align-items: center;
    gap: 16px;
    padding: 8px 14px;
    border-radius: 16px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    background: rgba(20, 20, 24, 0.72);
    box-shadow: var(--lw-shadow-flyout);
    backdrop-filter: blur(28px) saturate(1.25);
    -webkit-backdrop-filter: blur(28px) saturate(1.25);
    color: var(--lw-text-primary);
    animation: immersive-dock-in var(--lw-motion-normal) var(--ease-wave) backwards;
  }

  @keyframes immersive-dock-in {
    from { opacity: 0; }
    to { opacity: 1; }
  }

  :global(:root[data-theme="light"]) .immersive-dock {
    background: rgba(245, 245, 247, 0.84);
    border-color: rgba(0, 0, 0, 0.1);
  }

  :global(:root:is([data-platform="linux"], [data-performance="true"], [data-haze-material="solid"]:not([data-glass="true"]))) .immersive-dock {
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
    background: rgba(24, 24, 28, 0.96);
    border-color: rgba(255, 255, 255, 0.14);
  }

  :global(:root[data-theme="light"]:is([data-platform="linux"], [data-performance="true"], [data-haze-material="solid"]:not([data-glass="true"]))) .immersive-dock {
    background: rgba(245, 245, 247, 0.96);
    border-color: rgba(0, 0, 0, 0.12);
  }

  :global(:root[data-theme="light"]:is([data-platform="linux"], [data-performance="true"], [data-haze-material="solid"]:not([data-glass="true"]))) :global(.lw-dark-stage) .immersive-dock {
    background: rgba(24, 24, 28, 0.96);
    border-color: rgba(255, 255, 255, 0.14);
  }

  .immersive-dock-left {
    display: flex;
    width: 196px;
    min-width: 0;
    flex-shrink: 0;
    align-items: center;
    gap: 10px;
  }

  .immersive-dock-center {
    display: flex;
    min-width: 0;
    flex: 1;
    flex-direction: column;
    align-items: center;
    gap: 2px;
  }

  .immersive-transport {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .immersive-progress {
    display: flex;
    width: 100%;
    align-items: center;
    gap: 8px;
  }

  .immersive-time {
    min-width: 34px;
    font-size: 11px;
    color: var(--lw-text-secondary);
  }

  .immersive-dock-right {
    display: flex;
    flex-shrink: 0;
    align-items: center;
    gap: 6px;
  }

  .immersive-glyph {
    display: inline-flex;
    height: 28px;
    width: 28px;
    flex-shrink: 0;
    cursor: pointer;
    align-items: center;
    justify-content: center;
    border-radius: 8px;
    color: var(--lw-text-secondary);
    transition:
      background-color var(--lw-motion-fast),
      color var(--lw-motion-fast),
      opacity var(--lw-motion-fast);
  }

  .immersive-glyph:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }

  .immersive-glyph:active {
    opacity: 0.78;
  }

  .immersive-glyph[aria-pressed="true"] {
    color: var(--lw-accent-ink);
  }

  .immersive-play {
    display: inline-flex;
    height: 32px;
    width: 32px;
    flex-shrink: 0;
    cursor: pointer;
    align-items: center;
    justify-content: center;
    border-radius: 9999px;
    background: #ffffff;
    color: #141418;
    transition: opacity var(--lw-motion-fast);
  }

  :global(:root[data-theme="light"]) :global(:not(.lw-dark-stage)) .immersive-dock .immersive-play {
    background: #141418;
    color: #ffffff;
  }

  .immersive-play:hover {
    opacity: 0.92;
  }

  .immersive-play:active {
    opacity: 0.8;
  }

  .immersive-spinner {
    height: 14px;
    width: 14px;
    border-radius: 9999px;
    border: 2px solid currentColor;
    border-top-color: transparent;
    animation: immersive-spin 0.7s linear infinite;
  }

  @keyframes immersive-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (max-width: 680px) {
    .immersive-dock-left,
    .immersive-dock-right {
      display: none;
    }
  }
</style>

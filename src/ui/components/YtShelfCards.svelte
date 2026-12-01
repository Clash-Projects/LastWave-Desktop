<script lang="ts">
  import { playTrackRadio } from '$src/app/trackActions';
  import type { HomeShelfItem } from '$src/state/types';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import { openHomeEntity } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  /** Card row of a YouTube Music shelf: video/track cards, then album, playlist and artist cards. */
  let { shelf }: { shelf: HomeShelfItem } = $props();
</script>

{#each shelf.trackCards as track (`card-${shelf.title}-${track.id}`)}
  <button
    type="button"
    onclick={() => playTrackRadio(track)}
    oncontextmenu={(e) => contextMenu.showForTrack(e, track)}
    class="group min-w-0 cursor-pointer text-left"
  >
    <div class="relative aspect-square overflow-hidden rounded-[12px] transition-all duration-[110ms] ease-[var(--ease-wave)] group-hover:scale-[1.03] group-hover:shadow-[var(--lw-shadow-lift)] group-active:scale-[0.97]">
      <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" alt={track.title} class="h-full w-full" radius={12} />
      <div class="absolute inset-0 flex items-center justify-center bg-gradient-to-b from-transparent to-black/55 opacity-0 transition-opacity duration-[110ms] group-hover:opacity-100">
        <div class="flex h-11 w-11 scale-75 items-center justify-center rounded-full bg-[var(--lw-accent)] text-[var(--lw-on-accent)] shadow-[0_4px_12px_rgba(0,0,0,0.4)] transition-transform duration-[110ms] group-hover:scale-100">
          <WaveIcon name="play" size={18} filled />
        </div>
      </div>
    </div>
    <div class="mt-2 w-0 min-w-full truncate text-[13px] font-semibold">{track.title}</div>
    <div class="w-0 min-w-full truncate text-[11.5px] text-[var(--lw-text-secondary)]">{track.artist}</div>
  </button>
{/each}

{#each shelf.entities as entity (`ent-${shelf.title}-${entity.id}`)}
  {#if entity.kind === 'artist'}
    <button
      type="button"
      onclick={() => openHomeEntity(entity)}
      class="group min-w-0 cursor-pointer text-center"
    >
      <div class="mx-auto aspect-square w-full max-w-[124px] transition-transform duration-[110ms] ease-[var(--ease-wave)] group-hover:scale-[1.03] group-active:scale-[0.97]">
        <Artwork src={entity.artworkUrl} label={entity.name} kind="artist" alt={entity.name} class="h-full w-full" circle shadow="lift" />
      </div>
      <div class="mt-2.5 truncate text-[13px] font-semibold">{entity.name}</div>
      <div class="truncate text-[11.5px] text-[var(--lw-text-tertiary)]">{entity.subtitle || 'Artist'}</div>
    </button>
  {:else}
    <button
      type="button"
      onclick={() => openHomeEntity(entity)}
      class="group min-w-0 cursor-pointer text-left"
    >
      <div class="relative aspect-square overflow-hidden rounded-[12px] transition-all duration-[110ms] ease-[var(--ease-wave)] group-hover:scale-[1.03] group-hover:shadow-[var(--lw-shadow-lift)] group-active:scale-[0.97]">
        <Artwork
          src={entity.artworkUrl}
          label={entity.name}
          artist={entity.subtitle}
          kind="album"
          upgrade={!entity.artworkUrl && entity.kind === 'album'}
          alt={entity.name}
          class="h-full w-full"
          radius={12}
        />
        <div class="absolute inset-0 flex items-center justify-center bg-gradient-to-b from-transparent to-black/55 opacity-0 transition-opacity duration-[110ms] group-hover:opacity-100">
          <div class="flex h-11 w-11 scale-75 items-center justify-center rounded-full bg-[var(--lw-accent)] text-[var(--lw-on-accent)] shadow-[0_4px_12px_rgba(0,0,0,0.4)] transition-transform duration-[110ms] group-hover:scale-100">
            <WaveIcon name="play" size={18} filled />
          </div>
        </div>
      </div>
      <div class="mt-2 truncate text-[13px] font-semibold">{entity.name}</div>
      <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{entity.subtitle}</div>
    </button>
  {/if}
{/each}

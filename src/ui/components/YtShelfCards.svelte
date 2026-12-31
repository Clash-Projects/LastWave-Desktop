<script lang="ts">
  import { onRowKey } from '$src/app/accessibility';
  import { playTrackRadio } from '$src/app/trackActions';
  import { mapYtAlbum } from '$src/state/library.svelte';
  import type { HomeShelfItem } from '$src/state/types';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import { contextMenu } from '$src/ui/components/contextMenuState.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import { openHomeEntity } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  /** Card row of a YouTube Music shelf: video/track cards, then album, playlist and artist cards. */
  let { shelf }: { shelf: HomeShelfItem } = $props();
</script>

{#each shelf.trackCards as track (`card-${shelf.title}-${track.id}`)}
  <div
    role="button"
    tabindex="0"
    onclick={() => playTrackRadio(track)}
    onkeydown={onRowKey(() => playTrackRadio(track))}
    oncontextmenu={(e) => contextMenu.showForTrack(e, track)}
    class="group min-w-0 cursor-pointer text-left"
  >
    <div class="relative aspect-square overflow-hidden rounded-[12px]">
      <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" alt={track.title} class="h-full w-full" radius={12} />
      <div class="absolute inset-0 flex items-center justify-center bg-gradient-to-b from-transparent to-black/55 opacity-0 transition-opacity duration-[110ms] group-hover:opacity-100">
        <div class="flex h-11 w-11 items-center justify-center rounded-full bg-[var(--lw-accent)] text-[var(--lw-on-accent)] shadow-[0_4px_12px_rgba(0,0,0,0.4)]">
          <WaveIcon name="play" size={18} filled />
        </div>
      </div>
    </div>
    <div class="mt-2 w-0 min-w-full truncate text-[13px] font-semibold">{track.title}<ExplicitBadge {track} /></div>
    <div class="w-0 min-w-full truncate text-[11.5px] text-[var(--lw-text-secondary)]"><ArtistLine artists={track.artists} class="" /></div>
  </div>
{/each}

{#each shelf.entities as entity (`ent-${shelf.title}-${entity.id}`)}
  {#if entity.kind === 'artist'}
    <button
      type="button"
      onclick={() => openHomeEntity(entity)}
      class="group min-w-0 cursor-pointer text-center"
    >
      <div class="mx-auto aspect-square w-full max-w-[124px]">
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
      oncontextmenu={(e) => entity.kind === 'album' && contextMenu.showForAlbum(e, mapYtAlbum(entity))}
    >
      <div class="relative aspect-square overflow-hidden rounded-[12px]">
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
          <div class="flex h-11 w-11 items-center justify-center rounded-full bg-[var(--lw-accent)] text-[var(--lw-on-accent)] shadow-[0_4px_12px_rgba(0,0,0,0.4)]">
            <WaveIcon name="play" size={18} filled />
          </div>
        </div>
      </div>
      <div class="mt-2 truncate text-[13px] font-semibold">{entity.name}</div>
      <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{entity.subtitle}</div>
    </button>
  {/if}
{/each}

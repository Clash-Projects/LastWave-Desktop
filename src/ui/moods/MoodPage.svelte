<script lang="ts">
  import { playTrackNow } from '$src/app/trackActions';
  import type { HomeShelfItem } from '$src/state/types';
  import { onRowKey } from '$src/app/accessibility';
  import ArtistLine from '$src/ui/components/ArtistLine.svelte';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import ExplicitBadge from '$src/ui/components/ExplicitBadge.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import DesktopTable from '$src/ui/components/DesktopTable.svelte';
  import Shelf from '$src/ui/components/Shelf.svelte';
  import States from '$src/ui/components/States.svelte';
  import { openHomeEntity } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { fetchMoodShelves, moodTint } from './moods';

  // The page YT Music opens for a mood chip, loaded from that chip's own browse endpoint.
  let { index, browseId, params, title }: { index: number; browseId: string; params: string; title: string } = $props();

  let shelves = $state<HomeShelfItem[] | null>(null);

  $effect(() => {
    const chip = { browseId, params };
    let current = true;
    shelves = null;
    void fetchMoodShelves(chip).then((list) => {
      if (current) shelves = list;
    });
    return () => {
      current = false;
    };
  });

  let allSongs = $derived((shelves ?? []).flatMap((s) => [...s.tracks, ...s.trackCards]));
</script>

<div class="w-full space-y-7 px-6 py-6 pb-12 md:px-8">
  <header class="mood-hero" style:--mood-tint={moodTint(index)}>
    <p class="text-[11px] font-bold tracking-[1px] text-white/70 uppercase">Mood</p>
    <h1 class="text-[34px] leading-tight font-bold tracking-[-0.6px] text-white">{title}</h1>
    {#if allSongs.length}
      <div class="mt-3">
        <Buttons variant="primary" size="sm" onclick={() => playTrackNow(allSongs[0], allSongs)}>
          <WaveIcon name="play" size={13} filled /> Play
        </Buttons>
      </div>
    {/if}
  </header>

  {#if shelves === null}
    <div class="space-y-3" role="status" aria-label={`Loading ${title}`}>
      <div class="lw-skeleton h-[18px] w-[180px] rounded-[6px]"></div>
      <div class="card-grid">
        {#each Array(6) as _, i (i)}<div class="lw-skeleton aspect-square rounded-[12px]"></div>{/each}
      </div>
    </div>
  {:else if shelves.length === 0}
    <States icon="music" title={`Couldn't load ${title}`} description="YouTube Music didn't return this page. Check your connection and try again." />
  {:else}
    {#each shelves as shelf, i (`${shelf.title}-${i}`)}
      <Shelf title={shelf.title} subtitle={shelf.subtitle}>
        {#if shelf.tracks.length}
          <DesktopTable tracks={shelf.tracks} showQuality={false} onPlay={(track) => playTrackNow(track, shelf.tracks)} />
        {/if}
        {#if shelf.trackCards.length || shelf.entities.length}
          <div class="card-grid">
            {#each shelf.trackCards as track (track.id)}
              <div role="button" tabindex="0" class="card" onclick={() => playTrackNow(track, shelf.trackCards)} onkeydown={onRowKey(() => playTrackNow(track, shelf.trackCards))}>
                <Artwork src={track.artworkUrl} label={track.title} artist={track.artist} kind="track" radius={10} class="aspect-square w-full" />
                <div class="mt-2 truncate text-[13px] font-semibold">{track.title}<ExplicitBadge {track} /></div>
                <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]"><ArtistLine artists={track.artists} class="" /></div>
              </div>
            {/each}
            {#each shelf.entities as entity (entity.id)}
              <button type="button" class="card" class:text-center={entity.kind === 'artist'} onclick={() => openHomeEntity(entity)}>
                <Artwork src={entity.artworkUrl} label={entity.name} kind={entity.kind === 'artist' ? 'artist' : 'album'} circle={entity.kind === 'artist'} radius={10} class="aspect-square w-full" />
                <div class="mt-2 truncate text-[13px] font-semibold">{entity.name}</div>
                <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{entity.subtitle}</div>
              </button>
            {/each}
          </div>
        {/if}
      </Shelf>
    {/each}
  {/if}
</div>

<style>
  .mood-hero {
    padding: 28px 26px 24px;
    border-radius: 18px;
    background:
      linear-gradient(180deg, rgb(255 255 255 / 10%), transparent 55%),
      linear-gradient(135deg, var(--mood-tint), color-mix(in srgb, var(--mood-tint) 35%, #000));
  }
  .card-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 14px;
  }
  .card {
    min-width: 0;
    padding: 6px;
    border-radius: 12px;
    cursor: pointer;
    text-align: left;
    transition: background-color var(--lw-motion-fast) ease;
  }
  .card:hover {
    background: var(--lw-wash-hover);
  }
</style>

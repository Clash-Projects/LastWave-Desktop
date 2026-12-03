import { setBoundedMap } from '$src/lib/boundedCache';
import { ipcInvoke } from '$src/lib/ipc';
import { mapYtShelf, type BackendYtHomeShelf } from '$src/state/library.svelte';
import type { HomeShelfItem } from '$src/state/types';

/** A YT Music home mood chip (Relax, Party, Focus...) and the browse endpoint it opens. */
export interface MoodChip {
  title: string;
  browseId: string;
  params: string;
}

export const MOOD_TILE_COUNT = 10;

// Chips carry no colour, so tiles take one from this fixed palette by position.
const TINTS = ['#C4466E', '#C48A1A', '#3A8A8A', '#C45A2A', '#4A5AC4', '#C43A3A', '#5A4AA8', '#2E8A5A', '#3A6AA8', '#7A4FC4'];

export function moodTint(index: number): string {
  return TINTS[index % TINTS.length];
}

let chipsPromise: Promise<MoodChip[]> | null = null;

export function clearMoodChipsCache(): void {
  chipsPromise = null;
  shelvesCache.clear();
}

export function fetchMoodChips(): Promise<MoodChip[]> {
  chipsPromise ??= ipcInvoke<MoodChip[]>('yt_mood_chips').then((chips) => {
    // YT puts a "Podcasts" chip first; it is not a mood and would push Focus off the grid.
    const list = (chips ?? []).filter((c) => !/^podcasts?$/i.test(c.title.trim())).slice(0, MOOD_TILE_COUNT);
    if (!list.length) chipsPromise = null; // offline or failed: try again next visit
    return list;
  });
  return chipsPromise;
}

const SHELVES_CACHE_LIMIT = 24;
const shelvesCache = new Map<string, Promise<HomeShelfItem[]>>();

/** The mood's own YT Music page; cached so the tile art and the opened page share one request. */
export function fetchMoodShelves(chip: Pick<MoodChip, 'browseId' | 'params'>): Promise<HomeShelfItem[]> {
  const key = `${chip.browseId}|${chip.params}`;
  let pending = shelvesCache.get(key);
  if (!pending) {
    pending = ipcInvoke<BackendYtHomeShelf[]>('yt_browse_shelves', {
      browseId: chip.browseId,
      params: chip.params,
    }).then((shelves) => {
      const mapped = (shelves ?? []).map(mapYtShelf);
      if (!mapped.length) shelvesCache.delete(key);
      return mapped;
    }).catch((err) => {
      shelvesCache.delete(key);
      throw err;
    });
    setBoundedMap(shelvesCache, key, pending, SHELVES_CACHE_LIMIT);
  }
  return pending;
}

/** Distinct cover art from a mood page, songs first, for the tile background. */
export function moodArtwork(shelves: HomeShelfItem[]): string[] {
  const urls = new Set<string>();
  for (const shelf of shelves) {
    for (const t of [...shelf.tracks, ...shelf.trackCards]) if (t.artworkUrl) urls.add(t.artworkUrl);
  }
  for (const shelf of shelves) for (const e of shelf.entities) if (e.artworkUrl) urls.add(e.artworkUrl);
  return [...urls];
}

export function moodPath(chip: MoodChip, index: number): string {
  return `/mood/${index}/${encodeURIComponent(chip.browseId)}/${encodeURIComponent(chip.params)}/${encodeURIComponent(chip.title)}`;
}

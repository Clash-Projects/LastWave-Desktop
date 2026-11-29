import type { HomeShelfItem } from '$src/state/types';

export interface HomeLayoutConfigItem {
  id: string;
  label: string;
  visible: boolean;
}

export type FallbackShelfId = 'quick_picks' | 'albums' | 'personal_mix' | 'recent_plays';

export type HomeRenderEntry =
  | { kind: 'yt'; shelf: HomeShelfItem }
  | { kind: 'fallback'; id: FallbackShelfId }
  | { kind: 'spotify' };

const FALLBACK_IDS = new Set<string>(['quick_picks', 'albums', 'personal_mix', 'recent_plays']);

export function classifyYtShelf(title: string): string | null {
  const normalized = title.trim();
  if (!normalized) return null;
  if (/\bquick\s*picks\b/i.test(normalized)) return 'quick_picks';
  if (/\b(listen again|keep listening|jump back in|forgotten fav|recently played)\b/i.test(normalized)) {
    return 'recent_plays';
  }
  if (/\b(new releases|new & notable|albums for you|recommended albums)\b/i.test(normalized)) {
    return 'albums';
  }
  if (/\b(mixed for you|personal mix|your mixes|made for you|endless)\b/i.test(normalized)) {
    return 'personal_mix';
  }
  if (/\b(moods|genres)\b/i.test(normalized)) return 'genres';
  return null;
}

export function buildOrderedHomeEntries(
  layout: HomeLayoutConfigItem[],
  ytShelves: HomeShelfItem[],
  spotifyConnected: boolean
): HomeRenderEntry[] {
  const entries: HomeRenderEntry[] = [];

  if (ytShelves.length > 0) {
    const grouped = new Map<string, HomeShelfItem[]>();
    const unmatched: HomeShelfItem[] = [];

    for (const shelf of ytShelves) {
      const id = classifyYtShelf(shelf.title);
      if (id) {
        const list = grouped.get(id);
        if (list) list.push(shelf);
        else grouped.set(id, [shelf]);
      } else {
        unmatched.push(shelf);
      }
    }

    const placedIds = new Set<string>();
    for (const item of layout) {
      placedIds.add(item.id);
      if (!item.visible) continue;
      if (item.id === 'spotify_home') {
        if (spotifyConnected) entries.push({ kind: 'spotify' });
        continue;
      }
      const matched = grouped.get(item.id);
      if (matched) {
        for (const shelf of matched) {
          entries.push({ kind: 'yt', shelf });
        }
      }
    }

    for (const [id, matched] of grouped) {
      if (placedIds.has(id)) continue;
      for (const shelf of matched) {
        entries.push({ kind: 'yt', shelf });
      }
    }

    for (const shelf of unmatched) {
      entries.push({ kind: 'yt', shelf });
    }

    return entries;
  }

  for (const item of layout) {
    if (!item.visible) continue;
    if (item.id === 'spotify_home') {
      if (spotifyConnected) entries.push({ kind: 'spotify' });
    } else if (FALLBACK_IDS.has(item.id)) {
      entries.push({ kind: 'fallback', id: item.id as FallbackShelfId });
    }
  }

  return entries;
}

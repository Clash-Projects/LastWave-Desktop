import type { Playlist, Track } from '$src/state/types';

export interface IndexedQueueTrack {
  queueIndex: number;
  track: Track;
}

export interface QueueSaveResult {
  playlist: Playlist;
  addedCount: number;
  totalCount: number;
  createdNew: boolean;
}

export interface QueuePlaylistStore {
  playlists: readonly Playlist[];
  trackById?: (id: string) => Track | undefined;
  createPlaylist: (name: string, description?: string) => Promise<Playlist | null>;
  addTracksToPlaylist: (playlistId: string, tracks: Track[]) => Promise<number | null>;
}

/** Normalized deduplication key matching Rust StoredTrack::key(). */
export function queueTrackKey(track: Pick<Track, 'title' | 'artist'>): string {
  return `${track.title.toLowerCase()}|${track.artist.toLowerCase()}`;
}

/** Deduplicates tracks by case-insensitive title|artist key, keeping queue order. */
export function dedupeQueueTracks(tracks: readonly Track[]): Track[] {
  const seen = new Set<string>();
  const out: Track[] = [];
  for (const track of tracks) {
    if (!track) continue;
    const key = queueTrackKey(track);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(track);
  }
  return out;
}

/** Filters upcoming tracks case-insensitively by title, artist, or album. */
export function filterUpcomingTracks(upcoming: IndexedQueueTrack[], query: string): IndexedQueueTrack[] {
  const q = query.trim().toLowerCase();
  if (!q) return upcoming;
  return upcoming.filter(({ track }) =>
    [track.title, track.artist, track.album].some((text) => (text ?? '').toLowerCase().includes(q))
  );
}

/** Returns user-editable local playlists (excludes Liked Songs and the scanned Local Music view). */
export function editableQueuePlaylists(playlists: readonly Playlist[]): Playlist[] {
  return playlists.filter(
    (p) =>
      p.source === 'local' &&
      p.id !== 'pl-liked' &&
      p.name.trim().toLowerCase() !== 'local music'
  );
}

/** Counts how many unique tracks in `tracks` are not already in `playlist`. */
export function countNewTracksForPlaylist(
  playlist: Playlist,
  tracks: readonly Track[],
  resolveTrack?: (id: string) => Track | undefined
): number {
  const seen = new Set<string>();
  for (const id of playlist.trackIds) {
    const existing = resolveTrack?.(id);
    seen.add(existing ? queueTrackKey(existing) : id);
  }
  let added = 0;
  for (const track of tracks) {
    const key = queueTrackKey(track);
    if (seen.has(key) || seen.has(track.id)) continue;
    seen.add(key);
    added += 1;
  }
  return added;
}

/** Generates a non-colliding playlist title so new queue playlists never overwrite or clash with reserved ones. */
export function uniqueQueuePlaylistTitle(desired: string, existing: readonly Playlist[]): string {
  const base = desired.trim() || 'Queue Mix';
  const taken = new Set<string>(['liked songs', 'liked music', 'local music']);
  for (const p of existing) {
    const lower = p.name.trim().toLowerCase();
    if (lower) taken.add(lower);
  }
  if (!taken.has(base.toLowerCase())) return base;
  let n = 2;
  while (taken.has(`${base} (${n})`.toLowerCase())) {
    n += 1;
  }
  return `${base} (${n})`;
}

/** Creates a new custom playlist populated with deduplicated tracks. */
export async function saveQueueToNewPlaylist(
  store: QueuePlaylistStore,
  tracks: readonly Track[],
  title: string
): Promise<QueueSaveResult | null> {
  const deduped = dedupeQueueTracks(tracks);
  if (deduped.length === 0) return null;
  const finalTitle = uniqueQueuePlaylistTitle(title, store.playlists);
  const created = await store.createPlaylist(finalTitle);
  if (!created) return null;
  const added = await store.addTracksToPlaylist(created.id, deduped);
  if (added === null) return null;
  const updated = store.playlists.find((p) => p.id === created.id) ?? created;
  return {
    playlist: updated,
    addedCount: added,
    totalCount: deduped.length,
    createdNew: true,
  };
}

/** Appends only non-duplicate tracks from `tracks` into an existing playlist. */
export async function addQueueToExistingPlaylist(
  store: QueuePlaylistStore,
  target: Playlist,
  tracks: readonly Track[]
): Promise<QueueSaveResult | null> {
  const deduped = dedupeQueueTracks(tracks);
  if (deduped.length === 0) return null;
  const added = await store.addTracksToPlaylist(target.id, deduped);
  if (added === null) return null;
  const updated = store.playlists.find((p) => p.id === target.id) ?? target;
  return {
    playlist: updated,
    addedCount: added,
    totalCount: deduped.length,
    createdNew: false,
  };
}

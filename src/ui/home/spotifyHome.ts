import { ipcInvoke } from '../../lib/ipc.ts';

export interface SpotifyHomeItem {
  kind: string;
  id: string;
  name: string;
  subtitle: string;
  artworkUrl: string;
}

interface SpotifyHomeSection {
  title: string;
  items: SpotifyHomeItem[];
}

interface SpotifyTrackRow {
  name: string;
  artist: string;
  album: string;
  artworkUrl: string;
  durationSeconds: number;
}

export interface SpotifyHomeFeed {
  sections: SpotifyHomeSection[];
  playlist?: SpotifyHomeItem;
  tracks: Promise<SpotifyTrackRow[]>;
}

// Reuse the feed only for this Spotify sign-in, including requests still in flight.
let cached: Promise<SpotifyHomeFeed | null> | undefined;

export function clearSpotifyHome() {
  cached = undefined;
}

async function playlistTracks(id: string): Promise<SpotifyTrackRow[]> {
  const result = await ipcInvoke<{ tracks: SpotifyTrackRow[] }>('spotify_playlist', { id });
  return result?.tracks.filter((row) => row.name.trim() && row.artist.trim()) ?? [];
}

export function loadSpotifyHome(): Promise<SpotifyHomeFeed | null> {
  if (cached) return cached;
  const request: Promise<SpotifyHomeFeed | null> = ipcInvoke<SpotifyHomeSection[]>('spotify_home').then((rows) => {
    if (cached !== request) return null;
    const sections = rows?.filter((section) => section.items.length) ?? [];
    if (!sections.length) {
      clearSpotifyHome();
      return null;
    }
    // Respect Spotify's order and fetch at most one playlist. Shelves can render immediately.
    const playlist = sections.flatMap((section) => section.items)
      .find((item) => item.kind === 'playlist' && item.id.trim());
    return { sections, playlist, tracks: playlist ? playlistTracks(playlist.id) : Promise.resolve([]) };
  });
  cached = request;
  return request;
}

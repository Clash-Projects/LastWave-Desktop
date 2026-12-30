import { splitArtistNames } from '../../lib/artistNames.ts';
import type { Track } from '$src/state/types';

export interface SpotifyTrackRow {
  name: string;
  artist: string;
  album: string;
  artworkUrl: string;
  durationSeconds: number;
}

function recordingKey(title: string, artist: string, album: string, seconds: number): string {
  // Spotify reports whole seconds. Keep the album and runtime to distinguish edits and live versions.
  return JSON.stringify([
    title.trim().toLowerCase(), artist.trim().toLowerCase(), album.trim().toLowerCase(), Math.floor(seconds),
  ]);
}

export function spotifyPlaylistTracks(rows: readonly SpotifyTrackRow[], library: readonly Track[]): Track[] {
  const recordings = new Map<string, Track | null>();
  for (const track of library) {
    if (track.isPodcast || (!track.videoId && !track.localPath)) continue;
    if (!track.title.trim() || !track.artist.trim() || !track.album.trim() || track.durationSec < 1) continue;
    const key = recordingKey(track.title, track.artist, track.album, track.durationSec);
    // Multiple sources are ambiguous. Leave those rows for the normal playback resolver.
    recordings.set(key, recordings.has(key) ? null : track);
  }

  return rows.map((row): Track => {
    const key = recordingKey(row.name, row.artist, row.album, row.durationSeconds);
    return recordings.get(key) ?? {
      id: 'sp:' + key,
      videoId: '',
      title: row.name,
      artist: row.artist,
      artists: splitArtistNames(row.artist),
      album: row.album,
      durationSec: row.durationSeconds,
      artworkUrl: row.artworkUrl,
      accentColor: '#1db954',
      qualityTier: 'high',
      sampleRateHz: 48000,
      bitDepth: 16,
      codec: 'OPUS',
      bitrateKbps: 256,
    };
  });
}

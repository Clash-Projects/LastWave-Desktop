import type { Track } from '$src/state/types';

type Song = Pick<Track, 'title' | 'artist' | 'videoId'> & { durationSec?: number; durationSeconds?: number };
type SearchSongs = (query: string) => Promise<Song[] | null>;

const latin: Record<string, string> = {
  а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'jo', ж: 'zh', з: 'z', и: 'i', й: 'j',
  к: 'k', л: 'l', м: 'm', н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f',
  х: 'kh', ц: 'ts', ч: 'ch', ш: 'sh', щ: 'shch', ъ: '', ы: 'y', ь: '', э: 'e', ю: 'ju', я: 'ja',
};

function normalize(text: string): string {
  return text.toLowerCase().trim().replace(/\s+/g, ' ');
}

// Both "tebja" and "tebya" occur in music catalogs. Keep Latin names like JONY intact.
function spellings(text: string): string[] {
  const original = normalize(text);
  return ['j', 'y'].map((glide) => original.replace(/[а-яё]/g, (letter) => latin[letter].replace('j', glide)));
}

/** Resolve only the requested Spotify song, never search every row on playlist load. */
export function resolveSpotifyTrack(
  track: Track,
  library: readonly Track[],
  search: SearchSongs,
  queue: readonly Track[] = [],
): Track | Promise<Track> {
  if (track.videoId || track.localPath || !/[а-яё]/i.test(track.title + track.artist)) return track;
  if (!Number.isFinite(track.durationSec) || track.durationSec <= 0) return track;
  const titles = spellings(track.title);
  const artists = spellings(track.artist);
  if (!titles[0] || !artists[0]) return track;

  function match(songs: readonly Song[]): Track | undefined {
    let videoId = '';
    for (const song of songs) {
      const duration = song.durationSec ?? song.durationSeconds ?? 0;
      if (!song.videoId || duration <= 0 || Math.abs(duration - track.durationSec) > 3) continue;
      if (!titles.includes(normalize(song.title)) || !artists.includes(normalize(song.artist))) continue;
      if (videoId && videoId !== song.videoId) return track;
      videoId = song.videoId;
    }
    if (!videoId) return undefined;
    // The player locates the starting row by ID. Another spelling may already use this video.
    const id = queue.some((item) => item.id === videoId) ? track.id : videoId;
    return { ...track, id, videoId };
  }

  const known = match(library);
  if (known) return known;

  // A slow search must still let the normal playback resolver try the original metadata.
  let timer: ReturnType<typeof setTimeout>;
  const timeout = new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), 2500); });
  return Promise.race([search(titles[0] + ' ' + artists[0]), timeout])
    .then((songs) => match(songs ?? []) ?? track)
    .finally(() => clearTimeout(timer));
}

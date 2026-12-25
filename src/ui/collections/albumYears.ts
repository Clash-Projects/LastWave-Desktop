import { setBoundedMap } from '../../lib/boundedCache.ts';

export interface AlbumYear {
  title: string;
  year: number;
}

const EDITION =
  /\s*[([][^)\]]*\b(?:remaster(?:ed)?|deluxe|editions?|versions?|expanded|bonus|mono|stereo|anniversary|reissue|\d+\s*bit)\b[^)\]]*[)\]]/gi;

/** The same album whatever its reissue: "Kind of Blue (Legacy Edition)" and "Kind Of Blue" match. */
export function albumYearKey(title: string): string {
  return title
    .replace(EDITION, '')
    .replace(/\s[-–]\s(?:single|ep)$/i, '')
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .replace(/&/g, 'and')
    .replace(/[^\p{L}\p{N}]+/gu, '');
}

const ARCHIVE_TITLE = /\b(?:live|concerts?|sessions?|record(?:ed|ings?)|remaster(?:ed)?|best of|complete|anthology|collection)\b/i;

/** Year named by a live, session or compilation title, e.g. "Copenhagen Live 1969" or "Miles '56 (Remastered)". */
function yearInTitle(title: string, before: number): number {
  if (!ARCHIVE_TITLE.test(title) || /^\d{4}$/.test(title.replace(/\s*[([].*$/, '').trim())) return 0;
  const years = [...title.matchAll(/\b(19\d{2}|20\d{2})\b|['’](\d{2})\b/g)]
    .map((match) => Number(match[1] ?? `19${match[2]}`))
    .filter((year) => year < before);
  return years.length ? Math.max(...years) : 0;
}

/**
 * YouTube dates a re-uploaded album by its upload. The earliest iTunes release of the same title,
 * or the year in an archive title, is the one listeners expect. Never later than YouTube's own.
 */
export function originalAlbumYear(title: string, year: number, known: readonly AlbumYear[]): number {
  const key = albumYearKey(title);
  const years = known.filter((album) => key && albumYearKey(album.title) === key).map((album) => album.year);
  if (year) years.push(year);
  if (!years.length) return 0;
  const earliest = Math.min(...years);
  return yearInTitle(title, earliest) || earliest;
}

const cache = new Map<string, Promise<AlbumYear[]>>();

/** Every album year iTunes has for an artist; `titles` tell apart artists who share a name. */
export function loadAlbumYears(
  artist: string,
  titles: string[],
  invoke: (command: string, args: Record<string, unknown>) => Promise<AlbumYear[] | null>,
): Promise<AlbumYear[]> {
  const key = artist.trim().toLowerCase();
  let years = cache.get(key);
  if (!years) {
    years = invoke('artwork_lookup_album_years', { artist, trackTitles: titles }).then((found) => {
      if (!found?.length) cache.delete(key);
      return found ?? [];
    });
    setBoundedMap(cache, key, years, 60);
  }
  return years;
}

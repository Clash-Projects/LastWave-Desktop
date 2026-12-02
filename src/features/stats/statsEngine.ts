/**
 * On-device listening analytics. Everything is computed from the local play log
 * (`stats_play_log`); nothing is sent anywhere.
 *
 * Times are unix seconds. Day numbers are local calendar days since 1970-01-01, so
 * "today", streaks, heatmaps and hour-of-day all follow the user's clock (DST-safe:
 * the offset is taken per play).
 */

export interface PlayLog {
  tracks: [string, string, string][];
  track: number[];
  at: number[];
  dur: number[];
  /** Per-track artist credits split by the backend's artist parser. */
  artists?: string[][];
}

export type PeriodId = 'today' | '7d' | '30d' | '90d' | '365d' | 'all';

export const PERIODS: ReadonlyArray<{ id: PeriodId; label: string; short: string; days: number | null }> = [
  { id: 'today', label: 'Today', short: 'today', days: 1 },
  { id: '7d', label: '7 Days', short: '7d', days: 7 },
  { id: '30d', label: '30 Days', short: '30d', days: 30 },
  { id: '90d', label: '90 Days', short: '90d', days: 90 },
  { id: '365d', label: '12 Months', short: '12mo', days: 365 },
  { id: 'all', label: 'All Time', short: 'all time', days: null },
];

/** Track length used when an old play has no recorded duration (matches the Flutter app). */
export const FALLBACK_SEC = 210;
/** A pause longer than this between plays starts a new listening session. */
export const SESSION_GAP_SEC = 20 * 60;

const DAY = 86400;

/** Precomputed per-play calendar fields, built once per log load. */
export interface IndexedLog {
  log: PlayLog;
  day: Int32Array;
  hour: Uint8Array;
  /** 0 = Monday … 6 = Sunday */
  weekday: Uint8Array;
  /** Per-track artists split into individual credits. */
  trackArtists: string[][];
  /** First play index of every track / artist / album key across the whole log. */
  firstTrackPlay: Int32Array;
  firstArtistDay: Map<string, number>;
  firstAlbumDay: Map<string, number>;
  todayDay: number;
}

export function localDay(atSec: number): number {
  const offsetSec = -new Date(atSec * 1000).getTimezoneOffset() * 60;
  return Math.floor((atSec + offsetSec) / DAY);
}

export function dayToDate(day: number): Date {
  // Noon avoids DST edges when turning a local day number back into a Date.
  const utcNoon = new Date(day * DAY * 1000 + 12 * 3600 * 1000);
  return new Date(utcNoon.getUTCFullYear(), utcNoon.getUTCMonth(), utcNoon.getUTCDate(), 12);
}

export function dayKey(day: number): string {
  const d = dayToDate(day);
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  return `${d.getFullYear()}-${m}-${dd}`;
}

const CREDIT_SPLIT = /\s*(?:,|;|\s&\s|\s\+\s|\s(?:feat\.?|ft\.?|featuring|with|x|vs\.?)\s)\s*/i;

export function splitArtists(credit: string): string[] {
  const parts = credit
    .split(CREDIT_SPLIT)
    .map((p) => p.replace(/[()[\]]/g, '').trim())
    .filter(Boolean);
  return parts.length ? [...new Set(parts)] : credit.trim() ? [credit.trim()] : [];
}

const albumKey = (album: string, artist: string) => `${album.toLowerCase()}\u0000${artist.toLowerCase()}`;

export function indexLog(log: PlayLog, nowSec = Date.now() / 1000): IndexedLog {
  const n = log.at.length;
  const day = new Int32Array(n);
  const hour = new Uint8Array(n);
  const weekday = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    const at = log.at[i];
    const offsetSec = -new Date(at * 1000).getTimezoneOffset() * 60;
    const local = at + offsetSec;
    const d = Math.floor(local / DAY);
    day[i] = d;
    hour[i] = Math.floor((local - d * DAY) / 3600);
    weekday[i] = (d + 3) % 7; // 1970-01-01 was a Thursday
  }
  const trackArtists = log.tracks.map(([, artist], t) => {
    const credits = log.artists?.[t];
    return credits && credits.length ? credits : splitArtists(artist);
  });
  const firstTrackPlay = new Int32Array(log.tracks.length).fill(-1);
  const firstArtistDay = new Map<string, number>();
  const firstAlbumDay = new Map<string, number>();
  for (let i = 0; i < n; i++) {
    const t = log.track[i];
    if (firstTrackPlay[t] < 0) firstTrackPlay[t] = i;
    for (const a of trackArtists[t]) if (!firstArtistDay.has(a)) firstArtistDay.set(a, day[i]);
    const [, artist, album] = log.tracks[t];
    if (album) {
      const k = albumKey(album, artist);
      if (!firstAlbumDay.has(k)) firstAlbumDay.set(k, day[i]);
    }
  }
  return { log, day, hour, weekday, trackArtists, firstTrackPlay, firstArtistDay, firstAlbumDay, todayDay: localDay(nowSec) };
}

/** Inclusive local-day range. */
export interface DayRange {
  from: number;
  to: number;
}

export function periodRange(idx: IndexedLog, period: PeriodId): { range: DayRange; prev: DayRange | null } {
  const days = PERIODS.find((p) => p.id === period)?.days ?? null;
  const to = idx.todayDay;
  if (days == null) {
    const from = idx.log.at.length ? idx.day[0] : to;
    return { range: { from, to }, prev: null };
  }
  const from = to - days + 1;
  return { range: { from, to }, prev: { from: from - days, to: from - 1 } };
}

export interface RankedItem {
  key: string;
  name: string;
  artist: string;
  album: string;
  plays: number;
  seconds: number;
  share: number;
  rank: number;
  /** Rank in the previous period; null = not ranked there (new entry). */
  prevRank: number | null;
  firstDay: number;
  lastAt: number;
  isNew: boolean;
}

export interface Session {
  start: number;
  end: number;
  plays: number;
}

export interface Totals {
  plays: number;
  seconds: number;
  estimated: boolean;
  tracks: number;
  artists: number;
  albums: number;
  activeDays: number;
}

export interface TimelineBucket {
  label: string;
  title: string;
  from: number;
  to: number;
  plays: number;
  seconds: number;
}

export interface StatsResult {
  range: DayRange;
  prev: DayRange | null;
  totals: Totals;
  prevTotals: Totals | null;
  avgSecondsPerActiveDay: number;
  currentStreak: number;
  longestStreak: { days: number; endDay: number };
  sessions: { count: number; avgSeconds: number; longest: Session | null };
  hourly: number[];
  /** weekdayHour[weekday][hour] = plays */
  weekdayHour: number[][];
  weekdayTotals: number[];
  peakHour: number;
  busiestWeekday: number;
  biggestDay: { day: number; plays: number; seconds: number } | null;
  timeline: { unit: 'hour' | 'day' | 'week' | 'month'; buckets: TimelineBucket[] };
  topTracks: RankedItem[];
  topArtists: RankedItem[];
  topAlbums: RankedItem[];
  newArtists: RankedItem[];
  newTracksCount: number;
  onRepeat: { name: string; artist: string; run: number; day: number } | null;
  topArtistShare: number;
  top10ArtistShare: number;
  firstDayEver: number | null;
  /** Play indices in the range, newest first. */
  history: number[];
}

const secondsOf = (dur: number) => (dur > 0 ? dur : FALLBACK_SEC);

function indicesIn(idx: IndexedLog, r: DayRange): [number, number] {
  // Plays are sorted by time, so days are non-decreasing: binary search both ends.
  const lo = lowerBound(idx.day, r.from);
  const hi = lowerBound(idx.day, r.to + 1);
  return [lo, hi];
}

function lowerBound(arr: Int32Array, value: number): number {
  let lo = 0;
  let hi = arr.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (arr[mid] < value) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

interface Agg {
  name: string;
  artist: string;
  album: string;
  plays: number;
  seconds: number;
  lastAt: number;
  firstDay: number;
}

function aggregate(idx: IndexedLog, lo: number, hi: number) {
  const { log } = idx;
  const tracks = new Map<string, Agg>();
  const artists = new Map<string, Agg>();
  const albums = new Map<string, Agg>();
  let seconds = 0;
  let estimated = false;
  const days = new Set<number>();
  for (let i = lo; i < hi; i++) {
    const t = log.track[i];
    const [title, artist, album] = log.tracks[t];
    const sec = secondsOf(log.dur[i]);
    if (log.dur[i] <= 0) estimated = true;
    seconds += sec;
    days.add(idx.day[i]);
    const at = log.at[i];
    const firstPlay = idx.firstTrackPlay[t];
    const tk = `${title.toLowerCase()}\u0000${artist.toLowerCase()}`;
    bump(tracks, tk, title, artist, album, sec, at, idx.day[firstPlay]);
    for (const a of idx.trackArtists[t]) bump(artists, a.toLowerCase(), a, a, '', sec, at, idx.firstArtistDay.get(a) ?? idx.day[i]);
    if (album) {
      const k = albumKey(album, artist);
      bump(albums, k, album, artist, album, sec, at, idx.firstAlbumDay.get(k) ?? idx.day[i]);
    }
  }
  const totals: Totals = {
    plays: hi - lo,
    seconds,
    estimated,
    tracks: tracks.size,
    artists: artists.size,
    albums: albums.size,
    activeDays: days.size,
  };
  return { totals, tracks, artists, albums };
}

function bump(map: Map<string, Agg>, key: string, name: string, artist: string, album: string, sec: number, at: number, firstDay: number) {
  const cur = map.get(key);
  if (cur) {
    cur.plays++;
    cur.seconds += sec;
    if (at > cur.lastAt) cur.lastAt = at;
  } else {
    map.set(key, { name, artist, album, plays: 1, seconds: sec, lastAt: at, firstDay });
  }
}

const byPlays = (a: [string, Agg], b: [string, Agg]) => b[1].plays - a[1].plays || b[1].seconds - a[1].seconds || b[1].lastAt - a[1].lastAt;

function rank(map: Map<string, Agg>, totalPlays: number, prev: Map<string, number> | null, range: DayRange, limit = 500): RankedItem[] {
  return [...map.entries()]
    .sort(byPlays)
    .slice(0, limit)
    .map(([key, a], i) => ({
      key,
      name: a.name,
      artist: a.artist,
      album: a.album,
      plays: a.plays,
      seconds: a.seconds,
      share: totalPlays ? a.plays / totalPlays : 0,
      rank: i + 1,
      prevRank: prev?.get(key) ?? null,
      firstDay: a.firstDay,
      lastAt: a.lastAt,
      isNew: a.firstDay >= range.from,
    }));
}

function rankMap(map: Map<string, Agg>): Map<string, number> {
  const out = new Map<string, number>();
  [...map.entries()].sort(byPlays).forEach(([k], i) => out.set(k, i + 1));
  return out;
}

export function streaks(activeDays: Set<number>, today: number) {
  let current = 0;
  let cursor = activeDays.has(today) ? today : today - 1;
  while (activeDays.has(cursor)) {
    current++;
    cursor--;
  }
  let longest = 0;
  let longestEnd = today;
  const sorted = [...activeDays].sort((a, b) => a - b);
  let run = 0;
  for (let i = 0; i < sorted.length; i++) {
    run = i > 0 && sorted[i] === sorted[i - 1] + 1 ? run + 1 : 1;
    if (run > longest) {
      longest = run;
      longestEnd = sorted[i];
    }
  }
  return { current, longest: { days: longest, endDay: longestEnd } };
}

export function sessionsOf(log: PlayLog, lo: number, hi: number) {
  let count = 0;
  let total = 0;
  let longest: Session | null = null;
  let cur: Session | null = null;
  for (let i = lo; i < hi; i++) {
    const start = log.at[i];
    const end = start + secondsOf(log.dur[i]);
    if (cur && start - cur.end <= SESSION_GAP_SEC) {
      cur.end = Math.max(cur.end, end);
      cur.plays++;
    } else {
      if (cur) {
        count++;
        total += cur.end - cur.start;
        if (!longest || cur.end - cur.start > longest.end - longest.start) longest = cur;
      }
      cur = { start, end, plays: 1 };
    }
  }
  if (cur) {
    count++;
    total += cur.end - cur.start;
    if (!longest || cur.end - cur.start > longest.end - longest.start) longest = cur;
  }
  return { count, avgSeconds: count ? total / count : 0, longest };
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
export const WEEKDAY_NAMES = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

function buildTimeline(idx: IndexedLog, lo: number, hi: number, range: DayRange) {
  const span = range.to - range.from + 1;
  const { log } = idx;
  if (span <= 1) {
    const buckets: TimelineBucket[] = Array.from({ length: 24 }, (_, h) => ({
      label: h % 6 === 0 ? formatHourShort(h) : '',
      title: `${formatHour(h)} – ${formatHour((h + 1) % 24)}`,
      from: h,
      to: h,
      plays: 0,
      seconds: 0,
    }));
    for (let i = lo; i < hi; i++) {
      const b = buckets[idx.hour[i]];
      b.plays++;
      b.seconds += secondsOf(log.dur[i]);
    }
    return { unit: 'hour' as const, buckets };
  }
  if (span <= 92) {
    const buckets: TimelineBucket[] = [];
    for (let d = range.from; d <= range.to; d++) {
      const date = dayToDate(d);
      buckets.push({
        label: span <= 7 ? `${WEEKDAYS[(d + 3) % 7]} ${date.getDate()}` : `${date.getDate()}`,
        title: date.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' }),
        from: d,
        to: d,
        plays: 0,
        seconds: 0,
      });
    }
    for (let i = lo; i < hi; i++) {
      const b = buckets[idx.day[i] - range.from];
      if (!b) continue;
      b.plays++;
      b.seconds += secondsOf(log.dur[i]);
    }
    return { unit: 'day' as const, buckets };
  }
  if (span <= 400) {
    // Weeks starting Monday.
    const firstMonday = range.from - ((range.from + 3) % 7);
    const buckets: TimelineBucket[] = [];
    for (let d = firstMonday; d <= range.to; d += 7) {
      const date = dayToDate(d);
      buckets.push({
        label: `${MONTHS[date.getMonth()]} ${date.getDate()}`,
        title: `Week of ${date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}`,
        from: Math.max(d, range.from),
        to: Math.min(d + 6, range.to),
        plays: 0,
        seconds: 0,
      });
    }
    for (let i = lo; i < hi; i++) {
      const b = buckets[Math.floor((idx.day[i] - firstMonday) / 7)];
      if (!b) continue;
      b.plays++;
      b.seconds += secondsOf(log.dur[i]);
    }
    return { unit: 'week' as const, buckets };
  }
  const start = dayToDate(range.from);
  const end = dayToDate(range.to);
  const buckets: TimelineBucket[] = [];
  const monthIndex = new Map<string, TimelineBucket>();
  for (let y = start.getFullYear(), m = start.getMonth(); y < end.getFullYear() || (y === end.getFullYear() && m <= end.getMonth()); m === 11 ? (y++, (m = 0)) : m++) {
    const b: TimelineBucket = {
      label: m === 0 || buckets.length === 0 ? `${MONTHS[m]} ${String(y).slice(2)}` : MONTHS[m],
      title: `${MONTHS[m]} ${y}`,
      from: localDay(new Date(y, m, 1, 12).getTime() / 1000),
      to: localDay(new Date(y, m + 1, 0, 12).getTime() / 1000),
      plays: 0,
      seconds: 0,
    };
    buckets.push(b);
    monthIndex.set(`${y}-${m}`, b);
  }
  for (let i = lo; i < hi; i++) {
    const date = dayToDate(idx.day[i]);
    const b = monthIndex.get(`${date.getFullYear()}-${date.getMonth()}`);
    if (!b) continue;
    b.plays++;
    b.seconds += secondsOf(log.dur[i]);
  }
  return { unit: 'month' as const, buckets };
}

export function computeStats(idx: IndexedLog, period: PeriodId): StatsResult {
  const { log } = idx;
  const { range, prev } = periodRange(idx, period);
  const [lo, hi] = indicesIn(idx, range);
  const cur = aggregate(idx, lo, hi);
  let prevAgg: ReturnType<typeof aggregate> | null = null;
  if (prev) {
    const [plo, phi] = indicesIn(idx, prev);
    prevAgg = aggregate(idx, plo, phi);
  }

  const hourly = new Array<number>(24).fill(0);
  const weekdayHour = Array.from({ length: 7 }, () => new Array<number>(24).fill(0));
  const weekdayTotals = new Array<number>(7).fill(0);
  const perDay = new Map<number, { plays: number; seconds: number }>();
  let repeat: StatsResult['onRepeat'] = null;
  let run = 0;
  for (let i = lo; i < hi; i++) {
    hourly[idx.hour[i]]++;
    weekdayHour[idx.weekday[i]][idx.hour[i]]++;
    weekdayTotals[idx.weekday[i]]++;
    const d = perDay.get(idx.day[i]) ?? { plays: 0, seconds: 0 };
    d.plays++;
    d.seconds += secondsOf(log.dur[i]);
    perDay.set(idx.day[i], d);
    run = i > lo && log.track[i] === log.track[i - 1] ? run + 1 : 1;
    if (run >= 2 && (!repeat || run > repeat.run)) {
      const [name, artist] = log.tracks[log.track[i]];
      repeat = { name, artist, run, day: idx.day[i] };
    }
  }

  let peakHour = -1;
  hourly.forEach((c, h) => {
    if (c > 0 && (peakHour < 0 || c > hourly[peakHour])) peakHour = h;
  });
  let busiestWeekday = -1;
  weekdayTotals.forEach((c, w) => {
    if (c > 0 && (busiestWeekday < 0 || c > weekdayTotals[busiestWeekday])) busiestWeekday = w;
  });
  let biggestDay: StatsResult['biggestDay'] = null;
  for (const [day, v] of perDay) {
    if (!biggestDay || v.plays > biggestDay.plays) biggestDay = { day, ...v };
  }

  const allActive = new Set<number>(idx.day);
  const { current, longest } = streaks(allActive, idx.todayDay);

  const topArtists = rank(cur.artists, cur.totals.plays, prevAgg ? rankMap(prevAgg.artists) : null, range);
  const newArtists = topArtists.filter((a) => a.isNew && prev);
  let newTracksCount = 0;
  if (prev) for (const a of cur.tracks.values()) if (a.firstDay >= range.from) newTracksCount++;

  const history: number[] = [];
  for (let i = hi - 1; i >= lo; i--) history.push(i);

  const totalArtistPlays = topArtists.reduce((s, a) => s + a.plays, 0);
  return {
    range,
    prev,
    totals: cur.totals,
    prevTotals: prevAgg?.totals ?? null,
    avgSecondsPerActiveDay: cur.totals.activeDays ? cur.totals.seconds / cur.totals.activeDays : 0,
    currentStreak: current,
    longestStreak: longest,
    sessions: sessionsOf(log, lo, hi),
    hourly,
    weekdayHour,
    weekdayTotals,
    peakHour,
    busiestWeekday,
    biggestDay,
    timeline: buildTimeline(idx, lo, hi, range),
    topTracks: rank(cur.tracks, cur.totals.plays, prevAgg ? rankMap(prevAgg.tracks) : null, range),
    topArtists,
    topAlbums: rank(cur.albums, cur.totals.plays, prevAgg ? rankMap(prevAgg.albums) : null, range),
    newArtists,
    newTracksCount,
    onRepeat: repeat,
    topArtistShare: totalArtistPlays ? (topArtists[0]?.plays ?? 0) / totalArtistPlays : 0,
    top10ArtistShare: totalArtistPlays ? topArtists.slice(0, 10).reduce((s, a) => s + a.plays, 0) / totalArtistPlays : 0,
    firstDayEver: log.at.length ? idx.day[0] : null,
    history,
  };
}

/** Plays per local day for the last `weeks` weeks (calendar heatmap), Monday-aligned. */
export function calendar(idx: IndexedLog, weeks = 53) {
  const lastMonday = idx.todayDay - ((idx.todayDay + 3) % 7);
  const from = lastMonday - (weeks - 1) * 7;
  const counts = new Map<number, number>();
  const lo = lowerBound(idx.day, from);
  for (let i = lo; i < idx.day.length; i++) counts.set(idx.day[i], (counts.get(idx.day[i]) ?? 0) + 1);
  const columns: { day: number; plays: number; future: boolean }[][] = [];
  for (let w = 0; w < weeks; w++) {
    const col = [];
    for (let d = 0; d < 7; d++) {
      const day = from + w * 7 + d;
      col.push({ day, plays: counts.get(day) ?? 0, future: day > idx.todayDay });
    }
    columns.push(col);
  }
  return columns;
}

export function formatHour(h: number): string {
  const suffix = h >= 12 ? 'PM' : 'AM';
  return `${h % 12 === 0 ? 12 : h % 12}:00 ${suffix}`;
}

export function formatHourShort(h: number): string {
  const suffix = h >= 12 ? 'p' : 'a';
  return `${h % 12 === 0 ? 12 : h % 12}${suffix}`;
}

export function dayPhase(h: number): string {
  if (h < 0) return '—';
  if (h >= 22 || h < 5) return 'Late night';
  if (h < 12) return 'Morning';
  if (h < 17) return 'Afternoon';
  return 'Evening';
}

export function formatDuration(sec: number, long = false): string {
  const totalMin = Math.round(sec / 60);
  if (totalMin < 60) return `${totalMin}${long ? ' min' : 'm'}`;
  const h = Math.floor(totalMin / 60);
  const m = totalMin % 60;
  if (h >= 100 || m === 0) return `${h.toLocaleString()}h`;
  return `${h}h ${m}m`;
}

export function percentDelta(cur: number, prev: number | null | undefined): number | null {
  if (prev == null || prev <= 0) return null;
  return Math.round(((cur - prev) / prev) * 100);
}

export interface Persona {
  id: 'night-owl' | 'early-bird' | 'explorer' | 'loyalist' | 'marathoner' | 'on-repeat' | 'weekender' | 'daily-ritual' | 'variety' | 'replayer';
  title: string;
  detail: string;
  /** How strongly the trait shows, 0..1; badges are sorted by it. */
  strength: number;
}

const share = (part: number, total: number) => (total > 0 ? part / total : 0);
const pctText = (v: number) => `${Math.round(v * 100)}%`;

/**
 * Listening traits read off a period's stats ("Night owl", "Explorer"...), strongest first.
 * Each rule needs enough plays to mean something; a quiet period gets no badges.
 */
export function listeningPersona(s: StatsResult): Persona[] {
  const plays = s.totals.plays;
  if (plays < 10) return [];
  const out: Persona[] = [];
  const hours = s.hourly;
  const sumHours = (from: number, to: number) => {
    let n = 0;
    for (let h = from; h !== to; h = (h + 1) % 24) n += hours[h] ?? 0;
    return n;
  };

  const night = share(sumHours(22, 5), plays);
  if (night >= 0.3) out.push({ id: 'night-owl', title: 'Night owl', detail: `${pctText(night)} of plays between 10 PM and 5 AM`, strength: night });
  const morning = share(sumHours(5, 10), plays);
  if (morning >= 0.25) out.push({ id: 'early-bird', title: 'Early bird', detail: `${pctText(morning)} of plays before 10 AM`, strength: morning });

  if (s.prev && s.totals.artists >= 5) {
    const fresh = share(s.newArtists.length, s.totals.artists);
    if (fresh >= 0.35) out.push({ id: 'explorer', title: 'Explorer', detail: `${s.newArtists.length} of ${s.totals.artists} artists are new to you`, strength: fresh });
  }
  const top = s.topArtists[0];
  if (top && s.topArtistShare >= 0.2) {
    out.push({ id: 'loyalist', title: 'Loyalist', detail: `${pctText(s.topArtistShare)} of artist plays go to ${top.name}`, strength: Math.min(1, s.topArtistShare * 2) });
  }
  const avgSession = s.sessions.avgSeconds;
  if (s.sessions.count >= 3 && avgSession >= 45 * 60) {
    out.push({ id: 'marathoner', title: 'Marathoner', detail: `sessions average ${Math.round(avgSession / 60)} minutes`, strength: Math.min(1, avgSession / (2 * 3600)) });
  }
  if (s.onRepeat && s.onRepeat.run >= 4) {
    out.push({ id: 'on-repeat', title: 'On repeat', detail: `${s.onRepeat.name} ${s.onRepeat.run}× in a row`, strength: Math.min(1, s.onRepeat.run / 10) });
  }
  const weekend = share((s.weekdayTotals[5] ?? 0) + (s.weekdayTotals[6] ?? 0), plays);
  if (weekend >= 0.4) out.push({ id: 'weekender', title: 'Weekend warrior', detail: `${pctText(weekend)} of plays on Saturday and Sunday`, strength: weekend });
  if (s.currentStreak >= 7) {
    out.push({ id: 'daily-ritual', title: 'Daily ritual', detail: `${s.currentStreak} days in a row`, strength: Math.min(1, s.currentStreak / 30) });
  }
  const variety = share(s.totals.tracks, plays);
  if (plays >= 30 && variety >= 0.7) out.push({ id: 'variety', title: 'Variety seeker', detail: `${s.totals.tracks} different tracks in ${plays} plays`, strength: variety });
  else if (plays >= 30 && variety <= 0.25) out.push({ id: 'replayer', title: 'Replay king', detail: `${plays} plays of just ${s.totals.tracks} tracks`, strength: 1 - variety });

  return out.sort((a, b) => b.strength - a.strength);
}

// ---- Genres (Apple Music) -----------------------------------------------------------------

/** Bucket for songs Apple Music has no genre for (or that haven't been looked up yet). */
export const OTHER_GENRE = 'Other';

export interface GenreStat {
  genre: string;
  plays: number;
  seconds: number;
  /** Share of the period's plays, 0..1. */
  share: number;
  rank: number;
  /** Rank in the previous period of the same length, null when new or no previous period. */
  prevRank: number | null;
  /** Distinct songs heard in this genre this period. */
  tracks: number;
  /** Most-played artists in this genre, best first (up to 3). */
  topArtists: string[];
  /** Index into log.tracks of the genre's most-played song (its "face"). */
  topTrack: number;
}

/** Unique song indices ordered by all-time plays, so genre lookups start with what matters most. */
export function tracksByPlays(log: PlayLog): number[] {
  const counts = new Array<number>(log.tracks.length).fill(0);
  for (const t of log.track) counts[t]++;
  return counts.map((_, i) => i).filter((i) => counts[i] > 0).sort((a, b) => counts[b] - counts[a] || a - b);
}

function genreTotals(idx: IndexedLog, lo: number, hi: number, genres: ReadonlyArray<string | null | undefined>) {
  const map = new Map<string, { plays: number; seconds: number; tracks: Map<number, number>; artists: Map<string, number> }>();
  let pending = 0;
  for (let i = lo; i < hi; i++) {
    const t = idx.log.track[i];
    // Not looked up yet is not "Other": leave it out until Apple has answered.
    if (genres[t] == null) {
      pending++;
      continue;
    }
    const g = genres[t] || OTHER_GENRE;
    let agg = map.get(g);
    if (!agg) map.set(g, (agg = { plays: 0, seconds: 0, tracks: new Map(), artists: new Map() }));
    agg.plays++;
    agg.seconds += secondsOf(idx.log.dur[i]);
    agg.tracks.set(t, (agg.tracks.get(t) ?? 0) + 1);
    for (const a of idx.trackArtists[t] ?? []) agg.artists.set(a, (agg.artists.get(a) ?? 0) + 1);
  }
  return { map, pending };
}

/** Real genres by plays, "Other" always last so it never reads as a favourite. */
const genreOrder = ([ga, a]: [string, { plays: number; seconds: number }], [gb, b]: [string, { plays: number; seconds: number }]) =>
  Number(ga === OTHER_GENRE) - Number(gb === OTHER_GENRE) || b.plays - a.plays || b.seconds - a.seconds || ga.localeCompare(gb);

/**
 * Listening by Apple Music genre for a period. `genres[i]` is the genre of `log.tracks[i]`:
 * '' = Apple has none (Other), null/undefined = not looked up yet (counted in `pendingPlays`,
 * left out of the shares). `covered` is the share of looked-up plays that have a real genre.
 */
export function genreStats(
  idx: IndexedLog,
  period: PeriodId,
  genres: ReadonlyArray<string | null | undefined>,
): { items: GenreStat[]; totalPlays: number; pendingPlays: number; covered: number } {
  const { range, prev } = periodRange(idx, period);
  const [lo, hi] = indicesIn(idx, range);
  const { map: cur, pending: pendingPlays } = genreTotals(idx, lo, hi, genres);
  let prevRanks: Map<string, number> | null = null;
  if (prev) {
    const [plo, phi] = indicesIn(idx, prev);
    prevRanks = new Map();
    [...genreTotals(idx, plo, phi, genres).map.entries()].sort(genreOrder).forEach(([g], i) => prevRanks!.set(g, i + 1));
  }
  const totalPlays = hi - lo;
  const known = totalPlays - pendingPlays;
  const items = [...cur.entries()].sort(genreOrder).map(([genre, a], i) => {
    const tracks = [...a.tracks.entries()].sort((x, y) => y[1] - x[1]);
    return {
      genre,
      plays: a.plays,
      seconds: a.seconds,
      share: known ? a.plays / known : 0,
      rank: i + 1,
      prevRank: prevRanks?.get(genre) ?? null,
      tracks: a.tracks.size,
      topArtists: [...a.artists.entries()].sort((x, y) => y[1] - x[1]).slice(0, 3).map(([name]) => name),
      topTrack: tracks[0]?.[0] ?? -1,
    };
  });
  const other = cur.get(OTHER_GENRE)?.plays ?? 0;
  return { items, totalPlays, pendingPlays, covered: known ? (known - other) / known : 0 };
}

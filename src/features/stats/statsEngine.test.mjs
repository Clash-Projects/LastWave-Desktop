import assert from 'node:assert/strict';
import { test } from 'node:test';
import { calendar, computeStats, genreStats, indexLog, listeningPersona, localDay, OTHER_GENRE, sessionsOf, splitArtists, streaks, tracksByPlays } from './statsEngine.ts';

const H = 3600;
const DAY = 86400;
// Local noon today, so every play below lands on a predictable local day.
const now = new Date();
const todayNoon = Math.floor(new Date(now.getFullYear(), now.getMonth(), now.getDate(), 12).getTime() / 1000);

function makeLog(plays) {
  const tracks = [];
  const keys = new Map();
  const log = { tracks, track: [], at: [], dur: [] };
  for (const [title, artist, album, at, dur] of plays.sort((a, b) => a[3] - b[3])) {
    const k = `${title}|${artist}|${album}`;
    if (!keys.has(k)) {
      keys.set(k, tracks.length);
      tracks.push([title, artist, album]);
    }
    log.track.push(keys.get(k));
    log.at.push(at);
    log.dur.push(dur);
  }
  return log;
}

const log = makeLog([
  // 40 days ago: old artist (previous-period material for 30d)
  ['Old Song', 'Veteran', 'Past', todayNoon - 40 * DAY, 200],
  ['Old Song', 'Veteran', 'Past', todayNoon - 39 * DAY, 200],
  // Last week
  ['Song A', 'Artist One', 'Album 1', todayNoon - 3 * DAY, 180],
  ['Song A', 'Artist One', 'Album 1', todayNoon - 3 * DAY + 180, 180],
  ['Song A', 'Artist One', 'Album 1', todayNoon - 3 * DAY + 360, 180],
  ['Duet', 'Artist One & Guest', 'Album 1', todayNoon - 2 * DAY, 0],
  ['Song B', 'Veteran', 'Past', todayNoon - 1 * DAY, 240],
  // Today: two sessions (gap > 20 min)
  ['Song A', 'Artist One', 'Album 1', todayNoon, 180],
  ['Song C', 'Newbie', '', todayNoon + 2 * H, 120],
]);
const idx = indexLog(log, todayNoon + 3 * H);

test('local day helpers line up', () => {
  assert.equal(idx.todayDay, localDay(todayNoon));
  assert.equal(idx.hour[log.at.indexOf(todayNoon)], 12);
});

test('artist credits split on collaborations, without the backend list', () => {
  assert.deepEqual(splitArtists('Artist One & Guest'), ['Artist One', 'Guest']);
  assert.deepEqual(splitArtists('A feat. B, C'), ['A', 'B', 'C']);
  assert.deepEqual(splitArtists('Solo'), ['Solo']);
});

test('7-day totals, estimates, ranks and discoveries', () => {
  const s = computeStats(idx, '7d');
  assert.equal(s.totals.plays, 7);
  assert.equal(s.totals.estimated, true); // the duet has no duration
  assert.equal(s.totals.seconds, 180 * 4 + 210 + 240 + 120);
  assert.equal(s.topTracks[0].name, 'Song A');
  assert.equal(s.topTracks[0].plays, 4);
  assert.equal(s.topArtists[0].name, 'Artist One');
  assert.equal(s.topArtists[0].plays, 5); // 4 solo + duet credit
  assert.ok(s.topArtists.some((a) => a.name === 'Guest'));
  const veteran = s.topArtists.find((a) => a.name === 'Veteran');
  assert.equal(veteran.isNew, false); // first heard 40 days ago
  assert.ok(s.newArtists.some((a) => a.name === 'Newbie'));
  assert.equal(s.onRepeat.name, 'Song A');
  assert.equal(s.onRepeat.run, 3);
  assert.equal(s.totals.activeDays, 4);
  assert.equal(s.timeline.unit, 'day');
  assert.equal(s.timeline.buckets.length, 7);
  assert.equal(s.timeline.buckets.reduce((n, b) => n + b.plays, 0), 7);
  assert.equal(s.history.length, 7);
  assert.equal(log.at[s.history[0]], todayNoon + 2 * H); // newest first
});

test('today uses an hourly timeline; all time has no previous period', () => {
  const today = computeStats(idx, 'today');
  assert.equal(today.timeline.unit, 'hour');
  assert.equal(today.totals.plays, 2);
  assert.equal(today.peakHour, 12);
  const all = computeStats(idx, 'all');
  assert.equal(all.totals.plays, 9);
  assert.equal(all.prevTotals, null);
  assert.equal(all.newArtists.length, 0);
});

test('30-day window ranks against the prior 30 days', () => {
  const s = computeStats(idx, '30d');
  assert.equal(s.prevTotals.plays, 2);
  const veteran = s.topArtists.find((a) => a.name === 'Veteran');
  assert.equal(veteran.prevRank, 1);
});

test('streaks: current counts back from today, longest finds the best run', () => {
  const r = streaks(new Set([10, 11, 12, 20, 21]), 21);
  assert.equal(r.current, 2);
  assert.deepEqual(r.longest, { days: 3, endDay: 12 });
  assert.equal(streaks(new Set([19]), 21).current, 0);
  assert.equal(streaks(new Set([20]), 21).current, 1); // yesterday still counts
});

test('sessions split on 20-minute gaps', () => {
  const s = sessionsOf(log, 0, log.at.length);
  // 40d, 39d, 3d (3 back-to-back), 2d, 1d, today 12:00, today 14:00
  assert.equal(s.count, 7);
  assert.equal(s.longest.plays, 3);
});

test('calendar is Monday-aligned and ends this week', () => {
  const cols = calendar(idx, 2);
  assert.equal(cols.length, 2);
  assert.equal((cols[0][0].day + 3) % 7, 0);
  assert.ok(cols[1].some((c) => c.day === idx.todayDay && c.plays === 2));
});

test('empty log does not throw', () => {
  const e = indexLog({ tracks: [], track: [], at: [], dur: [] }, todayNoon);
  const s = computeStats(e, 'all');
  assert.equal(s.totals.plays, 0);
  assert.equal(s.peakHour, -1);
  assert.equal(s.firstDayEver, null);
});

test('listening persona reads traits off the stats, strongest first', () => {
  const hourly = Array(24).fill(0);
  hourly[23] = 30; // late night
  hourly[14] = 10;
  const base = {
    totals: { plays: 40, seconds: 0, estimated: false, tracks: 8, artists: 6, albums: 4, activeDays: 5 },
    hourly,
    weekdayTotals: [8, 8, 8, 8, 8, 0, 0],
    prev: { from: 0, to: 1 },
    newArtists: [],
    topArtists: [{ name: 'KR$NA' }],
    topArtistShare: 0.5,
    sessions: { count: 2, avgSeconds: 600, longest: null },
    onRepeat: null,
    currentStreak: 2,
  };
  const ids = listeningPersona(base).map((p) => p.id);
  assert.deepEqual(ids, ['loyalist', 'replayer', 'night-owl']);
  assert.equal(listeningPersona({ ...base, totals: { ...base.totals, plays: 5 } }).length, 0);
});

test('genres: Apple genre per song, Apple-less songs are Other (last), not-yet-looked-up are pending', () => {
  // log.tracks order: Old Song, Song A, Duet, Song B, Song C
  const genres = ['Pop', 'Hip-Hop/Rap', '', 'Pop', null];
  const g = genreStats(idx, '7d', genres);
  assert.equal(g.totalPlays, 7);
  assert.equal(g.pendingPlays, 1); // Song C: not looked up yet, so not Other
  assert.deepEqual(g.items.map((i) => [i.genre, i.plays]), [['Hip-Hop/Rap', 4], ['Pop', 1], [OTHER_GENRE, 1]]);
  assert.equal(g.items[0].share, 4 / 6); // shares are of looked-up plays
  assert.equal(g.items[0].rank, 1);
  assert.deepEqual(g.items[0].topArtists, ['Artist One']);
  assert.equal(log.tracks[g.items[0].topTrack][0], 'Song A');
  assert.equal(Math.round(g.covered * 6), 5);
  assert.equal(g.items[0].prevRank, null); // nothing played in the 7 days before
});

test('genre lookups start with the most-played songs', () => {
  assert.deepEqual(tracksByPlays(log).map((i) => log.tracks[i][0]), ['Song A', 'Old Song', 'Duet', 'Song B', 'Song C']);
});

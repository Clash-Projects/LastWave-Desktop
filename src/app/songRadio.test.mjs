import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  RADIO_BATCH_SIZE,
  RADIO_FETCH_LIMIT,
  isDisallowedRadioTitle,
  isSameTrack,
  mapRadioSpotifyTrack,
  mapRadioYtTrack,
  refillSongRadio,
  selectRadioTracks,
  shouldRefillRadio,
  startSongRadio,
  trackRadioSeedKey,
} from './songRadio.ts';

function makeTrack(id, title = `Track ${id}`, artist = `Artist ${id}`, overrides = {}) {
  return {
    id,
    videoId: id,
    title,
    artist,
    artists: [artist],
    album: 'Album',
    durationSec: 200,
    artworkUrl: '',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
    ...overrides,
  };
}

function createHarness({
  current = null,
  queue = current ? [current] : [],
  currentIndex = current ? 0 : -1,
  positionSec = 42,
  recommendationSource = 'youtube',
  spotifyConnected = false,
  spotifyTracks = [],
  spotifyError = false,
  bestMatch = null,
  bestMatchError = false,
  related = [],
  relatedError = false,
  cancelDuringFetch = false,
} = {}) {
  const calls = [];
  const toasts = [];
  let generation = 0;
  let activeCurrent = current;
  let activeQueue = [...queue];
  let activePositionSec = positionSec;
  let activeRadio = false;

  const deps = {
    recommendationSource,
    spotifyConnected,
    fetchSpotifyRadio: async (track) => {
      calls.push(['spotify', track.title]);
      if (spotifyError) throw new Error('Spotify down');
      return spotifyTracks;
    },
    findBestMatch: async (track) => {
      calls.push(['findBestMatch', track.title, track.artist]);
      if (bestMatchError) throw new Error('Match failed');
      return bestMatch;
    },
    fetchRelated: async (videoId, limit) => {
      calls.push(['fetchRelated', videoId, limit]);
      if (cancelDuringFetch) {
        generation += 1;
      }
      if (relatedError) throw new Error('Network error');
      return related;
    },
    isSameAsCurrent: (track) => isSameTrack(activeCurrent, track),
    playRadio: (track, sourceLabel) => {
      calls.push(['playRadio', track.id, sourceLabel]);
      activeQueue = [track];
      activeCurrent = track;
      activePositionSec = 0;
    },
    beginGeneration: () => {
      generation += 1;
      return generation;
    },
    isGenerationCurrent: (gen) => generation === gen,
    replaceUpcomingWithRadio: async (seedTrack, tracks, seedKey, gen) => {
      calls.push(['replaceUpcoming', seedTrack.id, tracks.map((t) => t.id), seedKey, gen]);
      if (generation !== gen || !isSameTrack(activeCurrent, seedTrack)) return false;
      const keepCount = activeQueue.length > 0 ? currentIndex + 1 : 0;
      activeQueue = [...activeQueue.slice(0, keepCount), ...tracks];
      activeRadio = true;
      return true;
    },
    showToast: (toast) => {
      toasts.push(toast);
    },
  };

  return {
    deps,
    calls,
    toasts,
    getState: () => ({
      current: activeCurrent,
      queue: activeQueue,
      positionSec: activePositionSec,
      radioActive: activeRadio,
    }),
  };
}

test('isSameTrack matches by id, videoId, or localPath without matching empty strings', () => {
  const a = makeTrack('vid-1', 'Song', 'Artist');
  const b = makeTrack('alt-id', 'Song', 'Artist', { videoId: 'vid-1' });
  const localA = makeTrack('local-1', 'Local', 'Band', { videoId: '', localPath: '/music/a.flac' });
  const localB = makeTrack('local-2', 'Local', 'Band', { videoId: '', localPath: '/music/a.flac' });
  const emptyA = makeTrack('', 'One', 'A', { videoId: '', localPath: '' });
  const emptyB = makeTrack('', 'Two', 'B', { videoId: '', localPath: '' });

  assert.equal(isSameTrack(a, b), true);
  assert.equal(isSameTrack(localA, localB), true);
  assert.equal(isSameTrack(a, localA), false);
  assert.equal(isSameTrack(emptyA, emptyB), false);
  assert.equal(isSameTrack(null, a), false);
});

test('isDisallowedRadioTitle and selectRadioTracks filter mixes, podcasts, dupes, seeds, and cap batch size', () => {
  assert.equal(isDisallowedRadioTitle('Best 90s Megamix'), true);
  assert.equal(isDisallowedRadioTitle('Midnight Mashup'), true);
  assert.equal(isDisallowedRadioTitle('Normal Song'), false);

  const seed = makeTrack('seed', 'Midnight City', 'M83');
  const candidates = [
    makeTrack('mix-1', 'Party Nonstop Mix', 'DJ'),
    makeTrack('pod-1', 'Tech Talk', 'Host', { isPodcast: true }),
    makeTrack('seed-dup', 'Midnight City (Live)', 'M83 feat. Someone'),
    makeTrack('excluded', 'Skipped Seed', 'Other'),
    makeTrack('ok-1', 'Starboy', 'The Weeknd'),
    makeTrack('ok-1-dup', 'starboy', 'the weeknd'),
    makeTrack('ok-2', '夜に駆ける', 'YOASOBI'),
    ...Array.from({ length: 15 }, (_, i) => makeTrack(`extra-${i}`, `Fresh ${i}`, `Band ${i}`)),
  ];

  const picked = selectRadioTracks(candidates, [seed], new Set(['seed', 'excluded']), RADIO_BATCH_SIZE);
  assert.equal(picked.length, RADIO_BATCH_SIZE);
  assert.deepEqual(
    picked.slice(0, 3).map((t) => t.id),
    ['ok-1', 'ok-2', 'extra-0']
  );
  assert.equal(
    picked.some((t) => ['mix-1', 'pod-1', 'seed-dup', 'excluded', 'ok-1-dup'].includes(t.id)),
    false
  );
});

test('shouldRefillRadio triggers only when remaining upcoming tracks are at or below threshold', () => {
  assert.equal(shouldRefillRadio(0, 0), false);
  assert.equal(shouldRefillRadio(5, -1), false);
  assert.equal(shouldRefillRadio(8, 0), false); // 7 remaining
  assert.equal(shouldRefillRadio(8, 1), true); // 6 remaining
  assert.equal(shouldRefillRadio(8, 7), true); // 0 remaining
});

test('startSongRadio plays a fresh track via backend radio flow without manual fetch', async () => {
  const current = makeTrack('cur', 'Current', 'Artist');
  const target = makeTrack('next', 'Target', 'Other');
  const h = createHarness({ current, positionSec: 95 });

  const result = await startSongRadio(target, h.deps);
  assert.deepEqual(result, { ok: true, mode: 'play' });
  assert.deepEqual(h.calls, [['playRadio', 'next', 'Radio']]);
  assert.equal(h.getState().current.id, 'next');
  assert.equal(h.getState().positionSec, 0);
  assert.equal(h.toasts[0].severity, 'info');
});

test('startSongRadio on the already-playing track keeps playback position and replaces upcoming queue', async () => {
  const prev = makeTrack('prev', 'Previous', 'A');
  const current = makeTrack('cur', 'Current', 'B');
  const oldUpcoming = makeTrack('old', 'Old Upcoming', 'C');
  const related = Array.from({ length: 12 }, (_, i) => makeTrack(`rel-${i}`, `Similar ${i}`, `Artist ${i}`));
  const h = createHarness({
    current,
    queue: [prev, current, oldUpcoming],
    currentIndex: 1,
    positionSec: 123,
    related,
  });

  const result = await startSongRadio(current, h.deps);
  assert.deepEqual(result, { ok: true, mode: 'seed', addedCount: RADIO_BATCH_SIZE });
  assert.equal(h.calls.some(([name]) => name === 'playRadio'), false);
  assert.deepEqual(h.calls[0], ['fetchRelated', 'cur', RADIO_FETCH_LIMIT]);
  assert.equal(h.getState().positionSec, 123);
  assert.equal(h.getState().radioActive, true);
  assert.deepEqual(
    h.getState().queue.map((t) => t.id),
    ['prev', 'cur', ...related.slice(0, RADIO_BATCH_SIZE).map((t) => t.id)]
  );
  assert.equal(h.toasts[0].severity, 'success');
});

test('startSongRadio matches local track without videoId when already playing', async () => {
  const local = makeTrack('local-1', 'Time', 'Pink Floyd', {
    videoId: '',
    isLocal: true,
    localPath: '/music/time.flac',
  });
  const related = [makeTrack('r1', 'Breathe', 'Pink Floyd'), makeTrack('r2', 'Money', 'Pink Floyd')];
  const h = createHarness({
    current: local,
    positionSec: 55,
    bestMatch: 'matched-vid-id',
    related,
  });

  const result = await startSongRadio(local, h.deps);
  assert.deepEqual(result, { ok: true, mode: 'seed', addedCount: 2 });
  assert.deepEqual(h.calls.slice(0, 2), [
    ['findBestMatch', 'Time', 'Pink Floyd'],
    ['fetchRelated', 'matched-vid-id', RADIO_FETCH_LIMIT],
  ]);
  assert.equal(h.getState().positionSec, 55);
  assert.equal(h.getState().queue.length, 3);
});

test('startSongRadio uses Spotify recommendations when configured and falls back to YouTube', async () => {
  const current = makeTrack('cur', 'Current', 'Artist');
  const spPick = makeTrack('sp:One|Band', 'One', 'Band', { videoId: '' });
  const ytPick = makeTrack('yt-1', 'Fallback Song', 'Band');

  const spOk = createHarness({
    current,
    recommendationSource: 'spotify',
    spotifyConnected: true,
    spotifyTracks: [spPick],
    related: [ytPick],
  });
  const res1 = await startSongRadio(current, spOk.deps);
  assert.deepEqual(res1, { ok: true, mode: 'seed', addedCount: 1 });
  assert.equal(spOk.calls[0][0], 'spotify');
  assert.equal(spOk.calls.some(([name]) => name === 'fetchRelated'), false);

  const spFallback = createHarness({
    current,
    recommendationSource: 'spotify',
    spotifyConnected: true,
    spotifyError: true,
    related: [ytPick],
  });
  const res2 = await startSongRadio(current, spFallback.deps);
  assert.deepEqual(res2, { ok: true, mode: 'seed', addedCount: 1 });
  assert.deepEqual(
    spFallback.calls.map(([name]) => name),
    ['spotify', 'fetchRelated', 'replaceUpcoming']
  );
});

test('startSongRadio handles podcasts, unmatchable local tracks, empty results, errors, and cancellations', async () => {
  const podcast = makeTrack('pod-1', 'Episode 1', 'Show', { isPodcast: true });
  const podHarness = createHarness({ current: podcast });
  assert.deepEqual(await startSongRadio(podcast, podHarness.deps), { ok: false, mode: 'unsupported' });
  assert.equal(podHarness.toasts[0].severity, 'warning');

  const localMissing = makeTrack('local-x', 'Unknown Tape', 'Nobody', {
    videoId: '',
    isLocal: true,
    localPath: '/music/x.mp3',
  });
  const missingHarness = createHarness({ current: localMissing, bestMatch: null });
  assert.deepEqual(await startSongRadio(localMissing, missingHarness.deps), { ok: false, mode: 'empty' });
  assert.equal(missingHarness.getState().queue.length, 1);
  assert.equal(missingHarness.toasts[0].severity, 'warning');

  const current = makeTrack('cur', 'Current', 'Artist');
  const emptyHarness = createHarness({
    current,
    related: [makeTrack('dup', 'Current', 'Artist'), makeTrack('mix', 'Best Megamix', 'DJ')],
  });
  assert.deepEqual(await startSongRadio(current, emptyHarness.deps), { ok: false, mode: 'empty' });
  assert.equal(emptyHarness.getState().queue.length, 1);
  assert.equal(emptyHarness.toasts[0].severity, 'warning');

  const errorHarness = createHarness({ current, relatedError: true });
  assert.deepEqual(await startSongRadio(current, errorHarness.deps), { ok: false, mode: 'error' });
  assert.equal(errorHarness.getState().queue.length, 1);
  assert.equal(errorHarness.toasts[0].severity, 'warning');

  const cancelledHarness = createHarness({
    current,
    related: [makeTrack('r1', 'New Track', 'Other')],
    cancelDuringFetch: true,
  });
  assert.deepEqual(await startSongRadio(current, cancelledHarness.deps), { ok: false, mode: 'cancelled' });
  assert.equal(cancelledHarness.getState().queue.length, 1);
  assert.equal(cancelledHarness.toasts.length, 0);
});

test('refillSongRadio appends new tracks when queue runs low and avoids duplicate seeds', async () => {
  const queue = Array.from({ length: 7 }, (_, i) => makeTrack(`q-${i}`, `Song ${i}`, `Artist ${i}`));
  const usedSeeds = new Set();
  const appended = [];
  const fetchCalls = [];

  const deps = {
    recommendationSource: 'youtube',
    spotifyConnected: false,
    findBestMatch: async () => null,
    fetchRelated: async (videoId) => {
      fetchCalls.push(videoId);
      return [makeTrack('q-2', 'Song 2', 'Artist 2'), makeTrack('new-1', 'Fresh One', 'New Artist')];
    },
    isStillActive: () => true,
    appendTracks: (tracks) => appended.push(...tracks),
  };

  const first = await refillSongRadio(queue[0], queue, 0, usedSeeds, deps);
  assert.deepEqual(first.map((t) => t.id), ['new-1']);
  assert.deepEqual(appended.map((t) => t.id), ['new-1']);
  assert.equal(usedSeeds.has(trackRadioSeedKey(queue[0])), true);

  const repeated = await refillSongRadio(queue[0], queue, 0, usedSeeds, deps);
  assert.deepEqual(repeated, []);
  assert.deepEqual(fetchCalls, ['q-0']);
});

test('mapRadioYtTrack and mapRadioSpotifyTrack normalize optional fields safely', () => {
  const yt = mapRadioYtTrack({ videoId: 'abc', title: 'Hello', artist: 'A, B', durationSeconds: -5 });
  assert.equal(yt.id, 'abc');
  assert.deepEqual(yt.artists, ['A', 'B']);
  assert.equal(yt.durationSec, 0);
  assert.equal(yt.album, '');

  const sp = mapRadioSpotifyTrack({ name: 'World', artist: 'C', durationSeconds: 185 });
  assert.equal(sp.id, 'sp:World|C');
  assert.equal(sp.videoId, '');
  assert.equal(sp.durationSec, 185);
});

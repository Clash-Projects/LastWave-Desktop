import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { untrack } from 'svelte';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import * as radio from '../app/songRadio.ts';
import { splitArtistNames } from '../lib/artistNames.ts';
import { isExplicit } from './songFacts.ts';
import { upcomingIndices } from './upNext.ts';

function source(file) {
  return stripTypeScriptTypes(readFileSync(new URL(file, import.meta.url), 'utf8'))
    .replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');
}

const player = compileModule(source('./player.svelte.ts'), {
  filename: 'player.svelte.js', generate: 'client',
}).js.code.replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '');
const actions = source('../app/trackActions.ts');

function setup(fetchRelated = () => [song('fresh')]) {
  const calls = [];
  const toasts = [];
  const bindings = {
    $: runtime, untrack, ...radio, splitArtistNames, isExplicit, upcomingIndices,
    settingsStore: { recommendationSource: 'youtube' },
    featuresStore: { showToast: (toast) => toasts.push(toast) },
    isTauriRuntime: () => true,
    ipcInvoke: async (command, args) => calls.push([command, args]),
    ipcInvokeOrThrow: async (command, args) => {
      calls.push([command, args]);
      return fetchRelated(args.videoId);
    },
  };
  const { playerStore: store, startTrackRadio } = new Function(
    ...Object.keys(bindings),
    (player + '\n' + actions).replace(/\bexport /g, '') + '\nreturn { playerStore, startTrackRadio };',
  )(...Object.values(bindings));
  store.queue = ['next', 'current', 'later', 'played'].map(song);
  store.currentIndex = 1;
  store.positionSec = 42;
  store.shuffle = true;
  store.shuffleOrder = [3, 1, 0, 2];
  return { store, startTrackRadio, calls, toasts };
}

function song(id) {
  return { id, videoId: id, title: id, artist: 'Artist', durationSec: 120 };
}

test('Start radio replaces shuffled Up next and keeps playback and history', async () => {
  const { store, startTrackRadio, calls } = setup();
  const result = await startTrackRadio(store.currentTrack);
  assert.equal(result.mode, 'seed');
  assert.deepEqual(store.queue.map((track) => track.id), ['current', 'played', 'fresh']);
  assert.equal(store.currentTrack.id, 'current');
  assert.equal(store.positionSec, 42);
  assert.deepEqual(store.upcoming.map(({ track }) => track.id), ['fresh']);
  assert.deepEqual(calls.map(([command]) => command), [
    'yt_fetch_related_songs', 'player_clear_upcoming', 'player_add_to_queue_all',
  ]);
});

test('clearing shuffled Up next cancels pending radio without restoring tracks or showing success', async () => {
  const pending = Promise.withResolvers();
  const { store, startTrackRadio, calls, toasts } = setup(() => pending.promise);
  const started = startTrackRadio(store.currentTrack);
  store.clearUpcoming();
  pending.resolve([song('fresh')]);
  assert.equal((await started).mode, 'cancelled');
  assert.deepEqual(store.queue.map((track) => track.id), ['current', 'played']);
  assert.equal(store.currentTrack.id, 'current');
  assert.equal(store.upcoming.length, 0);
  assert.deepEqual(calls.map(([command]) => command), ['yt_fetch_related_songs', 'player_clear_upcoming']);
  assert.deepEqual(toasts, []);
});

test('undo restores shuffled Up next without losing a played track', () => {
  const { store } = setup();
  const upcoming = store.upcoming.map(({ track }) => track);
  store.clearUpcoming();
  assert.equal(store.restoreClearedUpcoming(upcoming, 'current'), true);
  assert.deepEqual(store.queue.map((track) => track.id), ['current', 'played', 'next', 'later']);
  assert.deepEqual(store.upcoming.map(({ track }) => track.id), ['next', 'later']);
  assert.equal(store.currentTrack.id, 'current');
});

test('refill follows the remaining shuffle order and clearing stops a pending refill', async () => {
  const pending = Promise.withResolvers();
  const { store, startTrackRadio, calls } = setup((id) => id === 'current'
    ? Array.from({ length: 8 }, (_, i) => song('pick' + i))
    : pending.promise);
  await startTrackRadio(store.currentTrack);
  store.shuffleOrder = [1, 0, 9, 2, 3, 4, 5, 6, 7, 8];
  store.next();
  assert.equal(store.currentTrack.id, 'pick7');
  assert.equal(calls.filter(([name]) => name === 'yt_fetch_related_songs').length, 1);
  store.next();
  assert.equal(store.currentTrack.id, 'pick0');
  assert.equal(calls.at(-1)[1].videoId, 'pick0');
  store.clearUpcoming();
  pending.resolve([song('late')]);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(store.upcoming.length, 0);
  assert.equal(calls.at(-1)[0], 'player_clear_upcoming');
});

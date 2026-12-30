import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { untrack } from 'svelte';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { splitArtistNames } from '../lib/artistNames.ts';
import { isExplicit } from './songFacts.ts';
import { metadataTrackId } from './trackIdentity.ts';
import { upcomingIndices } from './upNext.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./player.svelte.ts', import.meta.url), 'utf8'),
).replace(/^import .*$/gm, '');
const compiled = compileModule(source, { filename: 'player.svelte.js', generate: 'client' }).js.code
  .replace(/^import .*$/gm, '').replace(/\bexport /g, '');

async function connect(t, queue) {
  const calls = [];
  let snapshot;
  const bindings = {
    untrack, splitArtistNames, upcomingIndices, metadataTrackId, isExplicit,
    isTauriRuntime: () => true,
    ipcListen: async (event, handler) => { snapshot = handler; },
    ipcInvoke: async (command, args) => {
      if (command === 'player_snapshot') return { queue, currentIndex: 0 };
      calls.push({ command, args });
    },
  };
  const player = new Function('$', ...Object.keys(bindings), compiled + '\nreturn playerStore;')(
    runtime, ...Object.values(bindings),
  );
  t.after(await player.connectBackend());
  return { player, snapshot, calls };
}

const first = { title: 'Home', artist: 'First artist', videoId: '', playbackUrl: '' };
const second = { ...first, artist: 'Second artist' };

test('a same-length queue replacement updates Now Playing and Up Next for tracks without IDs', async (t) => {
  const { player, snapshot } = await connect(t, [first, second]);
  const changes = [];
  player.on('trackChange', (track) => changes.push(track.artist));
  const nextId = player.nextTrack.id;
  snapshot({ queue: [second, first], currentIndex: 0 });
  assert.equal(player.currentTrack.artist, second.artist);
  assert.equal(player.currentTrack.id, nextId);
  assert.equal(player.nextTrack.artist, first.artist);
  snapshot({ queue: [second, first], currentIndex: 0 });
  assert.deepEqual(changes, [second.artist]);
});

test('a different recording length replaces the previous version even with the same credits', async (t) => {
  const { player, snapshot } = await connect(t, [{ ...first, durationMs: 171000 }]);
  snapshot({ queue: [{ ...first, durationMs: 295000 }], currentIndex: 0 });
  assert.equal(player.currentTrack.durationSec, 295);
});

test('selecting a repeated queue entry jumps to that occurrence', async (t) => {
  const { player, calls } = await connect(t, [first, second, first]);
  player.playTrack(player.queue[2]);
  assert.deepEqual(calls, [{ command: 'player_seek_to_queue_item', args: { index: 2 } }]);
  assert.equal(player.currentIndex, 2);
});

test('starting a playlist at a repeated song sends the selected occurrence to the player', async (t) => {
  const { player, calls } = await connect(t, [first, second]);
  const tracks = [...player.queue, { ...player.queue[0] }];
  player.playTrack(tracks[2], tracks);
  assert.equal(calls[0].command, 'player_play_queue');
  assert.equal(calls[0].args.startIndex, 2);
  assert.deepEqual(calls[0].args.tracks.map((track) => track.artist), [first.artist, second.artist, first.artist]);
});

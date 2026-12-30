import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { untrack } from 'svelte';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { setBoundedMap } from '../lib/boundedCache.ts';
import { formatVideoQualityLabel, pickVideoStreamForQuality } from './videoQuality.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./musicVideo.svelte.ts', import.meta.url), 'utf8')
).replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');
const compiled = compileModule(source, { filename: 'musicVideo.svelte.js', generate: 'client' })
  .js.code.replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
  .replace(/\bexport /g, '');

function setup() {
  const requests = [];
  const bindings = {
    untrack, setBoundedMap, formatVideoQualityLabel, pickVideoStreamForQuality,
    settingsStore: { musicVideoEnabled: true, videoQuality: 720 },
    isTauriRuntime: () => true,
    ipcInvoke(command, args) {
      assert.equal(command, 'yt_resolve_music_video');
      const { promise, resolve } = Promise.withResolvers();
      requests.push({ args, resolve });
      return promise;
    },
  };
  const store = new Function('$', ...Object.keys(bindings), compiled + '\nreturn musicVideoStore;')(
    runtime, ...Object.values(bindings)
  );
  return { store, requests };
}

// The player uses the queue position when both videoId and playbackUrl are missing.
const track = { id: 'track-0', videoId: '', title: 'First', artist: 'Band', durationSec: 180 };
const stream = { url: 'first.mp4', height: 720, bitrate: 1000 };

test('a different song in the same queue slot does not inherit a cached miss', async () => {
  const { store, requests } = setup();
  store.resolveForTrack(track);
  requests[0].resolve([]);
  await Promise.resolve();
  store.resolveForTrack(null);
  store.resolveForTrack({ ...track, title: 'Second' });
  assert.equal(requests.length, 2);
  assert.equal(requests[1].args.title, 'Second');
  requests[1].resolve([{ ...stream, url: 'second.mp4' }]);
  await Promise.resolve();
  assert.equal(store.activeStream.url, 'second.mp4');
});

test('updated video metadata supersedes a pending lookup for the same track ID', async () => {
  const { store, requests } = setup();
  store.resolveForTrack(track);
  store.resolveForTrack({ ...track, videoId: 'matched-video' });
  assert.equal(requests.length, 2);
  assert.equal(requests[1].args.videoId, 'matched-video');
  requests[1].resolve([stream]);
  requests[0].resolve([]);
  await Promise.resolve();
  assert.equal(store.activeStream.url, stream.url);
});

test('revisiting a cached song invalidates a pending lookup in the same slot', async () => {
  const { store, requests } = setup();
  store.resolveForTrack(track);
  requests[0].resolve([stream]);
  await Promise.resolve();
  store.resolveForTrack({ ...track, artist: 'Another band' });
  assert.equal(requests.length, 2);
  store.resolveForTrack(track);
  assert.equal(requests.length, 2);
  assert.equal(store.activeStream.url, stream.url);
  requests[1].resolve([]);
  await Promise.resolve();
  assert.equal(store.activeStream.url, stream.url);
});

test('an explicit retry bypasses a cached miss once and keeps the recovered video', async () => {
  const { store, requests } = setup();
  store.resolveForTrack(track);
  requests[0].resolve([]);
  await Promise.resolve();
  store.resolveForTrack(null);
  store.resolveForTrack(track);
  assert.equal(requests.length, 1);
  assert.equal(store.hasVideo, false);
  store.resolveForTrack(track, { retry: true });
  store.resolveForTrack(track, { retry: true });
  assert.equal(requests.length, 2);
  assert.equal(store.loading, true);
  assert.equal(store.resolved, false);
  requests[1].resolve([stream]);
  await Promise.resolve();
  store.resolveForTrack(null);
  store.resolveForTrack(track);
  assert.equal(requests.length, 2);
  assert.equal(store.activeStream.url, stream.url);
});

test('a miss expires after five minutes even if the same song is still selected', async (t) => {
  let now = 1000;
  t.mock.method(Date, 'now', () => now);
  const { store, requests } = setup();
  store.resolveForTrack(track);
  requests[0].resolve([]);
  await Promise.resolve();
  now += 299999;
  store.resolveForTrack(track);
  assert.equal(requests.length, 1);
  now += 1;
  store.resolveForTrack(track);
  assert.equal(requests.length, 2);
  requests[1].resolve([stream]);
  await Promise.resolve();
  assert.equal(store.activeStream.url, stream.url);
});

test('an IPC failure does not cache a negative result for the next visit', async () => {
  const { store, requests } = setup();
  store.resolveForTrack(track);
  requests[0].resolve(null);
  await Promise.resolve();
  assert.equal(store.loading, false);
  store.resolveForTrack(track);
  assert.equal(requests.length, 2);
  requests[1].resolve([stream]);
  await Promise.resolve();
  assert.equal(store.activeStream.url, stream.url);
});

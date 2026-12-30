// Run with node --conditions=browser --test src/ui/app_shell/titleSearch.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { flushSync } from 'svelte';
import { compileModule, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Run the title bar's effects and ranking code with independently controlled IPC responses.
const source = readFileSync(new URL('./TitleBar.svelte', import.meta.url), 'utf8');
const { start, end } = parse(source, { modern: true }).instance.content;
const search = readFileSync(new URL('../search/searchResults.ts', import.meta.url), 'utf8');
const withoutImports = (ts) => stripTypeScriptTypes(ts)
  .replace(/^\s*import [\s\S]*? from ['"][^'"]+['"];?/gm, '').replace(/^export /gm, '');
const script = compileModule(`
  function titleBar() {
    ${withoutImports(source.slice(start, end))}
    return {
      input(text) { searchFocused = true; searchQuery = text; },
      close: closeSearch,
      get keys() { return searchHits.map(hit => hit.key); },
    };
  }
`, { filename: 'titleBar.svelte.js', generate: 'client' }).js.code
  .replace(/^import .* from .*$/m, '');

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const requests = [];
  const saved = [];
  const bindings = {
    $: runtime,
    isTauriRuntime: () => true, getCurrentWindow: () => null, detectHostPlatform: () => 'macos',
    router: { matches: () => false }, t: (key) => key, tFmt: (key) => key,
    mapYtTrack: (item) => item, mapYtAlbum: (item) => item, mapYtArtist: (item) => item,
    libraryStore: {
      tracks: [], albums: [], artists: [], searchHistory: [],
      upsertTracks: (tracks) => saved.push(...tracks.map(track => track.id)),
      upsertAlbums() {}, upsertArtists() {},
    },
    ipcInvokeOrThrow(command, { query }) {
      const request = Promise.withResolvers();
      requests.push({ query, command, ...request });
      return request.promise;
    },
  };
  const create = new Function(
    ...Object.keys(bindings),
    [withoutImports(search), script, 'return titleBar();'].join('\n'),
  );
  let bar;
  t.after(runtime.effect_root(() => { bar = create(...Object.values(bindings)); }));
  return {
    bar, saved, requests,
    type(text) {
      flushSync(() => bar.input(text));
      t.mock.timers.tick(120);
    },
    response(query, kind) {
      return requests.findLast(r => r.query === query && r.command === 'yt_search_' + kind);
    },
  };
}

const song = { id: 'song1', title: 'Night Drive', artist: 'City', album: 'Lights' };

test('the dropdown shows a song while album and artist requests are pending', async (t) => {
  const { bar, type, response, saved } = setup(t);
  type('Night Drive');
  response('Night Drive', 'songs').resolve([song]);
  await setImmediate();
  assert.deepEqual(bar.keys, ['track:song1', 'all']);
  assert.deepEqual(saved, []);
  response('Night Drive', 'artists').resolve([{ id: 'city', browseId: 'city', name: 'City' }]);
  response('Night Drive', 'albums').resolve([{ id: 'lights', title: 'Lights', artist: 'City' }]);
  await setImmediate();
  assert.deepEqual(bar.keys, ['track:song1', 'artist:city', 'album:lights', 'all']);
  assert.deepEqual(saved, ['song1']);
});

test('a late response cannot replace suggestions or save results for an old query', async (t) => {
  const { bar, type, response, saved } = setup(t);
  type('City');
  type('Night Drive');
  response('Night Drive', 'songs').resolve([song]);
  await setImmediate();
  response('City', 'songs').resolve([{ ...song, id: 'old' }]);
  response('City', 'artists').resolve([]);
  response('City', 'albums').resolve([]);
  await setImmediate();
  assert.deepEqual(bar.keys, ['track:song1', 'all']);
  assert.deepEqual(saved, []);
});

test('a failed song lookup can be retried even if another group succeeded', async (t) => {
  const { bar, type, response, requests } = setup(t);
  type('Night Drive');
  response('Night Drive', 'songs').reject(new Error('offline'));
  response('Night Drive', 'artists').resolve([{ id: 'city', browseId: 'city', name: 'City' }]);
  response('Night Drive', 'albums').resolve([]);
  await setImmediate();
  assert.deepEqual(bar.keys, ['artist:city', 'all']);
  type('');
  type('Night Drive');
  assert.equal(requests.filter(r => r.command === 'yt_search_songs').length, 2);
  response('Night Drive', 'songs').resolve([song]);
  await setImmediate();
  assert.deepEqual(bar.keys, ['track:song1', 'all']);
});

test('closing the dropdown before the debounce expires cancels the suggestion requests', (t) => {
  const { bar, requests } = setup(t);
  flushSync(() => bar.input('Night Drive'));
  flushSync(() => bar.close());
  t.mock.timers.tick(120);
  assert.equal(requests.length, 0);
});

test('a complete search returns immediately from cache without another request', async (t) => {
  const { bar, type, response, requests } = setup(t);
  type('Night Drive');
  response('Night Drive', 'songs').resolve([song]);
  response('Night Drive', 'artists').resolve([]);
  response('Night Drive', 'albums').resolve([]);
  await setImmediate();
  type('Other');
  response('Other', 'songs').resolve([]);
  response('Other', 'artists').resolve([]);
  response('Other', 'albums').resolve([]);
  await setImmediate();
  const count = requests.length;
  flushSync(() => bar.input('Night Drive'));
  assert.deepEqual(bar.keys, ['track:song1', 'all']);
  t.mock.timers.tick(120);
  assert.equal(requests.length, count);
});

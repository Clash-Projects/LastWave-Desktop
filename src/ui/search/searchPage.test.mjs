import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { flushSync, untrack } from 'svelte';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Run the page's search effect and derived results without mounting its markup.
const read = (file) => readFileSync(new URL(file, import.meta.url), 'utf8');
const script = read('./SearchPage.svelte').split('</script>')[0];
const compiledPage = compile(script + 'export function readState() { return { shown, searching, failedQuery }; }</script>', {
  filename: 'SearchPage.svelte', generate: 'client',
}).js.code.replace(/^import [\s\S]*?;$/gm, '').replace('export default ', '');
const search = stripTypeScriptTypes(read('./searchResults.ts'))
  .replace(/^import .*;$/gm, '').replace(/\bexport /g, '');

const song = { videoId: 'recovered', title: 'Night Drive', artist: 'Band', album: '' };

function setup(t, responses, tracks = []) {
  const calls = [];
  const saved = [];
  const mapped = [];
  let run;
  const bindings = {
    untrack, isTauriRuntime: () => true, resolveUiLanguage: () => 'en',
    setTimeout: (fn) => { run = fn; },
    libraryStore: {
      tracks, albums: [], artists: [],
      upsertTracks: (items) => saved.push(...items), upsertAlbums() {}, upsertArtists() {},
    },
    mapYtTrack: (item) => {
      mapped.push(item.videoId);
      return { ...item, id: item.videoId };
    },
    mapYtAlbum: (item) => ({ ...item, id: item.browseId }),
    mapYtArtist: (item) => ({ ...item, id: item.browseId }),
    ipcInvokeOrThrow: async (command, args) => {
      calls.push({ command, args });
      const result = responses[command];
      if (result instanceof Error) throw result;
      return result ?? (command === 'yt_search_top_result' ? null : []);
    },
  };
  const create = new Function('$', ...Object.keys(bindings), search + '\n' + compiledPage + '\nreturn SearchPage;')(
    runtime, ...Object.values(bindings),
  );
  const props = runtime.proxy({ initialQuery: 'Night Drive' });
  let component;
  t.after(runtime.effect_root(() => { component = create(null, props); }));
  flushSync();
  return { calls, saved, mapped, state: component.readState, run: () => run(), props };
}

test('an empty search page recovers playable tracks through one unfiltered search', async (t) => {
  const page = setup(t, { yt_search_mixed: [song] });
  await page.run();
  assert.deepEqual(page.state().shown.results.tracks.map((track) => track.id), ['recovered']);
  assert.deepEqual(page.saved.map((track) => track.id), ['recovered']);
  assert.deepEqual(page.mapped, ['recovered']);
  assert.deepEqual(page.calls.filter((call) => call.command === 'yt_search_mixed'), [
    { command: 'yt_search_mixed', args: { query: 'Night Drive', limit: 40 } },
  ]);
  assert.equal(page.state().searching, false);
});

test('empty remote responses do not hide a matching library song', async (t) => {
  const page = setup(t, {}, [{ ...song, id: 'local' }]);
  assert.equal(page.state().shown.results.tracks[0].id, 'local');
  await page.run();
  assert.deepEqual(page.state().shown.results.tracks.map((track) => track.id), ['local']);
  assert.equal(page.state().failedQuery, '');
});

test('a failed song search and failed fallback offer retry instead of no matches', async (t) => {
  const page = setup(t, { yt_search_songs: new Error('offline'), yt_search_mixed: new Error('offline') });
  await page.run();
  assert.equal(page.state().failedQuery, 'Night Drive');
  assert.equal(page.state().searching, false);
});

test('a genuine miss finishes without offering a network retry', async (t) => {
  const page = setup(t, {});
  await page.run();
  assert.deepEqual(page.state().shown.results.tracks, []);
  assert.equal(page.state().failedQuery, '');
  assert.equal(page.state().searching, false);
});

test('an existing result in any section avoids the fallback', async (t) => {
  for (const response of [
    { yt_search_songs: [song] },
    { yt_search_artists: [{ browseId: 'artist' }] },
    { yt_search_albums: [{ browseId: 'album' }] },
    { yt_search_top_result: { kind: 'song', videoId: 'top' } },
    { yt_search_playlists: [{ id: 'playlist' }] },
  ]) {
    const page = setup(t, response);
    await page.run();
    assert.ok(!page.calls.some((call) => call.command === 'yt_search_mixed'));
  }
});

test('a late fallback cannot replace a newer search or update the library', async (t) => {
  const fallback = Promise.withResolvers();
  const page = setup(t, { yt_search_mixed: fallback.promise });
  const first = page.run();
  await new Promise(setImmediate);
  assert.equal(page.calls.at(-1).command, 'yt_search_mixed');
  flushSync(() => { page.props.initialQuery = 'New song'; });
  fallback.resolve([song]);
  await first;
  assert.equal(page.state().shown.query, 'New song');
  assert.equal(page.state().searching, true);
  assert.deepEqual(page.mapped, []);
  assert.deepEqual(page.saved, []);
});

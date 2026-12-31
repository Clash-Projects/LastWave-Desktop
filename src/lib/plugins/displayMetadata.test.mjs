import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule } from 'svelte/compiler';
import { untrack } from 'svelte';
import * as runtime from 'svelte/internal/client';
import { splitArtistNames } from '../artistNames.ts';

// Run the player, plugin API and registry together without starting a WebView.
function compile(file, result) {
  const source = stripTypeScriptTypes(readFileSync(new URL(file, import.meta.url), 'utf8'))
    .replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');
  const js = compileModule(source, { filename: file.replace(/\.ts$/, '.js'), generate: 'client' }).js.code
    .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
    .replace(/\bexport /g, '');
  return (bindings = {}) => new Function('$', 'untrack', 'splitArtistNames', ...Object.keys(bindings), js + '\nreturn ' + result)(
    runtime, untrack, splitArtistNames, ...Object.values(bindings)
  );
}

const createPlayer = compile('../../state/player.svelte.ts', 'playerStore');
const createRegistry = compile('./uiSlots.svelte.ts', 'uiSlots');
const installApi = compile('./api.ts', 'installLastWaveApi()');
const createManager = compile('./pluginManager.svelte.ts', 'pluginManager');

const song = {
  id: 'video', videoId: 'video', title: 'Low Tide (Official Video)', artist: 'North - Topic',
  artists: ['North - Topic'], album: 'Sea [Audio]', durationSec: 90, artworkUrl: 'cover.jpg',
};

function setup() {
  const window = {};
  const playerStore = createPlayer();
  playerStore.queue = [structuredClone(song)];
  const uiSlots = createRegistry({ playerStore });
  const api = installApi({ window, playerStore, uiSlots, APP_VERSION: 'test' });
  return { window, playerStore, uiSlots, api };
}

test('the display hook gets only text and leaves the original queue and player API intact', () => {
  const { api, uiSlots } = setup();
  let received;
  assert.equal(typeof api.metadata?.onBeforeDisplay, 'function');
  api.metadata.onBeforeDisplay((meta) => {
    received = { ...meta };
    return { title: meta.title.split(' (')[0], artist: 'North', album: 'Sea', id: 'wrong', artists: ['wrong'] };
  }, 'clean');
  assert.deepEqual(uiSlots.displayMetadata, { title: 'Low Tide', artist: 'North', artists: ['North'], album: 'Sea' });
  assert.deepEqual(received, { title: song.title, artist: song.artist, album: song.album });
  assert.deepEqual(api.player.getQueue(), [song]);
  assert.deepEqual(api.player.getCurrentTrack(), song);
});

test('edits compose in order and cleanup removes only the owning plugin', () => {
  const { api, uiSlots } = setup();
  api.metadata.onBeforeDisplay(() => ({ title: '  Low Tide  ' }), 'trim');
  const off = api.metadata.onBeforeDisplay(({ title }) => ({ album: title + ' live' }), 'suffix');
  assert.equal(uiSlots.displayMetadata.album, 'Low Tide live');
  uiSlots.clearForPlugin('trim');
  assert.equal(uiSlots.displayMetadata.album, 'Low Tide (Official Video) live');
  off();
  off();
  assert.equal(uiSlots.displayMetadata.album, song.album);
});

test('an old disposer cannot remove a replacement from the same plugin', () => {
  const { api, uiSlots } = setup();
  const old = api.metadata.onBeforeDisplay(() => ({ title: 'Old' }), 'clean');
  api.metadata.onBeforeDisplay(({ title }) => ({ title: title + '!' }), 'clean');
  old();
  assert.equal(uiSlots.displayMetadata.title, 'Low Tide (Official Video)!');
});

test('broken scripts, rejected promises and invalid fields cannot corrupt the next edit', () => {
  const { api, uiSlots } = setup();
  api.metadata.onBeforeDisplay(meta => { meta.title = 'mutation'; throw Error('bad rule'); }, 'throws');
  api.metadata.onBeforeDisplay(async () => { throw Error('offline'); }, 'async');
  api.metadata.onBeforeDisplay(() => null, 'empty');
  api.metadata.onBeforeDisplay(() => ({ title: '  ', artist: 7, album: ' Sea ' }), 'partial');
  api.metadata.onBeforeDisplay(({ artist }) => ({ artist: artist.replace(' - Topic', '') }), 'clean');
  assert.deepEqual(uiSlots.displayMetadata, { title: song.title, artist: 'North', artists: ['North'], album: 'Sea' });
  assert.deepEqual(api.player.getCurrentTrack(), song);
});

test('title edits preserve credits and changed credits use the player name splitter', () => {
  const { api, playerStore, uiSlots } = setup();
  playerStore.currentTrack.artists = ['Original', 'Credits'];
  api.metadata.onBeforeDisplay(() => ({ title: 'Low Tide' }), 'clean');
  assert.deepEqual(uiSlots.displayMetadata.artists, ['Original', 'Credits']);
  api.metadata.onBeforeDisplay(() => ({ artist: 'North, Tyler, The Creator' }), 'credit');
  assert.deepEqual(uiSlots.displayMetadata.artists, ['North', 'Tyler, The Creator']);
});

test('position ticks do not rerun hooks, but edits and track changes do', () => {
  const { api, playerStore, uiSlots } = setup();
  let calls = 0;
  api.metadata.onBeforeDisplay(({ title }) => {
    calls++;
    api.player.getPosition();
    return { title: title.toUpperCase() };
  }, 'case');
  assert.equal(uiSlots.displayMetadata.title, 'LOW TIDE (OFFICIAL VIDEO)');
  playerStore.positionSec = 5;
  assert.equal(uiSlots.displayMetadata.title, 'LOW TIDE (OFFICIAL VIDEO)');
  assert.equal(calls, 1);
  playerStore.currentTrack.title = 'Renamed';
  assert.equal(uiSlots.displayMetadata.title, 'RENAMED');
  playerStore.queue.push({ ...song, id: 'two', title: 'Dawn' });
  playerStore.currentIndex = 1;
  assert.equal(uiSlots.displayMetadata.title, 'DAWN');
  playerStore.queue = [];
  assert.equal(uiSlots.displayMetadata, null);
  assert.equal(calls, 3);
});

test('snippet scripts follow install, disable, re-enable, update and uninstall without a restart', async () => {
  const { window, uiSlots } = setup();
  const manager = createManager({
    window, uiSlots, isTauriRuntime: () => false, normalizePreviews: () => [],
    normalizeAuthorObject: () => ({}), applySnippetsCss() {}, savePluginRecords() {},
  });
  const manifest = { id: 'tidy', name: 'Tidy', type: 'snippet', script: 'tidy.js' };
  const install = title => manager.installPlugin(manifest, {
    scriptCode: 'LastWave.metadata.onBeforeDisplay(() => ({ title: ' + JSON.stringify(title) + ' }), pluginId);',
  });
  await install('First');
  assert.equal(uiSlots.displayMetadata?.title, 'First');
  await manager.togglePlugin('tidy');
  assert.equal(uiSlots.displayMetadata.title, song.title);
  await manager.togglePlugin('tidy');
  assert.equal(uiSlots.displayMetadata.title, 'First');
  await install('Second');
  assert.equal(uiSlots.displayMetadata.title, 'Second');
  await manager.uninstallPlugin('tidy');
  assert.equal(uiSlots.displayMetadata.title, song.title);
});

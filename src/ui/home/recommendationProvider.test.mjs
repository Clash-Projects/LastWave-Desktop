import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/server';
import { render } from 'svelte/server';
import { getPlatformAudioCopy } from '../../features/audio_output/platformAudio.ts';
import { buildOrderedHomeEntries } from './homeShelfOrder.ts';

const read = (file) => readFileSync(new URL(file, import.meta.url), 'utf8');
const page = compile(read('./HomePage.svelte'), { generate: 'server', css: 'external' }).js.code
  .replace(/^import .*;$/gm, '')
  .replace('export default function', 'return function');

// Render the page at the boundary where it hands the visible tracks to the spotlight.
function renderHome(source, connected, shelves = []) {
  const settingsStore = {
    displayName: '', ytAccountName: '', ytConnected: true, homeShelves: [],
    recommendationSource: source, spotifyConnected: connected,
  };
  const libraryStore = {
    homeShelves: shelves, tracks: [{ id: 'local', title: 'Local song' }], albums: [], artists: [],
  };
  const queues = [];
  const bindings = {
    settingsStore, libraryStore, buildOrderedHomeEntries,
    WaveEntrance: (out, { children }) => children(out),
    HomeSpotlight: (_, { queue }) => queues.push(queue.map((t) => t.title)),
    SpotifyHome: (out, { hero }) => { out.push('Spotify shelves'); hero?.(out); },
    ShelfRail: () => {},
  };
  const HomePage = new Function('$', ...Object.keys(bindings), page)(runtime, ...Object.values(bindings));
  return { body: render(HomePage).body, queues };
}

const shelves = [{ title: 'Discover', tracks: [{ id: 'yt', title: 'YouTube song' }], trackCards: [], entities: [] }];

test('Spotify Home does not offer a cached YouTube queue above Spotify recommendations', () => {
  const { body, queues } = renderHome('spotify', true, shelves);
  assert.match(body, /Spotify shelves/);
  assert.deepEqual(queues, []);
});

test('Spotify Home does not substitute the local library while the YouTube feed is empty', () => {
  const { body, queues } = renderHome('spotify', true);
  assert.match(body, /Spotify shelves/);
  assert.deepEqual(queues, []);
});

test('YouTube selection and a disconnected Spotify account retain the YouTube spotlight', () => {
  for (const [source, connected] of [['youtube', true], ['spotify', false]]) {
    const { body, queues } = renderHome(source, connected, shelves);
    assert.doesNotMatch(body, /Spotify shelves/);
    assert.deepEqual(queues, [['YouTube song']]);
  }
});

test('Settings search finds the provider control by name and by what it changes', () => {
  const code = stripTypeScriptTypes(read('../settings/settingsSearch.ts'))
    .replace(/^import .*;$/gm, '').replaceAll('export function', 'function');
  const search = new Function('getPlatformAudioCopy', code + '\nreturn searchSettings;')(getPlatformAudioCopy);
  for (const query of ['recommendation provider', 'spotify home', 'spotify mixes', 'spotify discover', 'spotify radio']) {
    assert.equal(search(query)[0]?.id, 'integrations.spotify', query);
  }
});

import assert from 'node:assert/strict';
import { after, test } from 'node:test';
import { mockIPC } from '@tauri-apps/api/mocks';
import { createServer } from 'vite';

// Load the actual page, translations and track mapper without opening a port.
const vite = await createServer({
  server: { middlewareMode: true, watch: null, hmr: false },
  optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const { render } = await vite.ssrLoadModule('svelte/server');
const { default: SearchPage } = await vite.ssrLoadModule('/src/ui/search/SearchPage.svelte');
const { settingsStore } = await vite.ssrLoadModule('/src/state/settings.svelte.ts');
const { fetchVideoResults, openSearchResult } = await vite.ssrLoadModule('/src/ui/search/searchResults.ts');

test('an artist search offers a Videos filter even without song results', () => {
  settingsStore.language = 'en';
  const { body } = render(SearchPage, { props: { initialQuery: 'Test Artist' } });
  const buttons = [...body.matchAll(/<button\b[^>]*>([\s\S]*?)<\/button>/g)]
    .map((match) => match[1].replace(/<[^>]+>/g, '').trim());
  assert.ok(buttons.includes('Videos'), `Missing Videos filter in ${buttons.join(', ')}`);
});

test('video search sends the selected YouTube ID to the player', async (t) => {
  globalThis.window = {};
  t.after(() => { delete globalThis.window; });
  let played;
  mockIPC((command, args) => {
    if (command === 'library_search_history_load') return [];
    if (command === 'player_play') {
      played = args.track;
      return;
    }
    assert.equal(command, 'yt_search_videos');
    assert.deepEqual(args, { query: 'Test Artist', limit: 20 });
    return [
      { videoId: '', title: 'Unavailable', artist: 'Test Artist' },
      { videoId: 'example1234', title: 'Live set', artist: 'Test Artist', durationSeconds: 182 },
    ];
  });
  const videos = await fetchVideoResults('Test Artist', 20);
  assert.equal(videos.length, 1);
  openSearchResult({ kind: 'track', item: videos[0] }, 'Test Artist');
  assert.equal(played.videoId, 'example1234');
  assert.equal(played.title, 'Live set');
  assert.equal(played.durationMs, 182000);
});

test('a failed or empty video search can be retried for the same query', async (t) => {
  globalThis.window = {};
  t.after(() => { delete globalThis.window; });
  mockIPC(() => { throw new Error('Network error'); });
  await assert.rejects(fetchVideoResults('Live', 10), /Network error/);
  mockIPC(() => []);
  assert.deepEqual(await fetchVideoResults('Live', 10), []);
  mockIPC(() => [{ videoId: 'concert1234', title: 'Live performance', artist: 'Test Artist' }]);
  assert.equal((await fetchVideoResults('Live', 10))[0].videoId, 'concert1234');
  mockIPC(() => []);
  assert.equal((await fetchVideoResults('Live', 10))[0].videoId, 'concert1234');
  assert.deepEqual(await fetchVideoResults('Live', 20), []);
});

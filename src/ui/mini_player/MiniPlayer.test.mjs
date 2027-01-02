import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { createServer } from 'vite';

const cacheDir = mkdtempSync(join(tmpdir(), 'lastwave-mini-'));
const vite = await createServer({
  configLoader: 'runner',
  cacheDir,
  server: { middlewareMode: true, watch: null, hmr: false },
  optimizeDeps: { noDiscovery: true },
});
after(async () => {
  await vite.close();
  rmSync(cacheDir, { recursive: true, force: true });
});

const { render } = await vite.ssrLoadModule('svelte/server');
const { default: MiniPlayer } = await vite.ssrLoadModule('/src/ui/mini_player/MiniPlayer.svelte');
const { settingsStore } = await vite.ssrLoadModule('/src/state/settings.svelte.ts');
const { playerStore } = await vite.ssrLoadModule('/src/state/player.svelte.ts');
const track = { id: '1', title: 'Song', artist: 'Artist', artworkUrl: '', durationSec: 180 };

for (const style of ['classic', 'compact', 'card', 'ambient', 'lyrics', 'empty']) {
  function buttonLabels(tiling) {
    settingsStore.tilingWindowManager = tiling;
    settingsStore.miniPlayerStyle = style === 'empty' ? 'classic' : style;
    playerStore.queue = style === 'empty' ? [] : [track];
    const { body } = render(MiniPlayer);
    return Array.from(body.matchAll(/<button\b[^>]*aria-label="([^"]+)"/g), (match) => match[1]);
  }

  test(`${style} mini player keeps Expand but hides window buttons on tiling desktops`, () => {
    const labels = buttonLabels(true);
    assert.ok(labels.includes(style === 'compact' ? 'Expand to window' : 'Expand'));
    assert.deepEqual(labels.filter((label) => label === 'Minimize' || label === 'Close'), []);
  });

  test(`${style} mini player keeps its window buttons on other desktops`, () => {
    const labels = buttonLabels(false);
    assert.ok(labels.includes('Close'));
    assert.equal(labels.includes('Minimize'), style !== 'compact');
  });
}

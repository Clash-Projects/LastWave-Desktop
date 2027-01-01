import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { sizedArtworkUrl } from '../../lib/artworkUrl.ts';
import { accentFromPalette, paletteFromPixels, themeBaseFromPalette } from '../../ui/theme/artworkPalette.ts';

const source = stripTypeScriptTypes(
  readFileSync(new URL('./artworkPalette.svelte.ts', import.meta.url), 'utf8'),
).replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');
const compiled = compileModule(source, { filename: 'artworkPalette.svelte.js', generate: 'client' }).js.code
  .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
  .replace(/\bexport /g, '');

function createHarness() {
  const images = [];
  let draws = 0;
  let pixels = [200, 30, 40, 255];
  const bindings = {
    sizedArtworkUrl, accentFromPalette, paletteFromPixels, themeBaseFromPalette,
    Image: class {
      onload = null;
      onerror = null;
      src = '';
      constructor() { images.push(this); }
      removeAttribute(name) { if (name === 'src') this.src = ''; }
    },
    document: { createElement: () => ({ getContext: () => ({
      drawImage: () => { draws += 1; },
      getImageData: () => ({ data: pixels }),
    }) }) },
  };
  const store = new Function('$', ...Object.keys(bindings), compiled + '\nreturn artworkPalette;')(
    runtime, ...Object.values(bindings),
  );
  return { store, images, draws: () => draws, pixels: (next) => { pixels = next; },
    pending: () => images.filter((img) => img.src && (img.onload || img.onerror)).length };
}

function assertReleased(img) {
  assert.equal(img.onload, null);
  assert.equal(img.onerror, null);
  assert.equal(img.src, '');
}

test('track changes retain only the current palette image request and clearing releases it', (t) => {
  const h = createHarness();
  for (let i = 0; i < 1000; i += 1) h.store.load('https://art.test/' + i + '.jpg');
  t.diagnostic('pending palette images after 1,000 track changes: ' + h.pending());
  assert.equal(h.pending(), 1);
  for (const img of h.images.slice(0, -1)) assertReleased(img);
  h.store.load('');
  assert.equal(h.pending(), 0);
  assertReleased(h.images.at(-1));
  assert.equal(h.store.palette, null);
});

test('loading the same cover while pending reuses its image request', () => {
  const h = createHarness();
  for (let i = 0; i < 20; i += 1) h.store.load('https://art.test/cover.jpg');
  assert.equal(h.images.length, 1);
  h.images[0].onload();
  assert.equal(h.draws(), 1);
  assertReleased(h.images[0]);
});

test('a stale load callback cannot extract pixels or replace the current palette', () => {
  const h = createHarness();
  h.store.load('https://art.test/old.jpg');
  const stale = h.images[0].onload;
  h.store.load('https://art.test/current.jpg');
  h.images[1].onload();
  const current = h.store.palette;
  h.pixels([30, 40, 200, 255]);
  stale();
  assert.equal(h.draws(), 1);
  assert.deepEqual(h.store.palette, current);
  assertReleased(h.images[0]);
  assertReleased(h.images[1]);
});

test('cache hits cancel a pending cover and keep the last successful palette', () => {
  const h = createHarness();
  h.store.load('https://art.test/cached.jpg');
  h.images[0].onload();
  const cached = h.store.palette;
  h.store.load('https://art.test/pending.jpg');
  assert.deepEqual(h.store.palette, cached);
  h.store.load('https://art.test/cached.jpg');
  assert.equal(h.images.length, 2);
  assert.deepEqual(h.store.palette, cached);
  assertReleased(h.images[1]);
  assert.equal(h.pending(), 0);
});

test('failed palette loads release their handlers and keep the last good palette', () => {
  const h = createHarness();
  h.store.load('https://art.test/good.jpg');
  h.images[0].onload();
  const good = h.store.palette;
  h.store.load('https://art.test/broken.jpg');
  h.images[1].onerror();
  assert.deepEqual(h.store.palette, good);
  assertReleased(h.images[1]);
  h.store.load('https://art.test/broken.jpg');
  assert.equal(h.images.length, 2);
  assert.equal(h.pending(), 0);
});

// Run with: node --conditions=browser --test src/lib/plugins/pluginDetails.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { flushSync, untrack } from 'svelte';

// Compile the production runes against the real Svelte client runtime. Only
// unrelated application imports are removed; hydration is exercised unchanged.
function compile(source, filename, bindings, result) {
  const js = compileModule(source, { filename, generate: 'client' }).js.code
    .replace(/^import .* from ['"]svelte\/internal\/client['"];?$/m, '')
    .replace(/\bexport /g, '');
  return new Function('$', ...Object.keys(bindings), `${js}\nreturn ${result};`)(
    runtime, ...Object.values(bindings)
  );
}

const managerSource = stripTypeScriptTypes(
  readFileSync(new URL('./pluginManager.svelte.ts', import.meta.url), 'utf8')
).replace(/^import[\s\S]*?from ['"][^'"]+['"];?\r?\n/gm, '');

function createManager() {
  return compile(managerSource, 'pluginManager.svelte.js', {
    normalizeAuthorObject: (author) => author,
    normalizePreviews: () => [],
    parsePaletteTokens: JSON.parse,
  }, 'pluginManager');
}

const modalSource = readFileSync(
  new URL('../../ui/settings/PluginDetailModal.svelte', import.meta.url), 'utf8'
);
const effects = parse(modalSource, { modern: true }).instance.content.body.filter(
  (node) => node.type === 'ExpressionStatement' && node.expression.callee?.name === '$effect'
);
const selectionEffect = modalSource.slice(effects[1].start, effects[1].end);
const createHarness = compile(`
  function createHarness(pluginManager) {
    let selection = $state(null);
    let activeSlide = $state(0);
    let failedImgs = $state({});
    let fallbackImgs = $state({});
    ${selectionEffect}
    return {
      select(value) { selection = value; },
      nextSlide() { activeSlide += 1; },
      get activeSlide() { return activeSlide; }
    };
  }
`, 'detailEffect.svelte.js', { untrack }, 'createHarness');

function entry(type = 'theme', id = type) {
  return { id, name: id, type, version: '1.0.0', source: 'official', path: `plugins/${id}` };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

for (const type of ['theme', 'snippet', 'widget', 'palette']) {
  test(`${type}: opening details stays responsive and loads fetched metadata`, async () => {
    const manager = createManager();
    const gate = deferred();
    const requests = [];
    manager.fetchAssetText = async (_ref, file) => {
      requests.push(file);
      await gate.promise;
      if (file === 'manifest.json') return JSON.stringify(entry(type));
      if (file === 'README.md') return '# Plugin README';
      return '{"--lw-bg":"#123456"}';
    };
    let calls = 0;
    const hydrate = manager.hydratePluginDetails.bind(manager);
    manager.hydratePluginDetails = (item) => {
      assert.ok(++calls < 5, 'selection effect entered a cache feedback loop');
      return hydrate(item);
    };
    let harness;
    const cleanup = runtime.effect_root(() => { harness = createHarness(manager); });
    try {
      flushSync(() => harness.select({ kind: 'market', entry: entry(type) }));
      assert.equal(calls, 1);
      assert.equal(requests.length, 2);
      const pending = hydrate(entry(type));
      assert.equal(requests.length, 2, 'concurrent load should reuse pending work');
      flushSync(() => harness.nextSlide());
      gate.resolve();
      const details = await pending;
      flushSync();
      assert.equal(details.readme, '# Plugin README');
      assert.equal(details.manifest.type, type);
      assert.equal(details.loading, false);
      assert.equal(calls, 1);
      assert.equal(harness.activeSlide, 1, 'cache completion must not reset the carousel');
      if (type === 'palette') assert.equal(details.paletteTokens['--lw-bg'], '#123456');
      flushSync(() => harness.select(null));
      flushSync(() => harness.select({ kind: 'market', entry: entry(type) }));
      assert.equal(calls, 2);
      assert.equal(requests.length, type === 'palette' ? 3 : 2);
    } finally {
      gate.resolve();
      cleanup();
    }
  });
}

test('failed metadata requests settle and can be retried', async () => {
  const manager = createManager();
  let requests = 0;
  manager.fetchAssetText = async () => { requests++; throw new Error('offline'); };
  const first = manager.hydratePluginDetails(entry());
  const second = manager.hydratePluginDetails(entry());
  assert.equal(first, second);
  assert.equal((await first).loading, false);
  assert.equal(requests, 2);
  manager.fetchAssetText = async (_ref, file) => {
    requests++;
    return file === 'README.md' ? '# Recovered' : JSON.stringify(entry());
  };
  assert.equal((await manager.hydratePluginDetails(entry())).readme, '# Recovered');
  assert.equal(requests, 4);
});

test('switching selections keeps concurrent results under their own cache keys', async () => {
  const manager = createManager();
  const slow = deferred();
  manager.fetchAssetText = async (ref, file) => {
    if (ref.path === 'plugins/slow') await slow.promise;
    return file === 'README.md' ? ref.path : JSON.stringify(entry('theme', ref.path));
  };
  const first = manager.hydratePluginDetails(entry('theme', 'slow'));
  await manager.hydratePluginDetails(entry('widget', 'fast'));
  slow.resolve();
  await first;
  assert.equal(manager.detailsCache['slow@1.0.0'].readme, 'plugins/slow');
  assert.equal(manager.detailsCache['fast@1.0.0'].readme, 'plugins/fast');
});

test('installed local plugins settle without a remote request', async () => {
  const manager = createManager();
  manager.fetchAssetText = () => { throw new Error('unexpected remote request'); };
  const manifest = { ...entry('widget'), source: undefined };
  const details = await manager.hydratePluginDetails({ manifest });
  assert.equal(details.manifest.id, manifest.id);
  assert.equal(details.loading, false);
});

test('a missing README preserves the manifest and finishes loading', async () => {
  const manager = createManager();
  manager.fetchAssetText = async (_ref, file) => {
    if (file === 'README.md') throw new Error('HTTP 404');
    return JSON.stringify(entry());
  };
  const details = await manager.hydratePluginDetails(entry());
  assert.equal(details.manifest.id, 'theme');
  assert.equal(details.readme, undefined);
  assert.equal(details.loading, false);
});

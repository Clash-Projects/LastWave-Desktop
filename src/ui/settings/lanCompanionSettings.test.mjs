import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Run the component's state and handlers without a DOM or a running LAN host.
const source = readFileSync(new URL('./LanCompanionSettings.svelte', import.meta.url), 'utf8');
const script = parse(source, { modern: true }).instance.content.body
  .filter((node) => node.type !== 'ImportDeclaration')
  .map((node) => source.slice(node.start, node.end)).join('\n');
const compiled = compileModule(`
  function createSettings(ipcInvokeOrThrow, onMount) {
    ${stripTypeScriptTypes(script)}
    return {
      refresh, configure, allowLibrarySync, pair, revoke,
      get status() { return status; },
      get pairing() { return pairing; },
      get error() { return error; },
    };
  }
`, { filename: 'settings.svelte.js', generate: 'client' }).js.code.replace(/^import .*$/gm, '');
const createSettings = new Function('$', compiled + '\nreturn createSettings;')(runtime);

const listening = {
  addresses: [{ ip: '192.0.2.5', name: 'LAN', recommended: true }],
  listening: '192.0.2.5:8000', preferredAddress: '192.0.2.5',
  paired: false, librarySyncEnabled: false, canAllowFirewall: false,
};
const paired = { ...listening, paired: true };
const code = { code: 'sample', expiresInSeconds: 120, qrWidth: 1, qrModules: [true] };

async function setup(t, initial = listening) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const replies = { companion_status: initial, companion_pair_code: code };
  let page;
  const dispose = runtime.effect_root(() => {
    page = createSettings(async (command) => replies[command], () => {});
  });
  t.after(dispose);
  await page.refresh();
  return { page, replies };
}

for (const [action, command, run, next] of [
  ['disabling the remote', 'companion_configure', (page) => page.configure(false),
    { ...paired, listening: null, preferredAddress: null }],
  ['revoking pairing', 'companion_revoke', (page) => page.revoke(), listening],
  ['enabling library sync', 'companion_allow_library_sync', (page) => page.allowLibrarySync(true),
    { ...paired, librarySyncEnabled: true }],
]) {
  test(`a delayed status poll cannot undo ${action}`, async (t) => {
    const { page, replies } = await setup(t, paired);
    const old = Promise.withResolvers();
    replies.companion_status = old.promise;
    const poll = page.refresh();
    replies[command] = next;
    await run(page);
    old.resolve(paired);
    await poll;
    assert.deepEqual(page.status, next);
  });
}

test('only one poll can update the page at a time and polling resumes after it settles', async (t) => {
  const { page, replies } = await setup(t);
  const slow = Promise.withResolvers();
  replies.companion_status = slow.promise;
  const poll = page.refresh();
  replies.companion_status = paired;
  await page.refresh();
  assert.equal(page.status.paired, false);
  slow.resolve(listening);
  await poll;
  await page.refresh();
  assert.equal(page.status.paired, true);
});

test('an earlier poll failure cannot replace the result of a new pairing request', async (t) => {
  const { page, replies } = await setup(t);
  const old = Promise.withResolvers();
  replies.companion_status = old.promise;
  const poll = page.refresh();
  await page.pair();
  old.reject(new Error('offline'));
  await poll;
  assert.equal(page.error, '');
  assert.equal(page.pairing.code, 'sample');
});

test('the first confirmed pairing retires the one-time code even on the same address', async (t) => {
  const { page, replies } = await setup(t);
  await page.pair();
  assert.equal(page.pairing.code, 'sample');
  replies.companion_status = paired;
  await page.refresh();
  assert.equal(page.pairing, null);
});

test('library sync can report the completed pairing before the next poll', async (t) => {
  const { page, replies } = await setup(t);
  await page.pair();
  replies.companion_allow_library_sync = { ...paired, librarySyncEnabled: true };
  await page.allowLibrarySync(true);
  assert.equal(page.pairing, null);
});

test('an already paired phone does not hide a replacement code before expiry', async (t) => {
  const { page } = await setup(t, paired);
  await page.pair();
  await page.refresh();
  assert.equal(page.pairing.code, 'sample');
  t.mock.timers.tick(120_000);
  assert.equal(page.pairing, null);
});

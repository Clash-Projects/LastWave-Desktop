import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { setImmediate as settle } from 'node:timers/promises';
import { compileModule, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';

// Run the chooser's instance script with controllable desktop requests and events.
const source = readFileSync(new URL('./YtProfileChooser.svelte', import.meta.url), 'utf8');
const { body, end } = parse(source, { modern: true }).instance.content;
const importsEnd = body.findLast((node) => node.type === 'ImportDeclaration').end;
const script = stripTypeScriptTypes(source.slice(importsEnd, end));
const compiled = compileModule(`
  function chooser() {
    ${script}
    return { get stale() { return isStale; }, get accounts() { return profiles; }, handleSwitchIdentity };
  }
`, { filename: 'chooser.svelte.js' }).js.code.replace(/^import .*;$/gm, '');

function mountChooser(t, { status, profiles = () => [], ready }) {
  let mount;
  let notify;
  const bindings = {
    onMount: (fn) => { mount = fn; },
    isTauriRuntime: () => true,
    ipcListen: async (name, listener) => {
      assert.equal(name, 'yt-auth-stale');
      await ready;
      notify = listener;
      return () => { notify = undefined; };
    },
    ipcInvoke: async (command) => {
      if (command === 'yt_is_auth_stale') return status();
      if (command === 'yt_list_profiles') return profiles();
      return null;
    },
    ipcInvokeOrThrow: async (command, { accountId }) => {
      assert.equal(command, 'yt_switch_identity');
      return { connected: true, accountId };
    },
    settingsStore: { ytConnected: true },
    featuresStore: { showToast() {} },
    libraryStore: { setYtIdentity() {}, loadHomeFeed() {}, loadLocalStorage() {}, loadYtLikedSongs() {} },
  };
  const view = new Function('$', ...Object.keys(bindings), compiled + '\nreturn chooser();')(
    runtime, ...Object.values(bindings),
  );
  const unmount = mount();
  t.after(() => { if (notify) unmount(); });
  return { view, emit: (stale) => notify(stale), unmount };
}

test('a slow account list cannot bring back the expiry warning after startup recovery', async (t) => {
  const list = Promise.withResolvers();
  const { view, emit } = mountChooser(t, { status: () => true, profiles: () => list.promise });
  await settle();
  emit(false);
  list.resolve([{ accountId: 'saved' }]);
  await settle();
  assert.equal(view.accounts[0].accountId, 'saved');
  assert.equal(view.stale, false);
});

test('an expired session is visible before the saved accounts finish loading', async (t) => {
  const list = Promise.withResolvers();
  const { view } = mountChooser(t, { status: () => true, profiles: () => list.promise });
  await settle();
  assert.equal(view.stale, true);
  list.resolve([]);
});

for (const [event, stale] of [['expiry', true], ['recovery', false]]) {
  test(`a live ${event} event wins over an earlier status request`, async (t) => {
    const read = Promise.withResolvers();
    const { view, emit } = mountChooser(t, { status: () => read.promise });
    await settle();
    emit(stale);
    read.resolve(!stale);
    await settle();
    assert.equal(view.stale, stale);
  });
}

test('a recovery during listener setup is reflected by the initial status', async (t) => {
  const ready = Promise.withResolvers();
  let expired = true;
  const status = t.mock.fn(() => expired);
  const { view } = mountChooser(t, { status, ready: ready.promise });
  await settle();
  expired = false;
  ready.resolve();
  await settle();
  assert.equal(status.mock.callCount(), 1);
  assert.equal(view.stale, false);
});

test('switching accounts discards the old account status and profile list', async (t) => {
  const oldStatus = Promise.withResolvers();
  const oldList = Promise.withResolvers();
  let switched = false;
  const { view } = mountChooser(t, {
    status: () => switched ? false : oldStatus.promise,
    profiles: () => switched ? [{ accountId: 'new' }] : oldList.promise,
  });
  await settle();
  switched = true;
  await view.handleSwitchIdentity('new', '');
  await settle();
  assert.equal(view.accounts[0].accountId, 'new');
  oldStatus.resolve(true);
  oldList.resolve([{ accountId: 'old' }]);
  await settle();
  assert.equal(view.stale, false);
  assert.equal(view.accounts[0].accountId, 'new');
});

test('a session can expire again after recovery', async (t) => {
  const { view, emit } = mountChooser(t, { status: () => true });
  await settle();
  assert.equal(view.stale, true);
  emit(false);
  assert.equal(view.stale, false);
  emit(true);
  assert.equal(view.stale, true);
});

test('closing Settings discards pending status and profile replies', async (t) => {
  const read = Promise.withResolvers();
  const list = Promise.withResolvers();
  const { view, unmount } = mountChooser(t, { status: () => read.promise, profiles: () => list.promise });
  await settle();
  unmount();
  read.resolve(true);
  list.resolve([{ accountId: 'saved' }]);
  await settle();
  assert.equal(view.stale, false);
  assert.equal(view.accounts.length, 0);
});

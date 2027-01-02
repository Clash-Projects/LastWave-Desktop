import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { emit } from '@tauri-apps/api/event';
import { mockIPC } from '@tauri-apps/api/mocks';
import { flushSync } from 'svelte';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import * as ipc from '../../lib/ipc.ts';

// Exercise the dialog's script through the real IPC wrappers, including their error handling.
const script = readFileSync(new URL('./UpdateDialog.svelte', import.meta.url), 'utf8').split('</script>')[0];
const source = compile(script + `
  export { install, cancelDownload };
  export function select(name: string) { assetName = name; }
  export function readState() { return { downloading, progress, errorMsg }; }
</script>`, { filename: 'UpdateDialog.svelte', generate: 'client' }).js.code
  .replace(/^import [\s\S]*?;$/gm, '').replace('export default ', '');

function setup(t) {
  globalThis.window = { crypto: globalThis.crypto };
  const installs = [];
  let cancels = 0;
  mockIPC((command, args) => {
    if (command === 'updates_cancel') {
      cancels++;
      return null;
    }
    assert.equal(command, 'updates_install');
    const request = Promise.withResolvers();
    installs.push({ ...request, assetName: args.assetName });
    return request.promise;
  }, { shouldMockEvents: true });
  const windowState = { availableUpdate: { htmlUrl: 'https://github.com/Clash-Projects/LastWave-Desktop/releases' } };
  const bindings = { ...ipc, getVersion: async () => '3.1.0', windowState };
  const create = new Function('$', ...Object.keys(bindings), source + '\nreturn UpdateDialog;')(
    runtime, ...Object.values(bindings),
  );
  let dialog;
  const destroy = runtime.effect_root(() => { dialog = create(null, {}); });
  t.after(async () => {
    destroy();
    await new Promise(setImmediate); // Let Tauri unregister progress listeners.
    delete globalThis.window;
  });
  flushSync();
  return { dialog, installs, cancels: () => cancels };
}

test('a download interrupted at 60% reports the failure and retries the selected package', async (t) => {
  const { dialog, installs } = setup(t);
  dialog.select('LastWave.deb');
  const first = dialog.install();
  flushSync();
  await emit('updates:progress', { received: 600, total: 1000 });
  assert.equal(dialog.readState().progress, 0.6);
  installs[0].reject('http error: error decoding response body');
  await first;
  assert.equal(dialog.readState().downloading, false);
  assert.match(dialog.readState().errorMsg, /60%.*GitHub/);

  const retry = dialog.install();
  assert.deepEqual(dialog.readState(), { downloading: true, progress: 0, errorMsg: '' });
  assert.deepEqual(installs.map((i) => i.assetName), ['LastWave.deb', 'LastWave.deb']);
  installs[1].resolve(null);
  await retry;
  assert.deepEqual(dialog.readState(), { downloading: false, progress: 0, errorMsg: '' });
});

test('a package size mismatch before the first progress event is visible without a percentage', async (t) => {
  const { dialog, installs } = setup(t);
  const attempt = dialog.install();
  assert.equal(installs[0].assetName, null);
  installs[0].reject('downloaded file size mismatch: expected 1000 bytes, got 0 bytes');
  await attempt;
  assert.match(dialog.readState().errorMsg, /size mismatch/i);
  assert.doesNotMatch(dialog.readState().errorMsg, /%/);
});

test('a network cancellation reports a failure without displaying the signed download URL', async (t) => {
  const { dialog, installs } = setup(t);
  const attempt = dialog.install();
  installs[0].reject('http error: request cancelled for url (https://example.test/file?signature=private)');
  await attempt;
  assert.match(dialog.readState().errorMsg, /download failed/i);
  assert.doesNotMatch(dialog.readState().errorMsg, /example.test|signature/);
});

test('cancelling keeps the shared updater busy until the old download settles', async (t) => {
  const { dialog, installs, cancels } = setup(t);
  const first = dialog.install();
  dialog.cancelDownload();
  dialog.cancelDownload();
  void dialog.install();
  assert.equal(installs.length, 1);
  assert.equal(cancels(), 1);
  installs[0].reject('update download cancelled');
  await first;
  assert.equal(dialog.readState().errorMsg, '');
  const retry = dialog.install();
  installs[1].resolve(null);
  await retry;
  assert.equal(dialog.readState().downloading, false);
});

test('a cancel during the release check is reapplied once if the transfer starts anyway', async (t) => {
  const { dialog, installs, cancels } = setup(t);
  const attempt = dialog.install();
  flushSync();
  dialog.cancelDownload();
  assert.equal(cancels(), 1);
  await emit('updates:progress', { received: 1, total: 1000 });
  await emit('updates:progress', { received: 2, total: 1000 });
  assert.equal(cancels(), 2);
  installs[0].reject('http error: connection closed');
  await attempt;
  assert.equal(dialog.readState().errorMsg, '');
});

test('a successful install with no return value does not report a failure', async (t) => {
  const { dialog, installs } = setup(t);
  const attempt = dialog.install();
  installs[0].resolve(null);
  await attempt;
  assert.equal(dialog.readState().errorMsg, '');
  assert.equal(dialog.readState().downloading, false);
});

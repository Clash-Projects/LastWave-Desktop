import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { setBoundedMap } from '../../lib/boundedCache.ts';

const loaderSource = stripTypeScriptTypes(
  readFileSync(new URL('./artistPageLoader.ts', import.meta.url), 'utf8'),
).replace(/^import .*from ['"][^'"]+['"];?\r?\n/gm, '');
const loaderExports = [...loaderSource.matchAll(/^export (?:async )?function (\w+)/gm)].map((match) => match[1]);
const followHandler = stripTypeScriptTypes(
  readFileSync(new URL('./ArtistDetailPage.svelte', import.meta.url), 'utf8')
    .match(/  async function toggleFollow\(\) \{[\s\S]*?\n  \}/)[0],
);

function createHarness({ initiallySubscribed = false, saveSucceeds = true, deferFetch = false } = {}) {
  let backendSubscribed = initiallySubscribed;
  let finishFetch;
  let sendUpdate;
  const calls = [];
  const ipcInvoke = async (command, args) => {
    calls.push({ command, args });
    if (command === 'yt_fetch_artist_page') {
      const response = { name: 'An Artist', channelId: 'channel-1', subscribed: backendSubscribed, songs: [], shelves: [] };
      return deferFetch ? new Promise((resolve) => { finishFetch = () => resolve(response); }) : response;
    }
    if (command === 'yt_set_artist_subscribed') {
      if (saveSucceeds === 'reject') throw new Error('Offline');
      if (saveSucceeds) backendSubscribed = args.subscribed;
      return saveSucceeds;
    }
    return null;
  };
  const loader = new Function('ipcInvoke', 'Channel', 'setBoundedMap',
    `${loaderSource.replace(/\bexport /g, '')}\nreturn { ${loaderExports.join(', ')} };`,
  )(ipcInvoke, class { constructor(onMessage) { sendUpdate = onMessage; } }, setBoundedMap);
  const settingsStore = { ytConnected: true, ytAccountEmail: 'artist@test.invalid', ytAccountName: 'Artist test' };
  const accountScope = JSON.stringify([settingsStore.ytAccountEmail, settingsStore.ytAccountName]);
  const bindings = { ...loader, ipcInvoke, settingsStore, accountScope,
    effectiveArtistId: 'artist-1', libraryStore: {}, featuresStore: { showToast() {} },
  };
  const page = new Function(...Object.keys(bindings), `
    let channelId = '';
    let subscribed = false;
    let followBusy = false;
    ${followHandler}
    return {
      toggleFollow,
      visit: () => new Promise((resolve) => {
        channelId = '';
        subscribed = false;
        subscribeToArtistPage(effectiveArtistId, accountScope, (page, complete) => {
          if (page?.channelId && page.channelId !== channelId) {
            channelId = page.channelId;
            subscribed = Boolean(page.subscribed);
          }
          if (complete) resolve(subscribed);
        });
      }),
      get subscribed() { return subscribed; },
    };
  `)(...Object.values(bindings));
  const readPage = (browseId = 'artist-1', scope = accountScope) => new Promise((resolve) => {
    loader.subscribeToArtistPage(browseId, scope, (page, complete) => {
      if (complete) resolve(page);
    });
  });
  return {
    page, calls, readPage,
    preview: (subscribed) => sendUpdate({ kind: 'preview', data: { name: 'An Artist', channelId: 'channel-1', subscribed } }),
    finishFetch: () => finishFetch(),
    get backendSubscribed() { return backendSubscribed; },
  };
}

test('a successful Follow survives returning to the cached artist page', async () => {
  const harness = createHarness();
  assert.equal(await harness.page.visit(), false);
  await harness.page.toggleFollow();
  assert.equal(harness.backendSubscribed, true);
  assert.equal(harness.page.subscribed, true);
  assert.equal(await harness.page.visit(), true);
  assert.equal(harness.calls.filter(({ command }) => command === 'yt_fetch_artist_page').length, 1);
  assert.deepEqual(harness.calls.find(({ command }) => command === 'yt_set_artist_subscribed').args, {
    channelId: 'channel-1', subscribed: true,
  });
});

test('a successful Unfollow survives returning to the cached artist page', async () => {
  const harness = createHarness({ initiallySubscribed: true });
  assert.equal(await harness.page.visit(), true);
  await harness.page.toggleFollow();
  assert.equal(harness.backendSubscribed, false);
  assert.equal(harness.page.subscribed, false);
  assert.equal(await harness.page.visit(), false);
});

test('a rejected Follow leaves the cached subscription unchanged', async () => {
  const harness = createHarness({ saveSucceeds: false });
  assert.equal(await harness.page.visit(), false);
  await harness.page.toggleFollow();
  assert.equal(harness.backendSubscribed, false);
  assert.equal(harness.page.subscribed, false);
  assert.equal(await harness.page.visit(), false);
});

test('a rejected Unfollow leaves the cached subscription unchanged', async () => {
  const harness = createHarness({ initiallySubscribed: true, saveSucceeds: false });
  await harness.page.visit();
  await harness.page.toggleFollow();
  assert.equal(harness.backendSubscribed, true);
  assert.equal(await harness.page.visit(), true);
});

test('a failed subscription request preserves the cache and permits another visit', async () => {
  const harness = createHarness({ saveSucceeds: 'reject' });
  await harness.page.visit();
  await harness.page.toggleFollow();
  assert.equal(harness.backendSubscribed, false);
  assert.equal(await harness.page.visit(), false);
});

test('following an artist does not change another account cache', async () => {
  const harness = createHarness();
  await harness.page.visit();
  await harness.readPage('artist-1', 'another-account');
  await harness.page.toggleFollow();
  assert.equal((await harness.readPage()).subscribed, true);
  assert.equal((await harness.readPage('artist-1', 'another-account')).subscribed, false);
});

test('following an artist does not change another artist cache', async () => {
  const harness = createHarness();
  await harness.page.visit();
  await harness.readPage('artist-2');
  await harness.page.toggleFollow();
  assert.equal((await harness.readPage()).subscribed, true);
  assert.equal((await harness.readPage('artist-2')).subscribed, false);
});

test('late artist page updates and completion preserve a confirmed subscription change', async () => {
  for (const initiallySubscribed of [false, true]) {
    const harness = createHarness({ initiallySubscribed, deferFetch: true });
    const visit = harness.page.visit();
    harness.preview(initiallySubscribed);
    await harness.page.toggleFollow();
    harness.preview(initiallySubscribed);
    harness.finishFetch();
    await visit;
    assert.equal(harness.backendSubscribed, !initiallySubscribed);
    assert.equal((await harness.readPage()).subscribed, !initiallySubscribed);
    assert.equal(await harness.page.visit(), !initiallySubscribed);
  }
});

test('a rejected change does not override an in-flight artist page', async () => {
  const harness = createHarness({ saveSucceeds: false, deferFetch: true });
  const visit = harness.page.visit();
  harness.preview(false);
  await harness.page.toggleFollow();
  harness.finishFetch();
  assert.equal(await visit, false);
  assert.equal((await harness.readPage()).subscribed, false);
});

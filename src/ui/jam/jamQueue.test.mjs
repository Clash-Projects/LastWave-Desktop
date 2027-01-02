import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { compile } from 'svelte/compiler';
import * as runtime from 'svelte/internal/server';
import { render } from 'svelte/server';

// Supply the room snapshot before rendering, without mounting Tauri listeners or timers.
const source = readFileSync(new URL('./JamPage.svelte', import.meta.url), 'utf8');
const page = compile(source.replace('</script>', 'applySnapshot({ ...snap, ...room });\n</script>'), {
  filename: 'JamPage.svelte',
  generate: 'server',
}).js.code.replace(/^import .*;$/gm, '').replace('export default', 'return');

function track(id) {
  return { id: String(id), title: 'Track ' + id, artist: 'Artist' };
}

function renderedQueue(snapshot, upcoming) {
  const noop = () => {};
  const bindings = {
    $: runtime, onMount: noop, settingsStore: {}, featuresStore: {},
    Buttons: noop, Input: noop, WaveIcon: noop,
    room: { phase: 'active', userId: 'host', hostId: 'host', isHost: true, ...snapshot },
    playerStore: { upcoming: upcoming.map((id, queueIndex) => ({ queueIndex, track: track(id) })) },
  };
  const JamPage = new Function(...Object.keys(bindings), page)(...Object.values(bindings));
  const { body } = render(JamPage);
  const ids = [...body.matchAll(/Track (\d+)/g)].map((match) => Number(match[1]));
  if (!ids.length) assert.match(body, /Nothing queued/);
  return ids;
}

test('the main host sees the full play order even after a five-track room update', () => {
  const queue = [1, 2, 3, 4, 5].map(track);
  assert.deepEqual(renderedQueue({ queue }, [4, 6, 1, 7, 5, 2, 3]), [4, 6, 1, 7, 5, 2, 3]);
});

test('clearing the host queue removes stale room tracks immediately', () => {
  assert.deepEqual(renderedQueue({ queue: [track(1)] }, []), []);
});

test('guests see every received track in order, including repeats', () => {
  const queue = [1, 2, 3, 4, 5, 2, 7].map(track);
  assert.deepEqual(renderedQueue({ userId: 'guest', isHost: false, queue }, [8]), [1, 2, 3, 4, 5, 2, 7]);
});

test('co-hosts see an empty room queue even when their own player has tracks', () => {
  assert.deepEqual(renderedQueue({ userId: 'cohost', coHostId: 'cohost' }, [9]), []);
});

test('a station admin sees the station queue even when their player has other tracks', () => {
  assert.deepEqual(renderedQueue({ radio: true, queue: [track(8)] }, [9]), [8]);
});

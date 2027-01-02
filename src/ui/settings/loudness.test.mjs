// Run with node --conditions=browser --test src/ui/settings/loudness.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { compileModule, parse } from 'svelte/compiler';
import * as runtime from 'svelte/internal/client';
import { detectHostPlatform, getPlatformAudioCopy } from '../../features/audio_output/platformAudio.ts';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const source = (path) => stripTypeScriptTypes(read(path)).replace(/^import .*$/gm, '');
const store = compileModule(source('../../state/settings.svelte.ts'), {
  filename: 'settings.svelte.js', generate: 'client',
}).js.code.replace(/^import .*$/gm, '').replace(/^export /gm, '');

// Exercise the actual dropdown handler, including the order of the two desktop calls.
const page = read('./SettingsPage.svelte');
const start = page.indexOf('<Select', page.indexOf('id="settings-group-audio.loudness"'));
const select = '<script lang="ts"></script>' + page.slice(start, page.indexOf('/>', start) + 2);
const control = parse(select, { modern: true }).fragment.nodes[0];
const handler = control.attributes.find(a => a.name === 'onchange').value.expression;
const change = stripTypeScriptTypes(select.slice(handler.start, handler.end));

function setup(initial = 'track') {
  const events = [];
  let saved = initial;
  let applied = initial;
  const gates = {};
  async function invoke(command, args) {
    if (command === 'prefs_get_all_settings') return gates.load ?? { loudnessMode: saved };
    if (command === 'prefs_set_string') {
      events.push([command, args]);
      await gates.save;
      saved = args.value;
    } else if (command === 'player_apply_audio_prefs') {
      const mode = saved;
      events.push([command, mode]);
      await gates.apply;
      applied = mode;
    }
    return null;
  }
  const bindings = {
    detectHostPlatform, isTauriRuntime: () => true, ipcInvokeOrThrow: invoke,
    ipcInvoke: (...args) => invoke(...args).catch(() => null),
  };
  const create = new Function('$', ...Object.keys(bindings),
    store + '\nreturn { settingsStore, choose: ' + change + ' };');
  const { settingsStore, choose } = create(runtime, ...Object.values(bindings));
  settingsStore.loudnessMode = initial;
  return { settingsStore, choose, events, gates, get saved() { return saved; }, get applied() { return applied; } };
}

const write = value => ['prefs_set_string', { key: 'lw_loudness_mode', value }];
const apply = mode => ['player_apply_audio_prefs', mode];

for (const [before, after] of [['track', 'off'], ['album', 'off'], ['off', 'track'], ['track', 'album']]) {
  test('normalization waits for the saved mode when switching ' + before + ' to ' + after, async () => {
    const app = setup(before);
    const save = Promise.withResolvers();
    app.gates.save = save.promise;
    const pending = app.choose(after);
    assert.deepEqual(app.events, [write(after)]);
    assert.equal(app.settingsStore.loudnessMode, before);
    assert.equal(app.settingsStore.pendingLoudnessMode, after);
    save.resolve();
    await pending;
    assert.deepEqual(app.events, [write(after), apply(after)]);
    assert.equal(app.saved, after);
    assert.equal(app.applied, after);
    assert.equal(app.settingsStore.loudnessMode, after);
    assert.equal(app.settingsStore.pendingLoudnessMode, null);
  });
}

test('an overlapping selection cannot overwrite a pending change, even while applying it', async () => {
  const app = setup();
  const applyGate = Promise.withResolvers();
  app.gates.apply = applyGate.promise;
  const pending = app.choose('off');
  await app.choose('album');
  await new Promise(setImmediate);
  assert.deepEqual(app.events, [write('off'), apply('off')]);
  assert.equal(app.settingsStore.pendingLoudnessMode, 'off');
  await app.choose('track');
  applyGate.resolve();
  await pending;
  assert.deepEqual(app.events, [write('off'), apply('off')]);
  assert.equal(app.applied, 'off');
});

test('failed writes keep the old setting and skip the player reload until retry', async () => {
  const app = setup('album');
  app.gates.save = Promise.reject(new Error('save failed'));
  await app.choose('off');
  assert.deepEqual(app.events, [write('off')]);
  assert.equal(app.settingsStore.loudnessMode, 'album');
  assert.equal(app.settingsStore.loudnessError?.stage, 'save');
  assert.equal(app.settingsStore.pendingLoudnessMode, null);
  delete app.gates.save;
  await app.choose(app.settingsStore.loudnessError.mode);
  assert.deepEqual(app.events, [write('off'), write('off'), apply('off')]);
  assert.equal(app.applied, 'off');
  assert.equal(app.settingsStore.loudnessError, null);
});

test('a saved mode can be reapplied after a player failure without another write', async () => {
  const app = setup();
  app.gates.apply = Promise.reject(new Error('apply failed'));
  await app.choose('off');
  assert.equal(app.saved, 'off');
  assert.equal(app.applied, 'track');
  assert.equal(app.settingsStore.loudnessError?.stage, 'apply');
  assert.equal(app.settingsStore.pendingLoudnessMode, null);
  delete app.gates.apply;
  await app.choose(app.settingsStore.loudnessError.mode);
  assert.deepEqual(app.events, [write('off'), apply('off'), apply('off')]);
  assert.equal(app.applied, 'off');
  assert.equal(app.settingsStore.loudnessError, null);
});

test('a delayed settings snapshot cannot undo a newer normalization choice', async () => {
  const app = setup();
  const load = Promise.withResolvers();
  app.gates.load = load.promise;
  const refresh = app.settingsStore.loadFromBackend();
  await app.choose('off');
  load.resolve({ loudnessMode: 'track', displayName: 'Listener' });
  await refresh;
  assert.equal(app.settingsStore.loudnessMode, 'off');
  assert.equal(app.settingsStore.displayName, 'Listener');
  app.gates.load = { loudnessMode: 'album' };
  await app.settingsStore.loadFromBackend();
  assert.equal(app.settingsStore.loudnessMode, 'album');
});

test('settings search finds normalization by the reported symptoms', () => {
  const search = new Function('getPlatformAudioCopy',
    source('./settingsSearch.ts').replace(/^export /gm, '') + '\nreturn searchSettings;')(getPlatformAudioCopy);
  for (const query of ['distorted', 'distortion', 'clipping', 'original level', 'replaygain']) {
    assert.equal(search(query)[0]?.id, 'audio.loudness', query);
  }
  assert.equal(search('download quality')[0]?.id, 'audio.quality');
});

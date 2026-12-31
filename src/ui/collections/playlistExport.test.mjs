import assert from 'node:assert/strict';
import { test } from 'node:test';
import { savePlaylistFile } from './playlistTransfer.ts';

function withPicker(t, showSaveFilePicker) {
  const previous = globalThis.window;
  globalThis.window = { showSaveFilePicker };
  t.after(() => {
    if (previous === undefined) delete globalThis.window;
    else globalThis.window = previous;
  });
}

for (const format of ['m3u', 'csv']) {
  test(`save ${format} requests a destination before formatting and waits for the write to finish`, async t => {
    const events = [];
    const name = 'Renamed.' + format;
    withPicker(t, async options => {
      events.push('pick');
      assert.equal(options.suggestedName, 'Late _ Night.' + format);
      assert.equal(options.id, 'lastwave-playlists');
      assert.equal(options.startIn, 'music');
      assert.deepEqual(Object.values(options.types[0].accept), [['.' + format]]);
      return {
        name,
        createWritable: async () => ({
          write: async text => events.push(text),
          close: async () => events.push('close'),
        }),
      };
    });
    const result = savePlaylistFile('Late / Night', format, async () => {
      events.push('format');
      return 'Track,Artist';
    });
    assert.deepEqual(events, ['pick']);
    assert.deepEqual(await result, { name, saved: true });
    assert.deepEqual(events, ['pick', 'format', 'Track,Artist', 'close']);
  });
}

test('cancelling the picker stops the export before formatting or downloading', async t => {
  withPicker(t, async () => { throw new DOMException('Cancelled', 'AbortError'); });
  const result = await savePlaylistFile('Mix', 'csv', () => assert.fail('unexpected formatting'));
  assert.equal(result, null);
});

test('permission errors are reported instead of silently downloading somewhere else', async t => {
  withPicker(t, async () => { throw new DOMException('Access denied', 'NotAllowedError'); });
  await assert.rejects(savePlaylistFile('Mix', 'csv', () => assert.fail('unexpected formatting')), /Access denied/);
});

test('an interrupted write aborts the stream and preserves the original error', async t => {
  const events = [];
  withPicker(t, async () => ({
    name: 'Mix.m3u',
    createWritable: async () => ({
      write: async () => { throw new DOMException('Write interrupted', 'AbortError'); },
      close: async () => events.push('close'),
      abort: async () => { events.push('abort'); throw new Error('Stream closed'); },
    }),
  }));
  await assert.rejects(savePlaylistFile('Mix', 'm3u', async () => '#EXTM3U'), /Write interrupted/);
  assert.deepEqual(events, ['abort']);
});

test('a failed close does not report a saved file', async t => {
  withPicker(t, async () => ({
    name: 'Mix.csv',
    createWritable: async () => ({
      write: async () => {},
      close: async () => { throw new Error('Disk full'); },
      abort: async () => {},
    }),
  }));
  await assert.rejects(savePlaylistFile('Mix', 'csv', async () => 'Track,Artist'), /Disk full/);
});

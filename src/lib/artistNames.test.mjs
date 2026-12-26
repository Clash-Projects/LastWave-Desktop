import assert from 'node:assert/strict';
import { test } from 'node:test';
import { splitArtistNames } from './artistNames.ts';

test('credits are split between artists, not inside a name', () => {
  assert.deepEqual(splitArtistNames('Drake, The Weeknd'), ['Drake', 'The Weeknd']);
  assert.deepEqual(splitArtistNames('Tyler, The Creator, Kali Uchis'), ['Tyler, The Creator', 'Kali Uchis']);
  assert.deepEqual(splitArtistNames('Earth, Wind & Fire'), ['Earth, Wind & Fire']);
  assert.deepEqual(splitArtistNames(''), []);
});

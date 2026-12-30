import assert from 'node:assert/strict';
import { test } from 'node:test';
import { videoClockSec, videoSyncTarget } from './videoSync.ts';

test('zero offset follows the audio clock before video duration is known', () => {
  assert.deepEqual(videoSyncTarget(videoClockSec(5, 0), NaN), { timeSec: 5, hold: false });
});

test('positive offsets advance the video and negative offsets delay it', () => {
  assert.equal(videoClockSec(5, 200), 5.2);
  assert.equal(videoClockSec(5, -250), 4.75);
});

test('a delayed video holds its first frame until the offset elapses', () => {
  assert.deepEqual(videoSyncTarget(videoClockSec(0.1, -250), 12), { timeSec: 0, hold: true });
  assert.deepEqual(videoSyncTarget(videoClockSec(0.25, -250), 12), { timeSec: 0, hold: false });
});

test('the shifted clock determines when to hold the last frame', () => {
  assert.deepEqual(videoSyncTarget(videoClockSec(11.8, 500), 12), { timeSec: 11.9, hold: true });
  assert.deepEqual(videoSyncTarget(videoClockSec(12, -500), 12), { timeSec: 11.5, hold: false });
});

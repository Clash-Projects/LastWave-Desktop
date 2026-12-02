import assert from 'node:assert/strict';
import { test } from 'node:test';
import { formatVideoQualityLabel, pickVideoStreamForQuality } from './videoQuality.ts';

const sample = [
  { label: '2160p', height: 2160, bitrate: 18_000_000, url: 'u2160' },
  { label: '1440p', height: 1440, bitrate: 9_000_000, url: 'u1440' },
  { label: '720p', height: 720, bitrate: 2_500_000, url: 'u720' },
  { label: '480p', height: 480, bitrate: 1_000_000, url: 'u480' },
  { label: '360p', height: 360, bitrate: 600_000, url: 'u360' },
];

test('pickVideoStreamForQuality picks exact height when available', () => {
  const picked = pickVideoStreamForQuality(sample, 1440);
  assert.equal(picked?.url, 'u1440');
});

test('pickVideoStreamForQuality steps down to closest lower quality when exact is missing', () => {
  // 1080p is missing in sample -> must step down to 720p (not up to 1440p)
  const picked = pickVideoStreamForQuality(sample, 1080);
  assert.equal(picked?.url, 'u720');
});

test('pickVideoStreamForQuality picks highest in Auto (0) mode', () => {
  const picked = pickVideoStreamForQuality(sample, 0);
  assert.equal(picked?.url, 'u2160');
});

test('pickVideoStreamForQuality falls back to lowest when all streams exceed target', () => {
  const hdOnly = [
    { label: '1080p', height: 1080, bitrate: 4_000_000, url: 'u1080' },
    { label: '720p', height: 720, bitrate: 2_000_000, url: 'u720' },
  ];
  const picked = pickVideoStreamForQuality(hdOnly, 360);
  assert.equal(picked?.url, 'u720');
});

test('pickVideoStreamForQuality skips failed URLs and steps down', () => {
  const failed = new Set(['u720']);
  const picked = pickVideoStreamForQuality(sample, 1080, failed);
  assert.equal(picked?.url, 'u480');
});

test('pickVideoStreamForQuality returns null when empty or all failed', () => {
  assert.equal(pickVideoStreamForQuality([], 1080), null);
  assert.equal(
    pickVideoStreamForQuality(
      [{ label: '720p', height: 720, bitrate: 1, url: 'u720' }],
      1080,
      new Set(['u720'])
    ),
    null
  );
});

test('formatVideoQualityLabel formats heights cleanly', () => {
  assert.equal(formatVideoQualityLabel(0), 'Auto');
  assert.equal(formatVideoQualityLabel(2160), '2160p (4K)');
  assert.equal(formatVideoQualityLabel(1080), '1080p');
});

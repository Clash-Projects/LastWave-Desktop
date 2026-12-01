import assert from 'node:assert/strict';
import { test } from 'node:test';
import { formatArtworkCacheSummary, formatStorageSize } from './cacheStats.ts';

test('formatStorageSize handles B, KB, MB, GB, and negative inputs safely', () => {
  assert.equal(formatStorageSize(-5), '0 B');
  assert.equal(formatStorageSize(512), '512 B');
  assert.equal(formatStorageSize(2048), '2 KB');
  assert.equal(formatStorageSize(5 * 1024 * 1024), '5.0 MB');
  assert.equal(formatStorageSize(2.5 * 1024 * 1024 * 1024), '2.50 GB');
});

test('formatArtworkCacheSummary formats empty, singular, and plural states', () => {
  assert.equal(formatArtworkCacheSummary({ objectCount: 0, totalBytes: 0 }), 'No artwork cached yet.');
  assert.equal(formatArtworkCacheSummary({ objectCount: 1, totalBytes: 4096 }), '1 cached image · 4 KB');
  assert.equal(formatArtworkCacheSummary({ objectCount: 42, totalBytes: 12 * 1024 * 1024 }), '42 cached images · 12.0 MB');
});

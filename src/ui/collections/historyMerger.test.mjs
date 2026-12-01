import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mergeUnifiedHistory } from './historyMerger.ts';

function makeTrack(overrides = {}) {
  return {
    id: 'vid-1',
    videoId: 'vid-1',
    title: 'Midnight City',
    artist: 'M83',
    artists: ['M83'],
    album: "Hurry Up, We're Dreaming",
    durationSec: 243,
    artworkUrl: 'https://art.test/m83.jpg',
    accentColor: '#7c9bff',
    qualityTier: 'high',
    sampleRateHz: 48000,
    bitDepth: 16,
    codec: 'OPUS',
    bitrateKbps: 256,
    ...overrides,
  };
}

test('mergeUnifiedHistory merges local play log, scrobbler tracks, and YT history with enrichment and deduplication', () => {
  const playLog = {
    tracks: [
      ['Midnight City', 'M83', "Hurry Up, We're Dreaming"],
      ['Strobe', 'Deadmau5', 'For Lack of a Better Name'],
    ],
    track: [0, 1],
    at: [1700000000, 1700001000],
    dur: [240, 600],
    artists: [['M83'], ['Deadmau5']],
  };

  const knownTracks = [makeTrack({ id: 'vid-m83', videoId: 'vid-m83' })];

  const scrobblerTracks = [
    // Duplicate of Strobe within 5-minute window
    {
      name: 'Strobe',
      artist: 'Deadmau5',
      artworkUrl: 'https://art.test/strobe.jpg',
      timestampMillis: 1700001060 * 1000,
    },
    // Newer scrobble played elsewhere
    {
      name: 'Genesis',
      artist: 'Justice',
      artworkUrl: 'https://art.test/justice.jpg',
      timestampMillis: 1700002000 * 1000,
    },
  ];

  const ytTracks = [
    // Already present in merged timestamped list -> deduped
    makeTrack({ id: 'vid-m83', videoId: 'vid-m83' }),
    // Only in YT history -> appended
    makeTrack({
      id: 'vid-daft',
      videoId: 'vid-daft',
      title: 'Veridis Quo',
      artist: 'Daft Punk',
      album: 'Discovery',
    }),
  ];

  const merged = mergeUnifiedHistory({
    ytTracks,
    scrobblerTracks,
    playLog,
    knownTracks,
  });

  assert.deepEqual(
    merged.map((t) => t.title),
    ['Genesis', 'Strobe', 'Midnight City', 'Veridis Quo'],
  );

  // Strobe kept duration from local playLog and gained artwork from scrobbler.
  const strobe = merged.find((t) => t.title === 'Strobe');
  assert.equal(strobe.artworkUrl, 'https://art.test/strobe.jpg');
  assert.equal(strobe.durationSec, 600);

  // Midnight City was enriched with videoId from knownTracks.
  const midnight = merged.find((t) => t.title === 'Midnight City');
  assert.equal(midnight.videoId, 'vid-m83');
});

test('mergeUnifiedHistory works with only local play log when YT and scrobblers are disconnected', () => {
  const playLog = {
    tracks: [['Sunset', 'Lorn', 'The Maze to Nowhere']],
    track: [0],
    at: [1700000500],
    dur: [180],
  };

  const merged = mergeUnifiedHistory({
    ytTracks: [],
    scrobblerTracks: [],
    playLog,
    knownTracks: [],
    cachedArtworks: [{ title: 'Sunset', artist: 'Lorn', artworkUrl: 'https://art.test/lorn.jpg' }],
  });

  assert.equal(merged.length, 1);
  assert.equal(merged[0].title, 'Sunset');
  assert.equal(merged[0].artworkUrl, 'https://art.test/lorn.jpg');
});

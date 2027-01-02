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

function history({ plays = [], knownTracks = [], ytTracks = [], scrobblerTracks = [], limit } = {}) {
  return mergeUnifiedHistory({
    knownTracks, ytTracks, scrobblerTracks, limit,
    playLog: {
      tracks: plays.map((t) => [t.title, t.artist, t.album]),
      track: plays.map((_, index) => index),
      dur: plays.map((t) => t.durationSec),
      at: plays.map((_, index) => 1700000000 + index * 120),
    },
  });
}

const studio = makeTrack({ id: 'studio', videoId: 'studio', album: 'Studio', durationSec: 271 });
const concert = makeTrack({
  id: '/Music/Concert.flac', videoId: '', localPath: '/Music/Concert.flac', isLocal: true,
  album: 'Concert', durationSec: 362, artworkUrl: 'https://art.test/concert.jpg',
});

test('a YouTube play never borrows a local file from a different recording', () => {
  const [row] = history({ plays: [studio], knownTracks: [concert], ytTracks: [studio] });
  assert.equal(row.videoId, 'studio');
  assert.equal(row.id, 'studio');
  assert.equal(row.localPath, undefined);
  assert.ok(!row.isLocal);
  assert.equal(row.artworkUrl, studio.artworkUrl);
});

test('a local play keeps its own file and artwork alongside a separate YouTube version', () => {
  const rows = history({ plays: [concert], knownTracks: [concert], ytTracks: [studio] });
  assert.deepEqual(rows.map((t) => [t.album, t.videoId, t.localPath, t.id]), [
    ['Concert', '', concert.localPath, concert.id],
    ['Studio', 'studio', undefined, 'studio'],
  ]);
  assert.equal(rows[0].artworkUrl, concert.artworkUrl);
  assert.equal(rows[0].isLocal, true);
});

test('plays minutes apart keep different releases even when their durations match', () => {
  const live = { ...concert, durationSec: studio.durationSec };
  const plays = [live, { ...studio, album: ' STUDIO ' }];
  for (const knownTracks of [[live, studio], [studio, live]]) {
    const rows = history({ plays, knownTracks });
    assert.deepEqual(rows.map((t) => t.id), ['studio', concert.id]);
    assert.equal(rows[0].localPath, undefined);
    assert.equal(rows[1].videoId, '');
  }
});

test('duration separates edits on the same album and fallback rows have distinct IDs', () => {
  const edit = { ...studio, id: 'edit', videoId: 'edit', durationSec: 190 };
  const plays = [studio, edit];
  const rows = history({ plays, knownTracks: [studio, edit] });
  assert.deepEqual(rows.map((t) => t.videoId), ['edit', 'studio']);
  const unresolved = history({ plays });
  assert.deepEqual(unresolved.map((t) => t.durationSec), [190, 271]);
  assert.notEqual(unresolved[0].id, unresolved[1].id);
});

test('a scrobble without release details does not guess between two recordings', () => {
  const scrobble = { name: studio.title, artist: studio.artist, timestampMillis: 1700000010000 };
  const options = { knownTracks: [concert, studio], scrobblerTracks: [scrobble] };
  const [unknown] = history(options);
  assert.equal(unknown.videoId, '');
  assert.equal(unknown.localPath, undefined);
  const rows = history({ ...options, plays: [concert] });
  assert.equal(rows.length, 1);
  assert.equal(rows[0].localPath, concert.localPath);
  assert.equal(rows[0].videoId, '');
});

test('conflicting library metadata cannot redirect a play when the desired version is missing', () => {
  const [row] = history({ plays: [studio], knownTracks: [concert] });
  assert.equal(row.album, 'Studio');
  assert.equal(row.localPath, undefined);
  assert.equal(row.videoId, '');
});

test('YouTube history deduplicates repeated IDs without hiding distinct videos or ignoring the limit', () => {
  const other = { ...studio, id: 'second', videoId: 'second' };
  const ytTracks = [studio, { ...studio }, other];
  assert.deepEqual(history({ ytTracks }).map((t) => t.id), ['studio', 'second']);
  assert.deepEqual(history({ ytTracks, limit: 1 }).map((t) => t.id), ['studio']);
});

test('a separator in a title cannot match a different artist credit', () => {
  const first = { ...studio, title: 'Intro|Part', artist: 'One' };
  const second = { ...concert, title: 'Intro', artist: 'Part|One', album: 'Studio', durationSec: 271 };
  const [row] = history({ plays: [first], knownTracks: [second] });
  assert.equal(row.localPath, undefined);
});

test('a single known recording still enriches a scrobble with its playable source', () => {
  const [row] = history({
    knownTracks: [concert],
    scrobblerTracks: [{ name: studio.title.toUpperCase(), artist: studio.artist }],
  });
  assert.equal(row.id, concert.id);
  assert.equal(row.localPath, concert.localPath);
  assert.equal(row.durationSec, concert.durationSec);
});


test('an older incomplete play cannot erase the album that identifies the newer play', () => {
  const other = { ...concert, durationSec: studio.durationSec };
  const plays = [{ ...studio, album: '' }, studio];
  const rows = history({ plays, knownTracks: [other, studio] });
  assert.deepEqual(rows.map((t) => [t.album, t.videoId, t.localPath]), [['Studio', 'studio', undefined]]);
});

test('a refreshed library copy of the same video is one candidate, even with a small timing difference', () => {
  const plays = [{ ...studio, durationSec: 267 }];
  const rows = history({ plays, ytTracks: [studio], knownTracks: [concert, { ...studio }] });
  assert.deepEqual(rows.map((t) => [t.id, t.durationSec, t.localPath]), [['studio', 267, undefined]]);
});

test('a repeated play outside the five minute window is a separate history entry', () => {
  const rows = history({
    plays: [studio], knownTracks: [studio],
    scrobblerTracks: [{ name: studio.title, artist: studio.artist, timestampMillis: 1700000301000 }],
  });
  assert.deepEqual(rows.map((t) => t.id), ['studio', 'studio']);
});

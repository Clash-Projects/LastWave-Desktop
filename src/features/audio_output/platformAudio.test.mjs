import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

const src = stripTypeScriptTypes(readFileSync(new URL('./platformAudio.ts', import.meta.url), 'utf8'));
const file = join(mkdtempSync(join(tmpdir(), 'lw-audio-')), 'platformAudio.mjs');
writeFileSync(file, src);
const {
  getPlatformAudioCopy,
  formatDriverMode,
  describeOutputPath,
  isLosslessTrackSource,
  computeSignalMetrics,
} = await import(
  pathToFileURL(file).href
);

test('platform copy and driver labels cover Windows, macOS, and Linux', () => {
  assert.equal(getPlatformAudioCopy('windows').exclusiveTitle, 'WASAPI Exclusive Mode');
  assert.equal(getPlatformAudioCopy('macos').exclusiveTitle, 'CoreAudio Hog Mode');
  assert.equal(getPlatformAudioCopy('linux').exclusiveTitle, 'Direct Hardware Output (ALSA / PipeWire)');

  assert.equal(formatDriverMode('windows', 'WASAPI', true), 'WASAPI · Exclusive');
  assert.equal(formatDriverMode('windows', 'WASAPI', false), 'WASAPI · Shared');
  assert.equal(formatDriverMode('macos', 'CoreAudio', true), 'CoreAudio · Hog Mode');
  assert.equal(formatDriverMode('linux', 'ALSA', true), 'ALSA · Direct Exclusive');
  assert.equal(formatDriverMode('linux', 'PipeWire', true), 'PipeWire · Passthrough');
});

test('describeOutputPath surfaces software volume, hardware error, and bit-perfect state', () => {
  const base = {
    bitPerfectEnabled: true,
    exclusiveMode: true,
    eqEnabled: false,
    supportsExclusive: true,
    volumeRatio: 1,
  };

  assert.equal(describeOutputPath('macos', { ...base, reason: 'bitPerfect' }).bitPerfect, true);
  assert.equal(describeOutputPath('macos', { ...base, reason: 'bitPerfect' }).badge, 'Bit-Perfect');

  const swVol = describeOutputPath('linux', { ...base, reason: 'softwareVolume', volumeRatio: 0.72 });
  assert.equal(swVol.bitPerfect, false);
  assert.equal(swVol.badge, 'Software Vol');
  assert.match(swVol.detail ?? '', /72%.*100%/);

  const err = describeOutputPath('linux', { ...base, error: 'ALSA Exclusive denied: busy' });
  assert.equal(err.bitPerfect, false);
  assert.equal(err.badge, 'Exclusive Error');
  assert.match(err.detail ?? '', /ALSA Exclusive denied/);
});

test('isLosslessTrackSource and computeSignalMetrics accurately score bit-perfect vs shared mixer/DSP', () => {
  assert.equal(isLosslessTrackSource('OPUS', 'high'), false);
  assert.equal(isLosslessTrackSource('AAC', 'high'), false);
  assert.equal(isLosslessTrackSource('FLAC', 'cdFlac'), true);

  const bp = computeSignalMetrics({
    bitPerfect: true,
    exclusiveActive: true,
    sourceIsLossless: true,
    sourceSampleRateHz: 96000,
    outputSampleRateHz: 96000,
    resampling: false,
    dspStageCount: 0,
    hardwareVolume: true,
    volumeRatio: 1,
    deviceAvailable: true,
  });
  assert.equal(bp.fidelityScore, 100);
  assert.equal(bp.dspScore, '—');
  assert.ok(bp.flags.includes('BIT_PERFECT'));
  assert.ok(bp.flags.includes('EXCLUSIVE'));

  const sharedOpusDsp = computeSignalMetrics({
    bitPerfect: false,
    exclusiveActive: false,
    sourceIsLossless: false,
    sourceSampleRateHz: 48000,
    outputSampleRateHz: 48000,
    resampling: true,
    dspStageCount: 2,
    hardwareVolume: false,
    volumeRatio: 1,
    deviceAvailable: true,
  });
  assert.equal(sharedOpusDsp.fidelityScore < 65, true);
  assert.equal(sharedOpusDsp.dspScore, 'Float32');
  assert.ok(sharedOpusDsp.flags.includes('SHARED_MIXER'));
  assert.ok(!sharedOpusDsp.flags.includes('BIT_PERFECT'));
  assert.equal(sharedOpusDsp.checks.find((c) => c.id === 'mixer')?.passed, false);
  assert.equal(sharedOpusDsp.checks.find((c) => c.id === 'volume')?.passed, false);
});

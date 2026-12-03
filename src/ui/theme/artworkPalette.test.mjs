import assert from 'node:assert/strict';
import { test } from 'node:test';
import { accentFromPalette, paletteFromPixels, themeBaseFromPalette } from './artworkPalette.ts';
import { hexToRgb, rgbToHsl } from './tokens.ts';

const pixels = (...colors) => colors.flatMap(([rgb, n]) => Array.from({ length: n }, () => [...rgb, 255]).flat());
const hue = (hex) => rgbToHsl(...hexToRgb(hex))[0];

test('a mostly-red cover gives a red accent and a dark red base, never blue', () => {
  const p = paletteFromPixels(pixels([[200, 30, 40], 70], [[20, 20, 20], 30]));
  const accent = accentFromPalette(p);
  assert.ok(accent);
  assert.ok(hue(accent) < 10 || hue(accent) > 350, `accent ${accent}`);
  const [, , l] = rgbToHsl(...hexToRgb(themeBaseFromPalette(p)));
  assert.ok(Math.abs(l - 0.13) < 0.01);
});

test('a grey cover has no accent', () => {
  const p = paletteFromPixels(pixels([[128, 128, 128], 50], [[30, 30, 30], 50]));
  assert.equal(accentFromPalette(p), null);
});

test('the most vivid hue wins the accent over a dull dominant one', () => {
  const p = paletteFromPixels(pixels([[90, 70, 60], 60], [[250, 180, 0], 40]));
  const h = hue(accentFromPalette(p));
  assert.ok(h > 35 && h < 50, `hue ${h}`);
});

test('transparent pixels are ignored', () => {
  assert.equal(paletteFromPixels([255, 0, 0, 0]), null);
});

test('light is the average of the pale pixels, or the overall average without any', () => {
  const p = paletteFromPixels(pixels([[240, 230, 210], 40], [[20, 20, 20], 60]));
  assert.ok(rgbToHsl(...hexToRgb(p.light))[2] > 0.8, `light ${p.light}`);
  const dark = paletteFromPixels(pixels([[20, 20, 20], 100]));
  assert.equal(dark.light, dark.primary);
});

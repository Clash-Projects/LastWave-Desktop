import type { LyricLine, LyricWord } from '$src/state/types';

export type VocalRole = 'leadLeft' | 'duetRight' | 'unisonCenter';

export interface KaraokeWordGroup {
  syllables: LyricWord[];
  hasTrailingSpace: boolean;
  canWrap: boolean;
}

/**
 * Paragraphing: drops blank lines and marks the line after one — or after a ≥2.5s sung pause
 * (Flutter `assembleStanzas`) — as `stanzaStart`, so verses and choruses render as separate blocks.
 */
export function withStanzaBreaks(lines: LyricLine[]): LyricLine[] {
  const out: LyricLine[] = [];
  let blankBefore = false;
  for (const line of lines) {
    if (!line.text.trim() && !line.words?.length) {
      blankBefore = out.length > 0;
      continue;
    }
    const prev = out[out.length - 1];
    const pause =
      prev !== undefined &&
      line.startMs > 0 &&
      line.startMs - (prev.startMs + Math.max(prev.endMs - prev.startMs, 1000)) >= 2500;
    out.push(blankBefore || pause ? { ...line, stanzaStart: true } : line);
    blankBefore = false;
  }
  return out;
}

/** True when every cue shares the same timestamp (e.g. untimed 0ms transcripts). */
export function lyricsAreUntimed(lines: LyricLine[]): boolean {
  if (lines.length < 2) return false;
  return lines[0].startMs === lines[lines.length - 1].startMs;
}

/**
 * Index of the line currently being sung, or `-1` if playback is still before
 * the first cue or lyrics are untimed. Matches OG Flutter `activeLyricLineIndex` 1:1.
 */
export function activeLineIndex(
  lines: LyricLine[],
  positionMs: number,
  synced = true,
  hintIdx = -1
): number {
  if (!synced || lines.length === 0) return -1;
  if (positionMs < lines[0].startMs) return -1;
  if (lyricsAreUntimed(lines)) return -1;

  // Keep the first opening line highlighted even when a cached hint lands on a duplicate.
  const index = lastStartedLineIndex(lines, positionMs, hintIdx);
  return lines[index].startMs === lines[0].startMs ? 0 : index;
}

function lastStartedLineIndex(lines: LyricLine[], positionMs: number, hintIdx: number): number {
  // O(1) fast path for sequential forward playback
  if (hintIdx >= 0 && hintIdx < lines.length && lines[hintIdx].startMs <= positionMs) {
    const next = hintIdx + 1;
    if (next >= lines.length || positionMs < lines[next].startMs) return hintIdx;
    const afterNext = next + 1;
    if (afterNext >= lines.length || positionMs < lines[afterNext].startMs) return next;
  }

  let low = 0;
  let high = lines.length - 1;
  let result = 0;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lines[mid].startMs <= positionMs) {
      result = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return result;
}

/** The next cue to schedule, or lines.length after the final cue. */
export function nextDistinctLineIndex(lines: LyricLine[], activeIdx: number): number {
  let next = activeIdx + 1;
  while (next < lines.length && lines[next].startMs === lines[activeIdx]?.startMs) next++;
  return next;
}

export function wordProgress(startMs: number, endMs: number, positionMs: number): number {
  const dur = Math.max(1, endMs - startMs);
  if (positionMs <= startMs) return 0;
  if (positionMs >= startMs + dur) return 1;
  return (positionMs - startMs) / dur;
}

/** RTL detection for Arabic/Hebrew/Syriac lyrics rendering. */
export function isRtlText(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    const code = text.codePointAt(i) ?? 0;
    if (code > 0xffff) i++;
    if (
      (code >= 0x0590 && code <= 0x08ff) ||
      (code >= 0xfb00 && code <= 0xfdff) ||
      (code >= 0xfe70 && code <= 0xfeff)
    ) {
      return true;
    }
  }
  return false;
}

/**
 * True for scripts whose letters join or stack (Devanagari & other Indic scripts,
 * Thai, Lao, Khmer, Myanmar): negative letter-spacing makes adjacent glyphs overlap.
 */
export function isJoinedScript(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    const code = text.codePointAt(i) ?? 0;
    if (code > 0xffff) i++;
    if (
      (code >= 0x0900 && code <= 0x0dff) ||
      (code >= 0x0e00 && code <= 0x0eff) ||
      (code >= 0x1000 && code <= 0x109f) ||
      (code >= 0x1780 && code <= 0x17ff)
    ) {
      return true;
    }
  }
  return false;
}

/** True when `text` contains non-Latin script characters eligible for phonetic romanisation. */
export function needsRomanization(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    const u = text.codePointAt(i) ?? 0;
    if (u > 0xffff) i++;
    if (
      (u >= 0x0370 && u <= 0x03ff) || // Greek
      (u >= 0x0400 && u <= 0x052f) || // Cyrillic
      (u >= 0x0530 && u <= 0x08ff) || // Armenian, Hebrew, Arabic
      (u >= 0x0900 && u <= 0x0dff) || // Devanagari & Indic
      (u >= 0x0e00 && u <= 0x10ff) || // Thai, Lao, Tibetan, Myanmar, Georgian
      (u >= 0x1100 && u <= 0x11ff) || // Hangul Jamo
      (u >= 0x1780 && u <= 0x17ff) || // Khmer
      (u >= 0x3040 && u <= 0x30ff) || // Hiragana & Katakana
      (u >= 0x3400 && u <= 0x9fff) || // CJK Unified Ideographs
      (u >= 0xac00 && u <= 0xd7af) || // Hangul Syllables
      (u >= 0xf900 && u <= 0xfaff)
    ) {
      return true;
    }
  }
  return false;
}

/** Duration plausibility check matching OG Flutter `lyricsPlausibleDuration`. */
export function lyricsPlausibleDuration(
  lines: LyricLine[],
  durationSeconds: number
): boolean {
  if (!durationSeconds || durationSeconds <= 0) return true;
  if (lines.length < 3) return true;
  const expectedMs = durationSeconds * 1000;
  if (expectedMs < 60_000) return true;
  let endMs = 0;
  for (const line of lines) {
    let sylEnd = 0;
    if (line.words) {
      for (const w of line.words) {
        if (w.endMs > sylEnd) sylEnd = w.endMs;
      }
    }
    const e = Math.max(line.endMs, sylEnd);
    if (e > endMs) endMs = e;
  }
  if (endMs <= 0) return true;
  if (endMs > expectedMs + 45_000) return false;
  if (endMs < expectedMs * 0.45 && expectedMs - endMs > 90_000) return false;
  return true;
}

/** Synthesize proportional word syllables across a line's duration. */
export function interpolateLineWords(
  text: string,
  startTimeMs: number,
  durationMs: number
): LyricWord[] {
  const trimmed = text.trim();
  if (!trimmed) return [];
  const rawWords = trimmed.split(/\s+/).filter(Boolean);
  if (!rawWords.length) return [];
  const totalChars = rawWords.reduce((acc, w) => acc + w.length, 0);
  if (totalChars <= 0) return [];

  const safeDuration = durationMs > 0 ? durationMs : Math.max(1500, rawWords.length * 350);
  const out: LyricWord[] = [];
  let currentMs = startTimeMs;
  for (let i = 0; i < rawWords.length; i++) {
    const w = rawWords[i];
    const isLast = i === rawWords.length - 1;
    const dur = Math.max(120, Math.round((w.length / totalChars) * safeDuration));
    out.push({
      text: isLast ? w : `${w} `,
      startMs: currentMs,
      endMs: currentMs + dur,
    });
    currentMs += dur;
  }
  return out;
}

/** Use the displayed lyric for word boundaries and the provider tokens for timing. */
export function groupSyllablesIntoWords(
  syllables: LyricWord[],
  lineText: string
): KaraokeWordGroup[] {
  const displayWords = lineText.normalize('NFC').trim().split(/\s+/u).filter(Boolean);
  if (displayWords.length === 0) return [];
  const text = displayWords.join('');
  const searchText = text.replace(/[‘’]/g, "'");
  const canWrap = (word: string) => /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}]/u.test(word);

  function fallback(): KaraokeWordGroup[] {
    const start = syllables[0]?.startMs ?? 0;
    const end = syllables.reduce((latest, segment) => Math.max(latest, segment.endMs), start);
    return interpolateLineWords(lineText, start, end - start).map((segment, index, segments) => ({
      syllables: [{ ...segment, text: segment.text.trim() }],
      hasTrailingSpace: index < segments.length - 1,
      canWrap: canWrap(segment.text),
    }));
  }

  const ranges: Array<{ start: number; end: number; syllable: LyricWord }> = [];
  let cursor = 0;
  for (const syllable of syllables) {
    const token = syllable.text.normalize('NFC').replace(/\s+/gu, '').replace(/[‘’]/g, "'");
    if (!token) continue;
    const match = searchText.indexOf(token, cursor);
    if (match < 0 || !/^[\p{P}\p{S}]*$/u.test(text.slice(cursor, match))) return fallback();
    // Preserve punctuation omitted by the timing provider.
    ranges.push({ start: cursor, end: match + token.length, syllable });
    cursor = match + token.length;
  }
  const last = ranges.at(-1);
  if (!last || !/^[\p{P}\p{S}]*$/u.test(text.slice(cursor))) return fallback();
  last.end = text.length;

  let rangeIndex = 0;
  let wordStart = 0;
  return displayWords.map((word, index) => {
    const wordEnd = wordStart + word.length;
    const segments: LyricWord[] = [];
    while (rangeIndex < ranges.length && ranges[rangeIndex].start < wordEnd) {
      const range = ranges[rangeIndex];
      const { syllable } = range;
      const start = Math.max(wordStart, range.start);
      const end = Math.min(wordEnd, range.end);
      const duration = syllable.endMs - syllable.startMs;
      const size = range.end - range.start;
      // A provider can time two displayed words as one token.
      segments.push({
        ...syllable,
        text: text.slice(start, end),
        startMs: syllable.startMs + duration * (start - range.start) / size,
        endMs: syllable.startMs + duration * (end - range.start) / size,
      });
      if (range.end > wordEnd) break;
      rangeIndex++;
    }
    wordStart = wordEnd;
    return { syllables: segments, hasTrailingSpace: index < displayWords.length - 1, canWrap: canWrap(word) };
  });
}

/**
 * Align romanised words to the line's word-by-word syllable timings so romanisation
 * wipes smoothly in sync with the main lyric.
 */
export function romanizedWordsForKaraoke(
  romanized: string,
  wordGroups: readonly KaraokeWordGroup[],
  lineStartMs: number,
  lineEndMs: number
): LyricWord[] {
  const words = romanized.trim().split(/\s+/u).filter(Boolean);
  if (words.length === 0) return [];

  if (wordGroups.length > 0 && words.length === wordGroups.length) {
    return words.map((word, i) => {
      const syls = wordGroups[i].syllables;
      const startMs = syls[0]?.startMs ?? lineStartMs;
      const endMs = Math.max(
        startMs + 80,
        syls.reduce((latest, s) => Math.max(latest, s.endMs), startMs)
      );
      return { text: word, startMs, endMs };
    });
  }

  const timeline: Array<{ f0: number; f1: number; t0: number; t1: number }> = [];
  const allSyls = wordGroups.flatMap((g) => g.syllables).filter((s) => s.text.trim().length > 0);
  const totalSrcChars = allSyls.reduce((acc, s) => acc + s.text.trim().length, 0);
  if (allSyls.length > 0 && totalSrcChars > 0) {
    let acc = 0;
    for (const s of allSyls) {
      const len = s.text.trim().length;
      const f0 = acc / totalSrcChars;
      acc += len;
      const f1 = acc / totalSrcChars;
      timeline.push({ f0, f1, t0: s.startMs, t1: Math.max(s.startMs + 40, s.endMs) });
    }
  } else {
    const safeEnd = Math.max(lineStartMs + Math.max(400, words.length * 250), lineEndMs);
    timeline.push({ f0: 0, f1: 1, t0: lineStartMs, t1: safeEnd });
  }

  const timeAt = (fraction: number): number => {
    const f = Math.max(0, Math.min(1, fraction));
    for (const seg of timeline) {
      if (f <= seg.f1 || seg === timeline[timeline.length - 1]) {
        const span = Math.max(1e-6, seg.f1 - seg.f0);
        const local = Math.max(0, Math.min(1, (f - seg.f0) / span));
        return seg.t0 + (seg.t1 - seg.t0) * local;
      }
    }
    return timeline[timeline.length - 1].t1;
  };

  const totalRomChars = words.reduce((acc, w) => acc + w.length, 0);
  if (totalRomChars <= 0) return [];
  let cursor = 0;
  return words.map((word) => {
    const f0 = cursor / totalRomChars;
    cursor += word.length;
    const f1 = cursor / totalRomChars;
    const startMs = Math.round(timeAt(f0));
    const endMs = Math.max(startMs + 80, Math.round(timeAt(f1)));
    return { text: word, startMs, endMs };
  });
}

/** Viewport alignment for follow-scroll (18% desktop golden-ratio upper-third anchor). */
export function lyricFollowAlignment(
  _activeIdx: number,
  compact: boolean,
  targetAnchor = 0.18
): number {
  return compact ? 0.24 : targetAnchor;
}

/** Spatial duet role detection matching `_computeLineRoles` in `karaoke_lyrics_view.dart`. */
export function computeVocalRoles(lines: LyricLine[], artist: string): VocalRole[] {
  const roles: VocalRole[] = new Array(lines.length).fill('leadLeft');
  if (!lines.length) return roles;

  const credits = artist
    .split(/\s*(?:,|&|\/|;|\+|\bfeat\.?|\bft\.?|\bfeaturing|\bwith|\bx)\s*/i)
    .map((c) => c.trim().toLowerCase())
    .filter(Boolean);
  const artist1 = credits[0] ?? '';
  const artist2 = credits[1] ?? '';

  let currentRole: VocalRole = 'leadLeft';
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const text = line.text.trim();
    const lower = text.toLowerCase();
    const agent = line.agent?.toLowerCase() ?? '';

    if (
      agent === 'v2' ||
      agent === 'agent2' ||
      agent === 'singer2' ||
      text.startsWith('Vocalist 2:') ||
      text.startsWith('Singer 2:') ||
      text.startsWith('Artist 2:') ||
      text.includes('[v2]') ||
      text.includes('(v2)')
    ) {
      currentRole = 'duetRight';
    } else if (
      agent === 'v1' ||
      agent === 'agent1' ||
      agent === 'singer1' ||
      text.startsWith('Vocalist 1:') ||
      text.startsWith('Singer 1:') ||
      text.startsWith('Artist 1:') ||
      text.includes('[v1]') ||
      text.includes('(v1)')
    ) {
      currentRole = 'leadLeft';
    } else if (
      agent.includes('both') ||
      text.startsWith('Both:') ||
      text.startsWith('Chorus:') ||
      text.includes('[all]') ||
      text.includes('[both]') ||
      text.includes('(both)')
    ) {
      currentRole = 'unisonCenter';
    } else if (
      artist2 &&
      (lower.startsWith(`[${artist2}`) ||
        lower.startsWith(`(${artist2}`) ||
        lower.startsWith(`${artist2}:`) ||
        (lower.includes('verse 2') && lower.includes(artist2)))
    ) {
      currentRole = 'duetRight';
    } else if (
      artist1 &&
      (lower.startsWith(`[${artist1}`) ||
        lower.startsWith(`(${artist1}`) ||
        lower.startsWith(`${artist1}:`) ||
        (lower.includes('verse 1') && lower.includes(artist1)))
    ) {
      currentRole = 'leadLeft';
    }

    roles[i] = currentRole;
  }

  return roles;
}

import { groupSyllablesIntoWords, lyricsAreUntimed } from '$src/features/lyrics/lyricAdapter';
import type { LyricLine, LyricsDocument, Track } from '$src/state/types';

/** What the lyric card studio opens with: the song, all its lines, and the ones picked so far. */
export interface ShareRequest {
  track: Track;
  lines: LyricLine[];
  selected: number[];
  /** Lines carry real timestamps, so a karaoke clip is possible. */
  synced: boolean;
  offsetMs: number;
}

/** The studio's request for lines `selected` of the current song, or null when there is nothing to share. */
export function shareRequest(
  track: Track,
  doc: LyricsDocument,
  selected: number[],
  offsetMs: number
): ShareRequest | null {
  const withText = selected.filter((i) => doc.lines[i]?.text.trim());
  if (!withText.length) return null;
  return {
    track,
    lines: doc.lines,
    selected: withText,
    synced: doc.synced && !lyricsAreUntimed(doc.lines),
    offsetMs,
  };
}

export interface Clip {
  first: number;
  /** Last line that fits; earlier than asked for when the minute runs out. */
  last: number;
  startMs: number;
  endMs: number;
}

export const MAX_CLIP_MS = 60_000;
const LEAD_MS = 400;
const TAIL_MS = 700;
/** A line without word times is held at most this long: its end may be the end of a solo. */
const UNTIMED_LINE_MS = 10_000;

function nextStartMs(lines: LyricLine[], i: number): number {
  return lines.slice(i + 1).find((l) => l.startMs > lines[i].startMs)?.startMs ?? Infinity;
}

/** When a line stops being sung. */
export function lineEndMs(lines: LyricLine[], i: number): number {
  const line = lines[i];
  const wordEnd = Math.max(0, ...(line.words ?? []).map((w) => w.endMs));
  if (wordEnd > line.startMs) return wordEnd;
  const end = line.endMs > line.startMs ? line.endMs : line.startMs + UNTIMED_LINE_MS;
  return Math.min(end, nextStartMs(lines, i), line.startMs + UNTIMED_LINE_MS);
}

/**
 * The stretch of the song that sings lines `first`..`last`, at most a minute. Only whole lines
 * are kept: one that would run past the minute is left out with everything after it.
 */
export function clipFor(lines: LyricLine[], first: number, last: number, offsetMs = 0): Clip {
  // With a negative lyrics offset the song itself starts at lyric time -offset.
  const startMs = Math.max(0, -offsetMs, lines[first].startMs - LEAD_MS);
  const limit = startMs + MAX_CLIP_MS;
  let endMs = Math.min(limit, lineEndMs(lines, first));
  let kept = first;
  for (let i = first + 1; i <= last; i++) {
    const lineEnd = lineEndMs(lines, i);
    if (lineEnd > limit) break;
    endMs = Math.max(endMs, lineEnd);
    kept = i;
  }
  // A short tail, but never into the next line's first word.
  const tail = Math.max(endMs, Math.min(endMs + TAIL_MS, nextStartMs(lines, kept)));
  return { first, last: kept, startMs, endMs: Math.min(limit, tail) };
}

export interface CardWord {
  text: string;
  spaceAfter: boolean;
  /** Sung pieces of the word, in order; `chars` is how many of its characters each covers. */
  parts: Array<{ chars: number; startMs: number; endMs: number }>;
}

export interface CardLine {
  words: CardWord[];
  /** False when the source only times whole lines: the line lights up at once. */
  wordTimed: boolean;
  startMs: number;
  endMs: number;
  romanized?: string;
  translation?: string;
}

const LINE_LIGHT_MS = 260;
const segmenter =
  typeof Intl !== 'undefined' && 'Segmenter' in Intl
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    : null;

function graphemes(text: string): string[] {
  return segmenter ? Array.from(segmenter.segment(text), (s) => s.segment) : Array.from(text);
}

/** Scripts written without spaces wrap anywhere, so each character becomes its own word. */
function splitWord(parts: Array<{ text: string; startMs: number; endMs: number }>, spaceAfter: boolean): CardWord[] {
  const out = parts.flatMap((p) => {
    const chars = graphemes(p.text);
    const step = (p.endMs - p.startMs) / Math.max(1, chars.length);
    return chars.map((text, i): CardWord => ({
      text,
      spaceAfter: false,
      parts: [{ chars: text.length, startMs: p.startMs + step * i, endMs: p.startMs + step * (i + 1) }],
    }));
  });
  if (out.length) out[out.length - 1].spaceAfter = spaceAfter;
  return out;
}

export function cardLine(lines: LyricLine[], i: number): CardLine {
  const line = lines[i];
  const wordTimed = Boolean(line.words?.length);
  const timing = wordTimed
    ? line.words!
    : [{ text: line.text, startMs: line.startMs, endMs: line.startMs + LINE_LIGHT_MS }];
  const words = groupSyllablesIntoWords(timing, line.text).flatMap((group): CardWord[] => {
    const parts = group.syllables.map((s) =>
      wordTimed ? s : { text: s.text, startMs: line.startMs, endMs: line.startMs + LINE_LIGHT_MS }
    );
    if (group.canWrap) return splitWord(parts, group.hasTrailingSpace);
    return [
      {
        text: parts.map((p) => p.text).join(''),
        spaceAfter: group.hasTrailingSpace,
        parts: parts.map((p) => ({ chars: p.text.length, startMs: p.startMs, endMs: p.endMs })),
      },
    ];
  });
  return {
    words,
    wordTimed,
    startMs: line.startMs,
    endMs: lineEndMs(lines, i),
    romanized: line.romanized,
    translation: line.translation,
  };
}

/** How much of a word is sung at `tMs`, as a (possibly fractional) count of its characters. */
export function sungChars(word: CardWord, tMs: number): number {
  let done = 0;
  for (const p of word.parts) {
    if (tMs < p.startMs) break;
    if (tMs < p.endMs) return done + (p.chars * (tMs - p.startMs)) / (p.endMs - p.startMs);
    done += p.chars;
  }
  return done;
}

/** The part of a picture that shows: its middle (0-1 of the picture) and how far it is zoomed in (1 = as much as fits). */
export interface Crop {
  x: number;
  y: number;
  zoom: number;
}

/** `crop` in pixels of a `w` x `h` picture, in the card's shape and never past an edge. */
export function cropRect(w: number, h: number, ratio: number, crop: Crop) {
  const cw = Math.min(w, h * ratio) / crop.zoom;
  const ch = cw / ratio;
  const x = Math.max(0, Math.min(w - cw, crop.x * w - cw / 2));
  const y = Math.max(0, Math.min(h - ch, crop.y * h - ch / 2));
  return { x, y, w: cw, h: ch };
}

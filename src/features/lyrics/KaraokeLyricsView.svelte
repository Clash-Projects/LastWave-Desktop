<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { dismissFlyout } from '$src/app/accessibility';
  import {
    featuresStore,
    LYRICS_ANIMATION_OPTIONS,
    LYRICS_AUTO_HIDE_OPTIONS,
    LYRICS_PROVIDERS,
    LYRICS_TEXT_SCALES,
    LYRICS_TRANSLATION_OPTIONS,
    lyricsSourceToProviderId,
  } from '$src/state/features.svelte';
  import { renderGovernor } from '$src/app/renderGovernor.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import type { LyricLine } from '$src/state/types';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import LyricsShareCard from '$src/ui/lyrics/LyricsShareCard.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import KaraokeSyllable from './KaraokeSyllable.svelte';
  import {
    activeLineIndex,
    computeVocalRoles,
    groupSyllablesIntoWords,
    interpolateLineWords,
    isJoinedScript,
    isRtlText,
    lyricFollowAlignment,
    lyricsAreUntimed,
    romanizedWordsForKaraoke,
  } from './lyricAdapter';

  interface Props {
    compact?: boolean;
    fontSize?: number;
    showHeaderControls?: boolean;
    toolbarRightInset?: number;
    active?: boolean;
    overVideo?: boolean;
    onClose?: () => void;
  }

  let {
    compact = false,
    fontSize,
    showHeaderControls = true,
    toolbarRightInset = 0,
    active = true,
    overVideo = false,
    onClose,
  }: Props = $props();

  let track = $derived(playerStore.currentTrack);
  let doc = $derived(track ? featuresStore.getLyrics(track.id) : null);
  let errorMsg = $derived(track ? featuresStore.lyricsErrorByTrack[track.id] : undefined);
  let offsetMs = $derived(track ? featuresStore.getLyricsOffset(track.id) : 0);

  let rawFontSize = $derived((fontSize ?? (compact ? 26 : 36)) * featuresStore.lyricsFontScale);
  let viewportWidth = $state(0);
  let baseFontSize = $derived.by(() => {
    if (viewportWidth <= 0) return rawFontSize;
    const usableW = Math.max(200, viewportWidth - (compact ? 24 : 44));
    const maxReadable = Math.max(compact ? 18 : 22, usableW / (compact ? 11.5 : 12.5));
    return Math.min(rawFontSize, maxReadable);
  });
  let animStyle = $derived(featuresStore.lyricsAnimation);
  // Match Flutter `karaoke_lyrics_view.dart`: Windows "Animation effects" / WebView2
  // `prefers-reduced-motion` must not silently disable all 9 lyrics animation styles;
  // only the explicit in-app Reduce Motion toggle suppresses lyrics motion, while
  // Performance Mode turns off word-by-word karaoke (`isWordKaraoke`).
  let reduceMotion = $derived(settingsStore.reduceMotion);
  let playbackAdvancing = $derived(playerStore.isPlaying && !playerStore.isBuffering);

  // Follow-scroll & Multi-line Share Card selection state
  let following = $state(true);
  let selectMode = $state(false);
  let selectedIndices = $state<number[]>([]);
  let shareLines = $state<string[] | null>(null);

  // Toolbar Menus & Auto-hide state
  let sourceMenuOpen = $state(false);
  let moreMenuOpen = $state(false);
  type MoreSubmenu = 'textSize' | 'translation' | 'autoHide' | 'animation' | null;
  let moreSubmenu = $state<MoreSubmenu>(null);
  let hoverSubTimer: ReturnType<typeof setTimeout> | null = null;
  let closeSubTimer: ReturnType<typeof setTimeout> | null = null;

  let controlsShown = $state(true);
  let hideTimer: ReturnType<typeof setTimeout> | null = null;
  let lastPokeAt = 0;

  // Every lyric line is its own GPU layer; at 125%/150% scaling a fractional height put every
  // following line on a half device pixel, and the compositor rounded them differently from
  // frame to frame (lyrics and the frosted buttons over them jumped 1-2px). Lengths that stack
  // lines vertically are rounded to --lw-px-step, a whole number of device pixels.
  const devPx = (v: number) => `round(nearest, ${v.toFixed(2)}px, var(--lw-px-step, 1px))`;

  function pokeControls() {
    const secs = featuresStore.lyricsAutoHideSeconds;
    lastPokeAt = Date.now();
    if (!controlsShown) controlsShown = true;
    if (hideTimer) {
      clearTimeout(hideTimer);
      hideTimer = null;
    }
    if (selectMode || sourceMenuOpen || moreMenuOpen || secs <= 0) return;
    hideTimer = setTimeout(onHideTimeout, secs * 1000);
  }

  function onHideTimeout() {
    if (selectMode || sourceMenuOpen || moreMenuOpen || featuresStore.lyricsAutoHideSeconds <= 0) {
      return;
    }
    const remaining = featuresStore.lyricsAutoHideSeconds * 1000 - (Date.now() - lastPokeAt);
    if (remaining > 40) {
      hideTimer = setTimeout(onHideTimeout, remaining);
      return;
    }
    controlsShown = false;
  }

  $effect(() => {
    void featuresStore.lyricsAutoHideSeconds;
    pokeControls();
  });

  // Reset selection & follow when track changes
  let lastTrackId = $state<string | null>(null);
  $effect(() => {
    const tid = track?.id ?? null;
    if (tid !== lastTrackId) {
      lastTrackId = tid;
      selectMode = false;
      selectedIndices = [];
      following = true;
    }
  });

  // Monotonic VSync playback clock matching OG Flutter `_syncPlaybackClock` & `_armLineTimer`:
  // ignores routine <=160ms snapshot/poll jitter so karaoke wipe runs at pure 1.000x wall-clock speed.
  let clockAnchor = {
    trackId: null as string | null,
    seekRev: 0,
    audioMs: 0,
    wallMs: 0,
    playing: false,
    speed: 1,
  };
  let liveAudioMs = $state(0);
  let lineTimer: ReturnType<typeof setTimeout> | null = null;
  let lineTimerTargetMs = -1;

  function currentClockAudioMs(now = performance.now()): number {
    if (!clockAnchor.playing || clockAnchor.wallMs <= 0) return clockAnchor.audioMs;
    return clockAnchor.audioMs + Math.max(0, now - clockAnchor.wallMs) * clockAnchor.speed;
  }

  $effect(() => {
    const tid = track?.id ?? null;
    const seekRev = playerStore.seekRevision;
    const speed = playerStore.speed > 0 ? playerStore.speed : 1;
    const playing = playbackAdvancing;
    const audioMs = playerStore.positionSec * 1000;
    const now = performance.now();
    const predicted = currentClockAudioMs(now);
    const hardChange =
      tid !== clockAnchor.trackId ||
      seekRev !== clockAnchor.seekRev ||
      playing !== clockAnchor.playing ||
      speed !== clockAnchor.speed;
    const drifted = Math.abs(audioMs - predicted) > 160;

    if (hardChange || !playing || drifted) {
      clockAnchor = {
        trackId: tid,
        seekRev,
        audioMs,
        wallMs: now,
        playing,
        speed,
      };
      // Hysteresis: never step backward across a line boundary just crossed within 350ms
      const prevLive = untrack(() => liveAudioMs);
      if (!hardChange && playing && audioMs < prevLive && prevLive - audioMs <= 350) {
        clockAnchor.audioMs = prevLive;
      } else {
        liveAudioMs = audioMs;
      }
    }
  });

  let untimed = $derived(!doc?.synced || (doc ? lyricsAreUntimed(doc.lines) : true));
  // Matches OG Flutter `karaoke_lyrics_view.dart:3663`: only true word-synced sources run syllable wipe
  let isWordKaraoke = $derived(
    Boolean(
      doc?.synced &&
        doc?.wordSynced &&
        !untimed &&
        featuresStore.wordByWord &&
        !settingsStore.performanceMode
    )
  );
  let wordGroupsByLine = $derived(isWordKaraoke ? doc?.lines.map(lineWordsForKaraoke) ?? [] : []);
  let romanWordGroupsByLine = $derived(
    isWordKaraoke && featuresStore.showRomanized && doc
      ? doc.lines.map((line, i) =>
          line.romanized
            ? romanizedWordsForKaraoke(line.romanized, wordGroupsByLine[i] ?? [], line.startMs, line.endMs)
            : []
        )
      : []
  );

  // Effective lyrics timestamp (`audioMs - offsetMs` matching OG Flutter `karaoke_lyrics_view.dart`)
  let posMs = $derived(liveAudioMs - offsetMs);
  let prevActiveHint = -1;
  let activeIdx = $derived(
    doc ? (prevActiveHint = activeLineIndex(doc.lines, posMs, doc.synced, prevActiveHint)) : -1
  );

  let timedWordEnds = $derived(
    doc?.lines.map(
      (line) => line.words?.reduce((end, word) => Math.max(end, word.endMs), line.startMs) ?? line.startMs
    ) ?? []
  );
  let instrumentalBreaks = $derived(
    doc?.lines.map((line, i, lines) => {
      const start = i === 0 ? 0 : Math.max(timedWordEnds[i - 1], lines[i - 1].endMs);
      return line.startMs - start >= (i === 0 ? 2500 : 3000) ? { start, end: line.startMs } : null;
    }) ?? []
  );
  let breakIdx = $derived.by(() => {
    if (untimed) return -1;
    const next = activeIdx + 1;
    const gap = instrumentalBreaks[next];
    return gap && posMs >= gap.start && posMs < gap.end ? next : -1;
  });
  let breakProgress = $derived.by(() => {
    const gap = instrumentalBreaks[breakIdx];
    return gap ? Math.max(0, Math.min(1, (posMs - gap.start) / Math.max(1, gap.end - gap.start))) : 0;
  });

  let inActiveMotionWindow = $derived.by(() => {
    if (!active || !playbackAdvancing || !doc?.synced || untimed || !doc.lines.length) {
      return false;
    }
    // Drive syllable masks and motion from the playback clock on every frame.
    // Independent Web Animations can drift from syllable boundaries and playback changes.
    const reactorActive =
      !reduceMotion && (animStyle === 'hyper_warp' || animStyle === 'chaos_vortex');
    if (!isWordKaraoke && !reactorActive) return false;

    const lines = doc.lines;
    const pos = posMs;
    if (pos < lines[0].startMs - 100) return false;

    const lastIdx = lines.length - 1;
    const lastLine = lines[lastIdx];
    const lastEnd = Math.max(
      timedWordEnds[lastIdx] ?? lastLine.startMs,
      lastLine.endMs,
      lastLine.startMs + 3000
    );
    if (pos > lastEnd + 500) return false;

    if (activeIdx >= 0 && activeIdx < lastIdx) {
      const curLine = lines[activeIdx];
      const wordEnd = timedWordEnds[activeIdx] ?? curLine.startMs;
      const singEndMs = curLine.words?.length
        ? Math.max(wordEnd, curLine.startMs + 200)
        : Math.max(curLine.endMs, curLine.startMs + 800);
      const curEnd = Math.max(singEndMs, curLine.startMs + 600);
      const nextStart = lines[activeIdx + 1].startMs;
      if (nextStart - curEnd > 400 && pos > curEnd + 150 && pos < nextStart - 100) {
        return false;
      }
    }
    return true;
  });

  let needsContinuousTicker = $derived(inActiveMotionWindow);

  $effect(() => {
    if (active) {
      liveAudioMs = currentClockAudioMs();
    }
  });

  $effect(() => {
    if (!needsContinuousTicker) return;
    let rafId = 0;
    let lastCommit = 0;
    const MIN_FRAME_MS = 16; // ~60 Hz cap matching Flutter `_KaraokeView` (`minInterval = 16`)
    const tick = (now: number) => {
      if (typeof document !== 'undefined' && document.hidden) {
        rafId = 0;
        return;
      }
      // Behind another window the wipe still runs, at half the frame cost.
      if (now - lastCommit >= (renderGovernor.focused ? MIN_FRAME_MS : 33)) {
        lastCommit = now;
        liveAudioMs = currentClockAudioMs(now);
      }
      rafId = requestAnimationFrame(tick);
    };
    const onVisibility = () => {
      if (!document.hidden) {
        lastCommit = 0;
        liveAudioMs = currentClockAudioMs();
        if (!rafId) rafId = requestAnimationFrame(tick);
      } else if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    if (typeof document === 'undefined' || !document.hidden) {
      rafId = requestAnimationFrame(tick);
    }
    return () => {
      if (rafId) cancelAnimationFrame(rafId);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  });

  // One-shot boundary timer for line-synced mode, instrumental break dot thresholds,
  // and adaptive gap sleep/wake (matching Flutter `_armLineTimer` + `_scheduleWakeTimer`).
  $effect(() => {
    if (lineTimer) {
      clearTimeout(lineTimer);
      lineTimer = null;
      lineTimerTargetMs = -1;
    }
    if (needsContinuousTicker || !active || !playbackAdvancing || !doc?.synced || untimed) return;
    const lines = doc.lines;
    const curPos = liveAudioMs - offsetMs;
    const nextLineIdx = activeIdx + 1;
    const preWake =
      isWordKaraoke ||
      (!reduceMotion && (animStyle === 'hyper_warp' || animStyle === 'chaos_vortex'));

    let nextBoundaryMs: number | null = null;
    const pick = (candidate: number) => {
      if (candidate > curPos && (nextBoundaryMs === null || candidate < nextBoundaryMs)) {
        nextBoundaryMs = candidate;
      }
    };

    if (activeIdx >= 0 && activeIdx < lines.length && isWordKaraoke) {
      const groups = wordGroupsByLine[activeIdx];
      if (groups) {
        for (const wg of groups) {
          for (const syl of wg.syllables) {
            pick(syl.startMs);
            pick(syl.endMs);
          }
        }
      }
      const rGroups = romanWordGroupsByLine[activeIdx];
      if (rGroups) {
        for (const rw of rGroups) {
          pick(rw.startMs);
          pick(rw.endMs);
        }
      }
    }
    if (nextLineIdx >= 0 && nextLineIdx < lines.length) {
      const nextLineMs = lines[nextLineIdx].startMs;
      pick(preWake ? nextLineMs - 80 : nextLineMs);
      if (preWake) pick(nextLineMs);

      const gap = instrumentalBreaks[nextLineIdx];
      if (gap) {
        if (curPos < gap.start) {
          pick(gap.start);
        } else if (curPos < gap.end) {
          const span = Math.max(1, gap.end - gap.start);
          for (const threshold of [0.25, 0.5, 0.75]) {
            pick(Math.ceil(gap.start + threshold * span));
          }
        }
      }
    }
    if (nextBoundaryMs === null) return;
    const targetAudioMs = nextBoundaryMs + offsetMs;
    const nowAudioMs = currentClockAudioMs();
    const speed = clockAnchor.speed > 0 ? clockAnchor.speed : 1;
    const delayMs = Math.max(4, Math.round((targetAudioMs - nowAudioMs) / speed));
    if (delayMs > 180_000) return;
    lineTimerTargetMs = targetAudioMs;
    lineTimer = setTimeout(() => {
      lineTimer = null;
      if (active && playbackAdvancing && lineTimerTargetMs >= 0) {
        liveAudioMs = Math.max(currentClockAudioMs(), lineTimerTargetMs);
      }
    }, delayMs);
    return () => {
      if (lineTimer) {
        clearTimeout(lineTimer);
        lineTimer = null;
      }
    };
  });

  // Spatial Duet roles
  let vocalRoles = $derived(doc && track ? computeVocalRoles(doc.lines, track.artist) : []);
  let hasDuet = $derived(vocalRoles.some((r) => r === 'duetRight'));

  // Style-specific typography shared identically across idle & active so font metrics never snap/rewrap
  let lineFontWeight = $derived(
    animStyle === 'hyper_warp' || animStyle === 'chaos_vortex'
      ? 900
      : animStyle === 'kinetic_pop' || animStyle === 'glitch_snap' || animStyle === 'elastic_tilt'
        ? 800
        : 700
  );
  let lineFontStyle = $derived(
    animStyle === 'italic_wave' || animStyle === 'chaos_vortex' ? 'italic' : 'normal'
  );
  let baseStyleTracking = $derived.by(() => {
    switch (animStyle) {
      case 'kinetic_pop':
        return -0.5;
      case 'neon_cyber':
        return 0.55;
      case 'italic_wave':
        return 0.35;
      case 'glitch_snap':
        return 0.25;
      case 'elastic_tilt':
        return -0.4;
      case 'hyper_warp':
        return -0.8;
      case 'chaos_vortex':
        return 0.6;
      default:
        return -0.3;
    }
  });

  let activeShadow = $derived.by(() => {
    switch (animStyle) {
      case 'apple_fluid':
        return '0 0 10px color-mix(in srgb, var(--lw-lyric-ink) 38%, transparent)';
      case 'karaoke_bounce':
        return '0 0 6px color-mix(in srgb, var(--lw-lyric-ink) 30%, transparent)';
      case 'kinetic_pop':
        return '0 4px 10px rgba(0, 0, 0, 0.52), 0 0 6px color-mix(in srgb, var(--lw-lyric-ink) 28%, transparent)';
      case 'neon_cyber':
        return '0 0 10px color-mix(in srgb, var(--lw-accent) 90%, transparent), 0 0 24px color-mix(in srgb, var(--lw-accent) 55%, transparent)';
      case 'italic_wave':
        return '0 1px 14px color-mix(in srgb, var(--lw-lyric-ink) 45%, transparent)';
      case 'glitch_snap':
        return '-2.2px 0 1.5px rgba(0, 240, 255, 0.8), 2.2px 0 1.5px rgba(255, 42, 133, 0.8)';
      case 'elastic_tilt':
        return '0 0 14px color-mix(in srgb, var(--lw-accent) 50%, transparent), 2px 5px 12px rgba(0, 0, 0, 0.5)';
      case 'hyper_warp':
        return '-1.5px 0 6px rgba(0, 245, 255, 0.72), 1.5px 1px 14px rgba(123, 47, 255, 0.65)';
      case 'chaos_vortex':
        return '-1.8px -0.8px 5px rgba(255, 30, 110, 0.70), 1.8px 1px 10px rgba(255, 208, 0, 0.62)';
      default:
        return 'none';
    }
  });

  // Static enter/exit transform matching OG Flutter `_activeLineTransform` (transitions cleanly on line change only)
  function activeLineTransform(isRtl: boolean): string {
    const dir = isRtl ? -1 : 1;
    switch (animStyle) {
      case 'kinetic_pop':
        return 'scale3d(1.03, 1.03, 1)';
      case 'neon_cyber':
        return `scale3d(1.025, 1.025, 1) skewX(${(-3.15 * dir).toFixed(2)}deg)`;
      case 'italic_wave':
        return 'translate3d(0, -2px, 0) scale3d(1.025, 1.025, 1)';
      case 'glitch_snap':
        return 'scale3d(1.025, 1.025, 1)';
      case 'elastic_tilt':
        return `perspective(833px) rotateY(${(-3.72 * dir).toFixed(2)}deg) scale3d(1.03, 1.03, 1)`;
      case 'karaoke_bounce':
        return 'translate3d(0, -2px, 0) scale3d(1.02, 1.02, 1)';
      case 'hyper_warp':
        return 'perspective(714px) translate3d(0, -1.5px, 0) rotateX(-0.05rad) scale3d(1.02, 1.02, 1)';
      case 'chaos_vortex':
        return `perspective(625px) translate3d(0, -2px, 0) rotateY(${(0.05 * dir).toFixed(4)}rad) scale3d(1.02, 1.02, 1)`;
      default:
        return 'scale3d(1.02, 1.02, 1)';
    }
  }

  // Continuous beat-paced 3D reactor matrix matching OG Flutter `_crazyReactorMatrix` (zero CSS transition conflict!)
  function activeReactorTransform(isRtl: boolean): string {
    if (reduceMotion) return 'none';
    const dir = isRtl ? -1 : 1;
    if (animStyle === 'hyper_warp') {
      const t = ((Math.max(0, posMs) % 3200) / 3200) * 2 * Math.PI;
      const pulse = 1.008 + 0.01 * Math.sin(t * 2);
      const ty = -1.5 * Math.cos(t * 2);
      const rx = -0.04 + 0.03 * Math.cos(t);
      const ry = 0.04 * Math.sin(t) * dir;
      const rz = 0.01 * Math.sin(t * 2) * dir;
      return `perspective(714px) translate3d(0, ${ty.toFixed(2)}px, 0) rotateX(${rx.toFixed(4)}rad) rotateY(${ry.toFixed(4)}rad) rotateZ(${rz.toFixed(4)}rad) scale3d(${pulse.toFixed(3)}, ${pulse.toFixed(3)}, 1)`;
    }
    if (animStyle === 'chaos_vortex') {
      const t = ((Math.max(0, posMs) % 2400) / 2400) * 2 * Math.PI;
      const sx = 1.006 + 0.012 * Math.sin(t * 2);
      const sy = 1.006 + 0.012 * Math.cos(t * 2);
      const ty = -2.0 * Math.abs(Math.sin(t * 3));
      const skew = 0.03 * Math.cos(t * 2) * dir;
      const ry = 0.06 * Math.sin(t) * dir;
      const rx = 0.04 * Math.cos(t);
      const rz = 0.016 * Math.sin(t * 2) * dir;
      return `perspective(625px) translate3d(0, ${ty.toFixed(2)}px, 0) rotateY(${ry.toFixed(4)}rad) rotateX(${rx.toFixed(4)}rad) rotateZ(${rz.toFixed(4)}rad) skewX(${skew.toFixed(4)}rad) scale3d(${sx.toFixed(3)}, ${sy.toFixed(3)}, 1)`;
    }
    return 'none';
  }

  let lineTransitionDuration = $derived.by(() => {
    switch (animStyle) {
      case 'glitch_snap':
        return '170ms';
      case 'hyper_warp':
        return '260ms';
      case 'chaos_vortex':
        return '420ms';
      case 'kinetic_pop':
      case 'elastic_tilt':
        return '340ms';
      default:
        return '180ms';
    }
  });

  // Flutter curves: easeOutBack for the punchy styles (hyper_warp included), elasticOut for chaos,
  // easeOutExpo for glitch, easeOutCubic otherwise.
  let lineTransitionCurve = $derived.by(() => {
    switch (animStyle) {
      case 'kinetic_pop':
      case 'elastic_tilt':
      case 'hyper_warp':
        return 'cubic-bezier(0.34, 1.56, 0.64, 1)';
      case 'chaos_vortex':
        // Flutter Curves.elasticOut (period 0.4), sampled.
        return 'linear(0, 0.406, 0.855, 1.161, 1.273, 1.234, 1.125, 1.017, 0.95, 0.931, 0.946, 0.975, 1, 1.014, 1.017, 1.012, 1.005, 0.999, 0.996, 0.996, 0.997, 0.999, 1, 1.001, 1)';
      case 'glitch_snap':
        return 'cubic-bezier(0.16, 1, 0.3, 1)';
      default:
        return 'cubic-bezier(0.33, 1, 0.68, 1)';
    }
  });

  // Velocity-preserving critically-damped Apple Music spring scroller (18% upper-third focal anchor)
  let scrollEl = $state<HTMLDivElement | null>(null);
  let scrollAnimId = 0;
  let scrollTargetIdx = 0;
  let springPos = 0;
  let springVel = 0;
  let springLastNow = 0;
  let programmaticScrollUntil = 0;
  let lastScrolledIdx = -2;
  let lastScrolledTrack = '';
  let lastEnrichSig = '';
  let cachedLineTops: number[] | null = null;
  let cachedViewH = 0;
  let cachedMaxScroll = 0;
  let cachedScale = 1;

  function invalidateLineLayoutCache() {
    cachedLineTops = null;
  }

  $effect(() => {
    const el = scrollEl;
    void doc;
    void compact;
    void featuresStore.showTranslation;
    void featuresStore.showRomanized;
    invalidateLineLayoutCache();
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => invalidateLineLayoutCache());
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => ro.disconnect();
  });

  function ensureLineLayoutCache(): boolean {
    if (!scrollEl || !doc || doc.lines.length === 0) return false;
    if (cachedLineTops !== null) return true;
    const viewH = scrollEl.clientHeight;
    const maxScroll = Math.max(0, scrollEl.scrollHeight - viewH);
    const dpr = window.devicePixelRatio || 1;
    const zoom = parseFloat(document.documentElement.style.getPropertyValue('--lw-ui-scale')) || 1;
    const tops = new Array<number>(doc.lines.length).fill(-1);
    const nodes = scrollEl.querySelectorAll<HTMLElement>('[data-lyric-idx]');
    let scrollRect: DOMRect | null = null;
    for (const node of nodes) {
      const idx = Number(node.dataset.lyricIdx);
      if (!Number.isFinite(idx) || idx < 0 || idx >= tops.length) continue;
      let nodeTop = 0;
      let cursor: HTMLElement | null = node;
      while (cursor && cursor !== scrollEl) {
        nodeTop += cursor.offsetTop;
        cursor = cursor.offsetParent instanceof HTMLElement ? cursor.offsetParent : null;
      }
      if (cursor !== scrollEl) {
        scrollRect ??= scrollEl.getBoundingClientRect();
        nodeTop = node.getBoundingClientRect().top - scrollRect.top + scrollEl.scrollTop;
      }
      tops[idx] = nodeTop;
    }
    cachedLineTops = tops;
    cachedViewH = viewH;
    cachedMaxScroll = maxScroll;
    cachedScale = dpr * zoom;
    return true;
  }

  function computeDesiredScrollTop(clampedIdx: number): number | null {
    if (!ensureLineLayoutCache() || !cachedLineTops) return null;
    const nodeTop = cachedLineTops[clampedIdx] ?? -1;
    if (nodeTop < 0) return null;
    if (cachedMaxScroll <= 0) return 0;

    const anchor = lyricFollowAlignment(clampedIdx, compact, 0.18);
    // Snap to a device pixel: a fractional resting offset gets re-rounded whenever syllable
    // transforms promote/demote layers, making the whole lyric column jump ~2px.
    const desired = Math.round((nodeTop - cachedViewH * anchor) * cachedScale) / cachedScale;
    return Math.max(0, Math.min(cachedMaxScroll, desired));
  }

  function scrollToIndex(idx: number, animate = true) {
    if (!scrollEl || !doc || doc.lines.length === 0) return;
    const clampedIdx = Math.max(0, Math.min(doc.lines.length - 1, idx));
    scrollTargetIdx = clampedIdx;
    const desiredTop = computeDesiredScrollTop(clampedIdx);
    if (desiredTop === null) return;

    if (!animate || reduceMotion || Math.abs(desiredTop - scrollEl.scrollTop) < 1.5) {
      cancelAnimationFrame(scrollAnimId);
      scrollAnimId = 0;
      springVel = 0;
      springPos = desiredTop;
      programmaticScrollUntil = performance.now() + 120;
      scrollEl.scrollTop = desiredTop;
      return;
    }

    if (!scrollAnimId) {
      springPos = scrollEl.scrollTop;
      springLastNow = performance.now();

      const scale = cachedScale || 1;
      let cachedTargetIdx = scrollTargetIdx;
      let cachedDesired = desiredTop;
      const omega = 13.5; // Critically-damped angular frequency (~380ms smooth settle, zero overshoot)
      const step = (now: number) => {
        if (!scrollEl) {
          scrollAnimId = 0;
          return;
        }
        if (scrollTargetIdx !== cachedTargetIdx) {
          cachedTargetIdx = scrollTargetIdx;
          cachedDesired = computeDesiredScrollTop(scrollTargetIdx) ?? cachedDesired;
        }
        const liveDesired = cachedDesired;
        const dt = Math.min(0.05, Math.max(0.001, (now - springLastNow) / 1000));
        springLastNow = now;

        const err = springPos - liveDesired;
        const expTerm = Math.exp(-omega * dt);
        springPos = liveDesired + (err + (springVel + omega * err) * dt) * expTerm;
        springVel = (springVel - omega * (springVel + omega * err) * dt) * expTerm;

        programmaticScrollUntil = now + 90;
        if (Math.abs(liveDesired - springPos) < 0.5 && Math.abs(springVel) < 4) {
          scrollEl.scrollTop = liveDesired;
          springPos = liveDesired;
          springVel = 0;
          scrollAnimId = 0;
          return;
        }
        // Every frame, not just the resting one, lands on a whole device pixel: each line is its
        // own layer, so fractional offsets round differently per line and the column wobbles.
        scrollEl.scrollTop = Math.round(springPos * scale) / scale;
        scrollAnimId = requestAnimationFrame(step);
      };
      scrollAnimId = requestAnimationFrame(step);
    }
  }

  let wasActive = true;
  $effect(() => {
    const tid = doc?.trackId ?? '';
    const idx = activeIdx;
    const isFollow = following;
    const isShown = active;
    const enrichSig = doc
      ? `${featuresStore.showTranslation}:${featuresStore.showRomanized}:${doc.lines.length}:${Boolean(doc.lines[0]?.translation)}:${Boolean(doc.lines[0]?.romanized)}`
      : '';
    if (!isShown) {
      wasActive = false;
      return;
    }
    const becameActive = !wasActive;
    wasActive = true;
    if (!doc || !isFollow || untimed) return;

    const trackChanged = tid !== lastScrolledTrack;
    if (trackChanged || becameActive) {
      lastScrolledTrack = tid;
      lastScrolledIdx = idx;
      lastEnrichSig = enrichSig;
      queueMicrotask(() => scrollToIndex(Math.max(0, idx), false));
      return;
    }

    if (idx !== lastScrolledIdx) {
      const wasPreCue = lastScrolledIdx < 0;
      lastScrolledIdx = idx;
      lastEnrichSig = enrichSig;
      scrollToIndex(Math.max(0, idx), !wasPreCue && idx > 0);
      return;
    }

    if (enrichSig !== lastEnrichSig) {
      lastEnrichSig = enrichSig;
      if (idx > 0) {
        queueMicrotask(() => scrollToIndex(idx, true));
      }
    }
  });

  function handleUserWheel() {
    if (following && doc?.synced && !untimed) {
      cancelAnimationFrame(scrollAnimId);
      scrollAnimId = 0;
      springVel = 0;
      following = false;
    }
  }

  function handleTouchMove() {
    if (performance.now() > programmaticScrollUntil && following && doc?.synced && !untimed) {
      cancelAnimationFrame(scrollAnimId);
      scrollAnimId = 0;
      springVel = 0;
      following = false;
    }
  }

  function resumeFollowing() {
    following = true;
    scrollToIndex(Math.max(0, activeIdx), true);
  }

  function seekToLine(line: LyricLine, idx: number) {
    if (selectMode) {
      if (selectedIndices.includes(idx)) {
        selectedIndices = selectedIndices.filter((i) => i !== idx);
      } else {
        selectedIndices = [...selectedIndices, idx];
      }
      return;
    }
    if (!doc?.synced || untimed) return;
    // Matches OG Flutter: `seekTargetMs = lineMs + _offsetMs`
    const seekSec = Math.max(0, (line.startMs + offsetMs) / 1000);
    playerStore.seek(seekSec);
  }

  function toggleSelectMode() {
    selectMode = !selectMode;
    if (selectMode) {
      following = false;
    } else {
      selectedIndices = [];
    }
    moreMenuOpen = false;
    pokeControls();
  }

  function shareSongExcerpt() {
    if (!doc || doc.lines.length === 0) return;
    const idx = activeIdx;
    let slice: LyricLine[];
    if (idx < 0 || idx >= doc.lines.length) {
      slice = doc.lines.slice(0, 8);
    } else {
      const start = Math.max(0, idx - 2);
      const end = Math.min(doc.lines.length, idx + 6);
      slice = doc.lines.slice(start, end);
    }
    shareLines = slice.map((l) => l.text).filter(Boolean);
    moreMenuOpen = false;
  }

  function shareSelectedLines() {
    if (!doc || selectedIndices.length === 0) return;
    const sorted = [...selectedIndices]
      .filter((i) => i >= 0 && i < doc!.lines.length)
      .sort((a, b) => a - b)
      .slice(0, 12);
    shareLines = sorted.map((i) => doc!.lines[i].text).filter(Boolean);
    moreMenuOpen = false;
  }

  function syllableClockMs(pos: number, startMs: number, endMs: number): number {
    if (pos <= startMs) return startMs;
    if (pos >= endMs) return endMs;
    return pos;
  }

  function formatOffset(ms: number): string {
    if (ms === 0) return '0.0s';
    const sign = ms > 0 ? '+' : '-';
    return `${sign}${(Math.abs(ms) / 1000).toFixed(1)}s`;
  }

  function lineWordsForKaraoke(line: LyricLine) {
    if (line.words && line.words.length > 0) {
      return groupSyllablesIntoWords(line.words, line.text);
    }
    const interpolated = interpolateLineWords(
      line.text,
      line.startMs,
      Math.max(80, line.endMs - line.startMs)
    );
    return groupSyllablesIntoWords(interpolated, line.text);
  }

  function distanceOpacity(idx: number, active: number): number {
    if (selectMode) return 1;
    if (untimed) return 0.92;
    if (idx === active) return 1;
    const isPast = active >= 0 && idx < active;
    if (!following) return isPast ? 0.68 : 0.78;
    const dist = Math.abs(idx - (active >= 0 ? active : 0));
    const base =
      dist === 1
        ? (isPast ? 0.48 : 0.62)
        : dist === 2
          ? (isPast ? 0.36 : 0.46)
          : (isPast ? 0.28 : 0.34);
    if (overVideo) {
      return Math.max(base, dist === 1 ? 0.68 : dist === 2 ? 0.54 : 0.42);
    }
    return base;
  }

  let toolbarStatusTitle = $derived.by(() => {
    if (!doc) return 'Lyrics';
    if (doc.isInstrumental) return 'Instrumental';
    if (featuresStore.wordByWord) {
      if (doc.wordSynced) return 'Karaoke · Syllable Synced';
      if (doc.synced) return 'Synced Lyrics';
      return doc.provider || 'Lyrics';
    }
    if (doc.synced) return 'Apple Music · Line Synced';
    return doc.provider || 'Lyrics';
  });

  let effectiveSelectedProvider = $derived.by(() => {
    if (doc?.provider) {
      const resolved = lyricsSourceToProviderId(doc.provider);
      if (resolved) return resolved;
    }
    return featuresStore.getEffectiveProviderId(track?.id);
  });

  function hoverMoreSubmenu(sub: MoreSubmenu) {
    if (closeSubTimer) {
      clearTimeout(closeSubTimer);
      closeSubTimer = null;
    }
    if (hoverSubTimer) clearTimeout(hoverSubTimer);
    if (moreSubmenu === sub) return;
    hoverSubTimer = setTimeout(() => {
      moreSubmenu = sub;
    }, 160);
  }

  function keepMoreSubmenu() {
    if (hoverSubTimer) {
      clearTimeout(hoverSubTimer);
      hoverSubTimer = null;
    }
    if (closeSubTimer) {
      clearTimeout(closeSubTimer);
      closeSubTimer = null;
    }
  }

  function scheduleCloseMoreSubmenu() {
    if (hoverSubTimer) {
      clearTimeout(hoverSubTimer);
      hoverSubTimer = null;
    }
    if (closeSubTimer) clearTimeout(closeSubTimer);
    closeSubTimer = setTimeout(() => {
      moreSubmenu = null;
    }, 280);
  }

  onDestroy(() => {
    cancelAnimationFrame(scrollAnimId);
    if (lineTimer) clearTimeout(lineTimer);
    if (hideTimer) clearTimeout(hideTimer);
    if (hoverSubTimer) clearTimeout(hoverSubTimer);
    if (closeSubTimer) clearTimeout(closeSubTimer);
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  data-lw="lyrics-view"
  data-animation={animStyle}
  class:reduce-motion={reduceMotion}
  class:over-video={overVideo}
  onpointerenter={pokeControls}
  onpointermove={pokeControls}
  class="lw-karaoke-root relative flex h-full min-h-0 w-full flex-col"
>
  <!-- 1. OG Flutter `_KaraokeToolbar` (auto-hides on idle, stays visible on empty/instrumental so source switcher works) -->
  {#if showHeaderControls && track}
    {@const hasLyrics = Boolean(doc && !doc.isInstrumental && doc.lines.length > 0)}
    <div
      class="shrink-0 transition-opacity duration-180"
      class:pointer-events-none={!controlsShown}
      style:opacity={controlsShown ? 1 : 0}
      style:padding={`${compact ? 4 : 4}px ${(compact ? 8 : 4) + toolbarRightInset}px 8px ${compact ? 8 : 4}px`}
    >
      <div
        class="flex items-center gap-1.5 rounded-[14px] border border-[var(--lw-outline)] bg-[var(--lw-panel-translucent)] px-3 py-1.5"
      >
        <span class="min-w-0 flex-1 truncate text-[12px] font-semibold text-[var(--lw-text-primary)]">
          {toolbarStatusTitle}
        </span>

        <!-- `_SourceMenu` -->
        <div
          class="relative"
          use:dismissFlyout={{
            open: sourceMenuOpen,
            close: () => {
              sourceMenuOpen = false;
              pokeControls();
            },
          }}
        >
          <button
            type="button"
            onclick={() => {
              moreMenuOpen = false;
              sourceMenuOpen = !sourceMenuOpen;
              pokeControls();
            }}
            use:waveTooltip={doc?.provider ? `Source: ${doc.provider} · Change` : 'Change lyrics source'}
            class="flex h-[26px] w-[26px] cursor-pointer items-center justify-center rounded-[10px] text-[var(--lw-text-primary)]/90 transition hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
          >
            <WaveIcon name="lyrics" size={13} />
          </button>

          <div
            data-open={sourceMenuOpen}
            inert={!sourceMenuOpen}
            class="lw-popover lw-flyout-surface absolute top-8 right-0 z-50 max-h-[360px] w-[236px] overflow-y-auto"
          >
            {#each LYRICS_PROVIDERS as p (p.id)}
              {@const checked = effectiveSelectedProvider === p.id}
              <button
                type="button"
                onclick={() => {
                  featuresStore.selectTrackLyricsProvider(track, p.id);
                  sourceMenuOpen = false;
                  pokeControls();
                }}
                class="lw-menu-row"
              >
                <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                  {#if checked}<WaveIcon name="check" size={12} />{/if}
                </span>
                <span class="min-w-0 flex-1 truncate">{p.label}</span>
              </button>
            {/each}
            <div class="lw-menu-sep"></div>
            <button
              type="button"
              onclick={() => {
                featuresStore.selectTrackLyricsProvider(track, null);
                sourceMenuOpen = false;
                pokeControls();
              }}
              class="lw-menu-row"
            >
              <WaveIcon name="refresh" size={13} />
              <span class="min-w-0 flex-1 truncate">Try another source</span>
            </button>
          </div>
        </div>

        <!-- Timing Offset Pill `[-] 0.0s [+] [Reset]` -->
        {#if hasLyrics && doc?.synced && !untimed}
          <div
            class="flex items-center gap-0.5 rounded-[10px] border border-[var(--lw-outline)] bg-[var(--lw-wash-hover)] px-1 py-0.5 tabular-nums"
          >
            <button
              type="button"
              onclick={() => featuresStore.adjustLyricsOffset(track.id, -500)}
              use:waveTooltip={'Lyrics earlier (-0.5s)'}
              class="flex h-[22px] w-[22px] cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-primary)]/90 hover:bg-[var(--lw-wash-hover)]"
            ><WaveIcon name="remove" size={11} /></button>
            <span
              use:waveTooltip={'Timing offset for this track'}
              class="px-1 text-[11px] font-semibold {offsetMs !== 0 ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-primary)]'}"
            >
              {formatOffset(offsetMs)}
            </span>
            <button
              type="button"
              onclick={() => featuresStore.adjustLyricsOffset(track.id, 500)}
              use:waveTooltip={'Lyrics later (+0.5s)'}
              class="flex h-[22px] w-[22px] cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-primary)]/90 hover:bg-[var(--lw-wash-hover)]"
            ><WaveIcon name="plus" size={11} /></button>
            {#if offsetMs !== 0}
              <button
                type="button"
                onclick={() => featuresStore.resetLyricsOffset(track.id)}
                use:waveTooltip={'Reset offset to 0.0s'}
                class="flex h-[22px] w-[22px] cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-primary)]/90 hover:bg-[var(--lw-wash-hover)]"
              >
                <WaveIcon name="reset" size={11} />
              </button>
            {/if}
          </div>
        {/if}

        <!-- `More (...)` Menu -->
        {#if hasLyrics}
          <div
            class="relative"
            use:dismissFlyout={{
              open: moreMenuOpen,
              close: () => {
                moreMenuOpen = false;
                moreSubmenu = null;
                pokeControls();
              },
            }}
          >
            <button
              type="button"
              onclick={() => {
                sourceMenuOpen = false;
                moreMenuOpen = !moreMenuOpen;
                moreSubmenu = null;
                pokeControls();
              }}
              use:waveTooltip={'More'}
              class="flex h-[26px] w-[26px] cursor-pointer items-center justify-center rounded-[10px] transition hover:bg-[var(--lw-wash-hover)] {selectMode ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-primary)]/90'}"
            >
              <WaveIcon name="more" size={13} />
            </button>

            <div
              data-open={moreMenuOpen}
              inert={!moreMenuOpen}
              class="lw-popover lw-has-cascade lw-flyout-surface absolute top-8 right-0 z-50 w-[232px]"
            >
              <button
                type="button"
                onpointerenter={scheduleCloseMoreSubmenu}
                onclick={() => featuresStore.setLyricsRomanized(!featuresStore.showRomanized)}
                class="lw-menu-row"
              >
                <WaveIcon name="readingMode" size={13} />
                <span class="min-w-0 flex-1 truncate">Romanisation</span>
                <span class="lw-menu-hint">{featuresStore.showRomanized ? 'On' : 'Off'}</span>
              </button>

              <!-- Text size submenu -->
              <div
                role="presentation"
                class="relative"
                onpointerenter={() => hoverMoreSubmenu('textSize')}
                onpointerleave={scheduleCloseMoreSubmenu}
              >
                <button
                  type="button"
                  data-highlighted={moreSubmenu === 'textSize'}
                  onclick={() => (moreSubmenu = moreSubmenu === 'textSize' ? null : 'textSize')}
                  class="lw-menu-row"
                >
                  <WaveIcon name="fontSize" size={13} />
                  <span class="min-w-0 flex-1 truncate">Text size</span>
                  <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
                </button>
                {#if moreSubmenu === 'textSize'}
                  <div
                    role="menu"
                    tabindex="-1"
                    onpointerenter={keepMoreSubmenu}
                    onpointerleave={scheduleCloseMoreSubmenu}
                    class="absolute top-[-4px] right-full z-50 w-[184px] pr-1.5"
                  >
                    <div class="lw-flyout-surface">
                      {#each LYRICS_TEXT_SCALES as s (s.scale)}
                        <button
                          type="button"
                          onclick={() => {
                            featuresStore.setLyricsTextScale(s.scale);
                            moreMenuOpen = false;
                            moreSubmenu = null;
                          }}
                          class="lw-menu-row"
                        >
                          <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                            {#if Math.abs(featuresStore.lyricsFontScale - s.scale) < 0.04}<WaveIcon name="check" size={12} />{/if}
                          </span>
                          <span class="min-w-0 flex-1 truncate">{s.label}</span>
                        </button>
                      {/each}
                    </div>
                  </div>
                {/if}
              </div>

              <!-- Translation submenu -->
              <div
                role="presentation"
                class="relative"
                onpointerenter={() => hoverMoreSubmenu('translation')}
                onpointerleave={scheduleCloseMoreSubmenu}
              >
                <button
                  type="button"
                  data-highlighted={moreSubmenu === 'translation'}
                  onclick={() => (moreSubmenu = moreSubmenu === 'translation' ? null : 'translation')}
                  class="lw-menu-row"
                >
                  <WaveIcon name="localeLanguage" size={13} />
                  <span class="min-w-0 flex-1 truncate">Translation</span>
                  <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
                </button>
                {#if moreSubmenu === 'translation'}
                  <div
                    role="menu"
                    tabindex="-1"
                    onpointerenter={keepMoreSubmenu}
                    onpointerleave={scheduleCloseMoreSubmenu}
                    class="absolute top-[-4px] right-full z-50 w-[196px] pr-1.5"
                  >
                    <div class="lw-flyout-surface max-h-[320px] overflow-y-auto">
                      {#each LYRICS_TRANSLATION_OPTIONS as opt (opt.id)}
                        <button
                          type="button"
                          onclick={() => {
                            featuresStore.setLyricsTranslationLang(opt.id);
                            moreMenuOpen = false;
                            moreSubmenu = null;
                          }}
                          class="lw-menu-row"
                        >
                          <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                            {#if featuresStore.lyricsTranslationLang === opt.id}<WaveIcon name="check" size={12} />{/if}
                          </span>
                          <span class="min-w-0 flex-1 truncate">{opt.label}</span>
                        </button>
                      {/each}
                    </div>
                  </div>
                {/if}
              </div>

              <!-- Auto-hide submenu -->
              <div
                role="presentation"
                class="relative"
                onpointerenter={() => hoverMoreSubmenu('autoHide')}
                onpointerleave={scheduleCloseMoreSubmenu}
              >
                <button
                  type="button"
                  data-highlighted={moreSubmenu === 'autoHide'}
                  onclick={() => (moreSubmenu = moreSubmenu === 'autoHide' ? null : 'autoHide')}
                  class="lw-menu-row"
                >
                  <WaveIcon name="clock" size={13} />
                  <span class="min-w-0 flex-1 truncate">Auto-hide</span>
                  <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
                </button>
                {#if moreSubmenu === 'autoHide'}
                  <div
                    role="menu"
                    tabindex="-1"
                    onpointerenter={keepMoreSubmenu}
                    onpointerleave={scheduleCloseMoreSubmenu}
                    class="absolute top-[-4px] right-full z-50 w-[184px] pr-1.5"
                  >
                    <div class="lw-flyout-surface">
                      {#each LYRICS_AUTO_HIDE_OPTIONS as opt (opt.seconds)}
                        <button
                          type="button"
                          onclick={() => {
                            featuresStore.setLyricsAutoHideSeconds(opt.seconds);
                            moreMenuOpen = false;
                            moreSubmenu = null;
                            pokeControls();
                          }}
                          class="lw-menu-row"
                        >
                          <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                            {#if featuresStore.lyricsAutoHideSeconds === opt.seconds}<WaveIcon name="check" size={12} />{/if}
                          </span>
                          <span class="min-w-0 flex-1 truncate">{opt.label}</span>
                        </button>
                      {/each}
                    </div>
                  </div>
                {/if}
              </div>

              <!-- Animation style submenu -->
              <div
                role="presentation"
                class="relative"
                onpointerenter={() => hoverMoreSubmenu('animation')}
                onpointerleave={scheduleCloseMoreSubmenu}
              >
                <button
                  type="button"
                  data-highlighted={moreSubmenu === 'animation'}
                  onclick={() => (moreSubmenu = moreSubmenu === 'animation' ? null : 'animation')}
                  class="lw-menu-row"
                >
                  <WaveIcon name="brush" size={13} />
                  <span class="min-w-0 flex-1 truncate">Animation style</span>
                  <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
                </button>
                {#if moreSubmenu === 'animation'}
                  <div
                    role="menu"
                    tabindex="-1"
                    onpointerenter={keepMoreSubmenu}
                    onpointerleave={scheduleCloseMoreSubmenu}
                    class="absolute top-[-4px] right-full z-50 w-[208px] pr-1.5"
                  >
                    <div class="lw-flyout-surface max-h-[320px] overflow-y-auto">
                      {#each LYRICS_ANIMATION_OPTIONS as anim (anim.id)}
                        <button
                          type="button"
                          onclick={() => {
                            featuresStore.setLyricsAnimation(anim.id);
                            moreMenuOpen = false;
                            moreSubmenu = null;
                          }}
                          class="lw-menu-row"
                        >
                          <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                            {#if featuresStore.lyricsAnimation === anim.id}<WaveIcon name="check" size={12} />{/if}
                          </span>
                          <span class="min-w-0 flex-1 truncate">{anim.label}</span>
                        </button>
                      {/each}
                    </div>
                  </div>
                {/if}
              </div>

              <div class="lw-menu-sep"></div>

              <button
                type="button"
                onpointerenter={scheduleCloseMoreSubmenu}
                onclick={toggleSelectMode}
                class="lw-menu-row"
              >
                <WaveIcon name="queue" size={13} />
                <span class="min-w-0 flex-1 truncate">
                  {selectMode ? 'Stop selecting lines' : 'Select lines'}
                </span>
              </button>

              <button
                type="button"
                onpointerenter={scheduleCloseMoreSubmenu}
                onclick={shareSongExcerpt}
                class="lw-menu-row"
              >
                <WaveIcon name="share" size={13} />
                <span class="min-w-0 flex-1 truncate">Share song card</span>
              </button>

              <button
                type="button"
                disabled={!selectMode || selectedIndices.length === 0}
                onpointerenter={scheduleCloseMoreSubmenu}
                onclick={shareSelectedLines}
                class="lw-menu-row"
              >
                <WaveIcon name="share" size={13} />
                <span class="min-w-0 flex-1 truncate">
                  {selectedIndices.length === 0
                    ? 'Share selected lines'
                    : `Share ${selectedIndices.length} lines`}
                </span>
              </button>
            </div>
          </div>
        {/if}

        <!-- Follow-scroll Pin / Unpin -->
        {#if hasLyrics && doc?.synced && !untimed}
          <button
            type="button"
            onclick={() => {
              if (!following) resumeFollowing();
              else following = false;
            }}
            use:waveTooltip={following ? 'Pause automatic scrolling' : 'Return to the line being sung'}
            class="flex h-[26px] w-[26px] cursor-pointer items-center justify-center rounded-[10px] transition hover:bg-[var(--lw-wash-hover)] {following ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-primary)]/90'}"
          >
            <WaveIcon name={following ? 'pin' : 'unpin'} size={13} />
          </button>
        {/if}

        {#if onClose}
          <button
            type="button"
            onclick={onClose}
            use:waveTooltip={'Close panel'}
            class="flex h-[26px] w-[26px] cursor-pointer items-center justify-center rounded-[10px] text-[var(--lw-text-primary)]/90 transition hover:bg-[var(--lw-wash-hover)]"
          >
            <WaveIcon name="close" size={13} />
          </button>
        {/if}
      </div>
    </div>
  {/if}

  <!-- 2. Multi-line Share Card Selection Banner (`_SelectBanner`) -->
  {#if selectMode}
    <div
      class="mx-2 mb-2 flex shrink-0 items-center gap-2 rounded-[10px] border border-[var(--lw-accent)]/50 bg-[var(--lw-accent-subtle)] px-3 py-1.5"
    >
      <WaveIcon name="checkList" size={13} class="shrink-0 text-[var(--lw-accent-ink)]" />
      <span class="min-w-0 flex-1 truncate text-[12px] text-[var(--lw-text-secondary)]">
        {selectedIndices.length === 0
          ? 'Tap lines to include them on the card'
          : selectedIndices.length === 1
            ? '1 line selected'
            : `${selectedIndices.length} lines selected`}
      </span>
      <Buttons
        variant="primary"
        size="sm"
        disabled={selectedIndices.length === 0}
        onclick={shareSelectedLines}
      >
        Share
      </Buttons>
      <Buttons variant="secondary" size="sm" onclick={toggleSelectMode}>Cancel</Buttons>
    </div>
  {/if}

  <!-- 3. Lyrics Stage Body (Loading / Error / Instrumental / Empty / Karaoke Viewport) -->
  <div class="relative min-h-0 flex-1">
    {#if !track}
      <div class="flex h-full min-h-[200px] flex-col items-center justify-center px-6 text-center">
        <div class="text-[15px] font-semibold text-[var(--lw-text-primary)]">Nothing playing</div>
        <div class="mt-1 text-[12.5px] text-[var(--lw-text-secondary)]">
          Play a track to view synced lyrics.
        </div>
      </div>
    {:else if !doc && featuresStore.lyricsLoading}
      <div class="flex h-full min-h-[200px] flex-col items-center justify-center gap-2.5 px-6 text-center">
        <div class="h-5 w-5 animate-spin rounded-full border-2 border-[var(--lw-outline)] border-t-[var(--lw-accent)]"></div>
        <div class="text-[13px] font-medium text-[var(--lw-text-secondary)]">Finding lyrics…</div>
      </div>
    {:else if !doc && errorMsg}
      <div class="flex h-full min-h-[200px] flex-col items-center justify-center gap-2 px-6 text-center">
        <div class="text-[15px] font-semibold text-[var(--lw-text-primary)]">Lyrics unavailable</div>
        <div class="text-[12.5px] text-[var(--lw-text-secondary)]">
          Check your connection and try again.
        </div>
        <div class="mt-2">
          <Buttons
            variant="secondary"
            size="sm"
            onclick={() => void featuresStore.fetchLyricsForTrack(track, { forceRefresh: true })}
          >
            Try again
          </Buttons>
        </div>
      </div>
    {:else if doc?.isInstrumental}
      <div class="flex h-full min-h-[200px] flex-col items-center justify-center gap-1.5 px-6 text-center">
        <WaveIcon name="music" size={24} class="mb-1 text-[var(--lw-text-tertiary)]" />
        <div class="text-[15px] font-semibold text-[var(--lw-text-primary)]">Instrumental</div>
        <div class="text-[12.5px] text-[var(--lw-text-secondary)]">No lyrics for this track.</div>
      </div>
    {:else if !doc || doc.lines.length === 0}
      <div class="flex h-full min-h-[200px] flex-col items-center justify-center gap-1.5 px-6 text-center">
        <WaveIcon name="lyrics" size={24} class="mb-1 text-[var(--lw-text-tertiary)]" />
        <div class="text-[15px] font-semibold text-[var(--lw-text-primary)]">No lyrics found</div>
        <div class="text-[12.5px] text-[var(--lw-text-secondary)]">
          Pick another source, or check back later.
        </div>
        <div class="mt-2 flex items-center gap-2">
          <Buttons
            variant="secondary"
            size="sm"
            onclick={() => featuresStore.selectTrackLyricsProvider(track, null)}
          >
            Try another source
          </Buttons>
          <Buttons
            variant="ghost"
            size="sm"
            onclick={() => void featuresStore.fetchLyricsForTrack(track, { forceRefresh: true })}
          >
            Try again
          </Buttons>
        </div>
      </div>
    {:else}
      <!-- Masked Scrolling Karaoke Viewport (10% top / 10% bottom ShaderMask parity) -->
      <div
        bind:this={scrollEl}
        bind:clientWidth={viewportWidth}
        onwheel={handleUserWheel}
        ontouchmove={handleTouchMove}
        class="lw-karaoke-scroll relative h-full w-full overflow-y-auto"
        style:padding={compact ? `round(nearest, 24vh, var(--lw-px-step, 1px)) 16px 84px 16px` : `round(nearest, 18vh, var(--lw-px-step, 1px)) 28px 120px 28px`}
      >
        <div class="mx-auto flex w-full max-w-[960px] flex-col">
          {#each doc.lines as line, i (`${doc.trackId}-${i}-${line.startMs}`)}
            {@const isCurrent = !untimed && i === activeIdx}
            {@const isActive = isCurrent}
            {@const rtl = isRtlText(line.text)}
            {@const joined = isJoinedScript(line.text)}
            {@const tracking = joined ? 0 : baseStyleTracking}
            {@const role = vocalRoles[i] ?? 'leadLeft'}
            {@const isDuetRight = role === 'duetRight'}
            {@const isUnison = role === 'unisonCenter'}
            {@const trimmedText = line.text.trim()}
            {@const isBackground =
              (line.words && line.words.length > 0 && line.words.every((w) => w.isBackground)) ||
              (trimmedText.startsWith('(') && trimmedText.endsWith(')'))}
            {@const effectiveSize = isBackground ? baseFontSize * 0.65 : baseFontSize}
            {@const romFontSize = Math.max(11, effectiveSize * 0.44)}
            {@const transFontSize = Math.max(12.5, effectiveSize * 0.5)}
            {@const instrumentalBreak = !untimed ? instrumentalBreaks[i] : null}
            {@const lineAlpha = isActive ? 1 : distanceOpacity(i, activeIdx)}
            {@const selected = selectedIndices.includes(i)}
            {@const canTap = selectMode || (!untimed && doc.synced)}
            {@const wordGroups = isWordKaraoke ? wordGroupsByLine[i] : undefined}
            {@const usesReactor =
              isActive && !reduceMotion && (animStyle === 'hyper_warp' || animStyle === 'chaos_vortex')}

            <div
              data-lw="lyrics-line"
              data-lyric-idx={i}
              data-active={isCurrent}
              data-stanza-start={line.stanzaStart || undefined}
              style:margin-top={line.stanzaStart && i > 0 && !instrumentalBreak ? devPx(effectiveSize * (compact ? 0.55 : 0.8)) : undefined}
              style:margin-bottom={devPx(6)}
              class="flex flex-col {isDuetRight
                ? 'items-end'
                : isUnison
                  ? 'items-center'
                  : 'items-start'}"
            >
              {#if instrumentalBreak}
                {@const breakActive = i === breakIdx}
                {@const progress = breakActive ? breakProgress : activeIdx >= i ? 1 : 0}
                <div class="lyric-break-collapse" aria-hidden={!breakActive}>
                  <div class="min-h-0 overflow-hidden">
                    <div
                      aria-label={breakActive ? 'Instrumental break' : undefined}
                      class="lyric-break flex items-center py-1 {compact ? 'px-2' : 'px-3'}"
                      class:break-active={breakActive}
                      class:break-playing={breakActive && playbackAdvancing}
                      style:font-size={`${effectiveSize.toFixed(1)}px`}
                      style:line-height={devPx(effectiveSize * 0.95)}
                    >
                      <span class="break-note" aria-hidden="true">♪︎</span>
                      {#each [0.25, 0.5, 0.75] as threshold (threshold)}
                        <span class="break-dot" class:lit={progress >= threshold} aria-hidden="true"></span>
                      {/each}
                    </div>
                  </div>
                </div>
              {/if}

              <!-- Tappable Lyric Block -->
              <div
                class="max-w-full rounded-[12px] transition-colors duration-150 {selected
                  ? 'bg-[var(--lw-accent)]/16'
                  : ''}"
                style:max-width={isUnison || compact || !hasDuet
                  ? 'round(down, 94%, var(--lw-px-step, 1px))'
                  : 'round(down, 86%, var(--lw-px-step, 1px))'}
              >
                <button
                  type="button"
                  disabled={!canTap}
                  onclick={() => seekToLine(line, i)}
                  dir={rtl ? 'rtl' : 'ltr'}
                  class="lw-lyric-btn group block w-full rounded-[10px] {canTap
                    ? 'cursor-pointer'
                    : 'cursor-default'} {isDuetRight
                    ? 'text-right'
                    : isUnison
                      ? 'text-center'
                      : 'text-left'}"
                  style:padding={compact ? `${devPx(6)} 14px` : isWordKaraoke ? `${devPx(6)} 18px` : `${devPx(8)} 18px`}
                  style:padding-right={!rtl ? (compact ? '18px' : '22px') : undefined}
                  style:padding-left={rtl ? (compact ? '18px' : '22px') : undefined}
                  style:opacity={lineAlpha}
                  style:transform={isActive && !reduceMotion ? activeLineTransform(rtl) : undefined}
                  style:transform-origin={rtl || isDuetRight
                    ? 'right center'
                    : isUnison
                      ? 'center center'
                      : 'left center'}
                  style:transition={reduceMotion
                    ? 'none'
                    : `transform ${lineTransitionDuration} ${lineTransitionCurve}, opacity 220ms cubic-bezier(0.22, 1, 0.36, 1), background-color 150ms ease`}
                >
                  <div
                    class="lw-lyric-reactor"
                    style:transform={usesReactor ? activeReactorTransform(rtl) : undefined}
                    style:transform-origin={rtl || isDuetRight
                      ? 'right center'
                      : isUnison
                        ? 'center center'
                        : 'left center'}
                  >
                    <!-- Main Sung Text / Progressive Word-by-Word Karaoke Wipe -->
                    <div
                      class="lw-lyric-main"
                      style:font-size={`${effectiveSize.toFixed(1)}px`}
                      style:font-weight={lineFontWeight}
                      style:font-style={lineFontStyle}
                      style:line-height={devPx(effectiveSize * (effectiveSize >= 40 ? 1.24 : 1.32))}
                      style:letter-spacing={`${tracking}px`}
                    >
                      {#if isActive && wordGroups?.length}
                        <span class="text-[var(--lw-lyric-ink)]">
                          {#each wordGroups as wg, wgi (wgi)}
                            <span
                              class="lyric-word"
                              class:wrap-syllables={wg.canWrap}
                            >{#each wg.syllables as syl, si (si)}<KaraokeSyllable
                                syllable={syl}
                                posMs={syllableClockMs(posMs, syl.startMs, syl.endMs)}
                                isRtl={rtl}
                                animationStyle={animStyle}
                                animateMotion={!reduceMotion}
                                playing={playbackAdvancing}
                                {activeShadow}
                              />{/each}</span>{#if wg.hasTrailingSpace}{' '}{/if}
                          {/each}
                        </span>
                      {:else}
                        <span
                          class="text-[var(--lw-lyric-ink)]"
                          style:text-shadow={isActive && activeShadow !== 'none' ? activeShadow : undefined}
                        >{line.text}</span>
                      {/if}
                    </div>

                    <!-- Inline Romanisation (pronunciation directly under main lyric: italic, softer, synced word-by-word when active) -->
                    {#if featuresStore.showRomanized && line.romanized}
                      {@const romanWords = romanWordGroupsByLine[i]}
                      <div
                        dir="ltr"
                        class="lw-lyric-sub mt-0.5 font-normal italic tracking-[0.01em] text-[var(--lw-lyric-ink)] transition-opacity duration-200"
                        style:font-size={`${romFontSize.toFixed(1)}px`}
                        style:line-height={devPx(romFontSize * 1.28)}
                        style:opacity={isActive ? (romanWords?.length ? 0.86 : 0.76) : 0.72}
                      >
                        {#if isActive && romanWords?.length}
                          {#each romanWords as rw, ri (ri)}<span class="lyric-word"><KaraokeSyllable
                                syllable={rw}
                                posMs={syllableClockMs(posMs, rw.startMs, rw.endMs)}
                                isRtl={false}
                                animationStyle="apple_fluid"
                                animateMotion={false}
                                playing={playbackAdvancing}
                                activeShadow="none"
                              /></span>{#if ri < romanWords.length - 1}{' '}{/if}{/each}
                        {:else}
                          {line.romanized}
                        {/if}
                      </div>
                    {/if}

                    <!-- Inline Translation (meaning: upright, brighter, accent cue) -->
                    {#if featuresStore.showTranslation && line.translation}
                      <div
                        dir="ltr"
                        class="lw-lyric-sub {featuresStore.showRomanized && line.romanized ? 'mt-1.5' : 'mt-1'} font-medium transition-opacity duration-200 {isUnison
                          ? ''
                          : isDuetRight
                            ? 'border-r-2 border-[var(--lw-accent-ink)]/55 pr-2'
                            : 'border-l-2 border-[var(--lw-accent-ink)]/55 pl-2'}"
                        style:font-size={`${transFontSize.toFixed(1)}px`}
                        style:line-height={devPx(transFontSize * 1.3)}
                        style:color="color-mix(in srgb, var(--lw-accent-ink) 28%, var(--lw-lyric-ink))"
                        style:opacity={isActive ? 0.94 : 0.82}
                      >
                        {line.translation}
                      </div>
                    {/if}
                  </div>
                </button>
              </div>
            </div>
          {/each}
        </div>
      </div>

      <!-- 4. Floating Frosted `Return to current` Pill (`_ReturnToCurrentPill`) -->
      {#if !following && doc.synced && !untimed}
        <button
          type="button"
          onclick={resumeFollowing}
          class="lw-flyout-surface absolute right-4 bottom-4 z-30 flex cursor-pointer items-center gap-1.5 !rounded-[18px] px-3.5 py-2 text-[12px] font-semibold text-[var(--lw-text-primary)] shadow-[var(--lw-shadow-flyout)] transition hover:bg-[var(--lw-surface-overlay)]"
        >
          <WaveIcon name="down" size={12} class="text-[var(--lw-accent-ink)]" />
          <span>Return to current</span>
        </button>
      {/if}
    {/if}
  </div>
</div>

<!-- 1080×1080 PNG Lyrics Share Card Dialog -->
<LyricsShareCard
  open={shareLines !== null}
  lines={shareLines ?? []}
  onClose={() => (shareLines = null)}
/>

<style>
  .lw-karaoke-root {
    --lw-lyric-ink: var(--lw-text-primary);
  }
  .lw-karaoke-root.over-video .lw-lyric-main,
  .lw-karaoke-root.over-video .lw-lyric-sub {
    text-shadow: 0 1px 10px rgba(0, 0, 0, 0.72), 0 1px 2px rgba(0, 0, 0, 0.55);
  }
  .lw-karaoke-scroll {
    /* Stable compositor layer: see .lw-scroll in app.css (stops lines snapping apart). */
    will-change: scroll-position;
    /* The follow spring owns positioning while instrumental-break rows change height. */
    overflow-anchor: none;
    overscroll-behavior: contain;
    scrollbar-width: none;
    /* Eased edge fade (ease-in-out stops, not a linear ramp): lines melt away over the top 12%
       and bottom 22% instead of being cut by a visible band. */
    --lw-lyric-fade: linear-gradient(
      to bottom,
      transparent 0%,
      rgb(0 0 0 / 0.08) 2%,
      rgb(0 0 0 / 0.3) 5%,
      rgb(0 0 0 / 0.7) 8.5%,
      #000 12%,
      #000 78%,
      rgb(0 0 0 / 0.7) 84%,
      rgb(0 0 0 / 0.3) 90%,
      rgb(0 0 0 / 0.08) 96%,
      transparent 100%
    );
    -webkit-mask-image: var(--lw-lyric-fade);
    mask-image: var(--lw-lyric-fade);
  }
  .lw-karaoke-scroll::-webkit-scrollbar {
    display: none;
    width: 0;
    height: 0;
  }
  .lw-lyric-main {
    overflow-wrap: break-word;
  }
  .lw-lyric-main > span {
    transition: text-shadow 140ms ease-out;
  }
  .lyric-word {
    display: inline-block;
    max-width: 100%;
    line-height: inherit;
    vertical-align: baseline;
    white-space: nowrap;
  }
  .lyric-word.wrap-syllables {
    display: inline;
    white-space: normal;
  }
  .lyric-break-collapse {
    display: grid;
    grid-template-rows: 1fr;
  }
  .lyric-break {
    gap: 0.18em;
    line-height: 1.1;
    color: var(--lw-lyric-ink);
    opacity: 0;
    pointer-events: none;
    transform: translateY(-4px) scale(0.96);
    transform-origin: left center;
    transition:
      opacity var(--lw-motion-slow) var(--ease-native),
      transform var(--lw-motion-slow) var(--ease-native);
  }
  .lyric-break.break-active {
    opacity: 1;
    transform: none;
    transition-duration: var(--lw-motion-normal);
  }
  .break-note {
    /* Plain text note, never the colour emoji Windows substitutes for U+266A. */
    font-family: 'Segoe UI Symbol', 'Segoe UI', sans-serif;
    font-variant-emoji: text;
    margin-inline-end: 0.17em;
    font-weight: 700;
    text-shadow: 0 0 10px color-mix(in srgb, var(--lw-lyric-ink) 60%, transparent);
    animation: lyric-break-pulse 1400ms ease-in-out infinite;
    animation-play-state: paused;
  }
  .break-dot {
    width: 0.22em;
    height: 0.22em;
    flex: none;
    opacity: 0.72;
    transform: scale(0.94);
    transition: opacity var(--lw-motion-normal) ease, transform var(--lw-motion-normal) var(--ease-native);
  }
  .break-dot::before {
    display: block;
    width: 100%;
    height: 100%;
    border-radius: 50%;
    background: currentColor;
    content: '';
    animation: lyric-dot-pulse 1400ms ease-in-out infinite;
    animation-play-state: paused;
  }
  .break-dot + .break-dot::before {
    animation-delay: 120ms;
  }
  .break-dot + .break-dot + .break-dot::before {
    animation-delay: 240ms;
  }
  .break-playing .break-note,
  .break-playing .break-dot::before {
    animation-play-state: running;
  }
  .break-dot.lit {
    opacity: 1;
    transform: scale(1.1);
  }
  @keyframes lyric-break-pulse {
    0%, 100% { opacity: 0.8; }
    50% { opacity: 1; }
  }
  @keyframes lyric-dot-pulse {
    0%, 100% { opacity: 0.88; transform: scale(1); }
    50% { opacity: 1; transform: scale(1.13); }
  }
  .reduce-motion :is(.lyric-break, .break-dot, .lw-lyric-main > span) {
    transition: none;
  }
  .reduce-motion :is(.lyric-break, .break-dot) {
    transform: none;
  }
  .reduce-motion .break-note,
  .reduce-motion .break-dot::before {
    animation: none;
  }
  @media (hover: hover) and (pointer: fine) {
    [data-lw="lyrics-line"]:not([data-active="true"]) .lw-lyric-btn:not(:disabled):hover {
      background-color: var(--lw-wash-hover);
      opacity: 0.88 !important;
    }
  }
</style>

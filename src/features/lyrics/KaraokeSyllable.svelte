<script lang="ts">
  import type { LyricWord } from '$src/state/types';
  import { isJoinedScript } from './lyricAdapter';

  interface Props {
    syllable: LyricWord;
    posMs: number;
    isRtl?: boolean;
    animationStyle?: string;
    animateMotion?: boolean;
    suppressMotion?: boolean;
    playing?: boolean;
    speed?: number;
    activeShadow?: string;
  }

  let {
    syllable,
    posMs,
    isRtl = false,
    animationStyle = 'apple_fluid',
    animateMotion = true,
    suppressMotion = false,
    playing = true,
    speed = 1,
    activeShadow = 'none',
  }: Props = $props();

  let text = $derived(syllable.text.replace(/\s+$/, ''));
  let startMs = $derived(syllable.startMs);
  let durMs = $derived(Math.max(1, syllable.endMs - syllable.startMs));
  let endMs = $derived(startMs + durMs);

  let sylState = $derived<'idle' | 'singing' | 'sung'>(
    posMs >= endMs ? 'sung' : posMs >= startMs ? 'singing' : 'idle'
  );

  let progress = $derived(
    sylState === 'sung'
      ? 1
      : sylState === 'idle'
        ? 0
        : Math.max(0, Math.min(1, (posMs - startMs) / durMs))
  );

  let joined = $derived(isJoinedScript(text));
  let isReactorStyle = $derived(animationStyle === 'hyper_warp' || animationStyle === 'chaos_vortex');

  // Per-syllable live motion: Flutter `_KaraokeSyllablePainter` values 1:1. It moves only the lit
  // (sung) layer and the ghosts; the unsung base text stays put, so neighbouring words never shift.
  let motion = $derived.by(() => {
    if (
      !animateMotion ||
      suppressMotion ||
      sylState !== 'singing' ||
      progress <= 0 ||
      progress >= 1
    ) {
      return { transform: 'none', trailA: '', trailB: '', shiftX: 0, liftY: 0 };
    }
    const p = progress;
    const bounce = Math.sin(Math.PI * p);
    let liftY = 0;
    let shiftX = 0;
    let scaleX = 1;
    let scaleY = 1;
    let angleRad = 0;
    let skewXRad = 0;

    switch (animationStyle) {
      case 'karaoke_bounce':
        liftY = -2.8 * bounce;
        break;
      case 'apple_fluid':
        liftY = -1.2 * bounce;
        break;
      case 'kinetic_pop':
        liftY = -5.2 * bounce;
        scaleX = scaleY = 1 + 0.13 * bounce;
        break;
      case 'neon_cyber':
        liftY = -3.4 * bounce;
        skewXRad = -0.11 * bounce;
        scaleX = scaleY = 1 + 0.05 * bounce;
        break;
      case 'italic_wave':
        liftY = -3.8 * bounce;
        angleRad = -0.045 * Math.sin(2 * Math.PI * p);
        break;
      case 'glitch_snap':
        if (p < 0.65) {
          const step = Math.floor(p * 10) % 2 === 0 ? 1 : -1;
          const decay = 1 - p / 0.65;
          shiftX = step * 1.8 * decay;
          liftY = -2.8 * decay;
        }
        break;
      case 'elastic_tilt':
        liftY = -4.2 * bounce;
        scaleX = scaleY = 1 + 0.1 * bounce;
        angleRad = 0.032 * Math.sin(2 * Math.PI * p);
        break;
      case 'hyper_warp': {
        const surge = bounce * Math.exp(-1.1 * p);
        liftY = -5.5 * bounce;
        shiftX = 2.5 * Math.sin(2 * Math.PI * p) * (1 - p);
        scaleX = 1 + 0.11 * surge;
        scaleY = 1 + 0.09 * surge;
        skewXRad = -0.17 * Math.sin(2 * Math.PI * p);
        angleRad = 0.045 * Math.sin(3 * Math.PI * p);
        break;
      }
      case 'chaos_vortex': {
        const decay = 1 - p * 0.25;
        liftY = -6.5 * bounce - 2.0 * Math.sin(3 * Math.PI * p) * (1 - p);
        shiftX = 3.0 * Math.cos(3 * Math.PI * p) * (1 - p);
        scaleX = 1 + 0.12 * bounce;
        scaleY = 1 + 0.14 * Math.abs(Math.sin(2 * Math.PI * p));
        angleRad = 0.085 * Math.sin(2.5 * Math.PI * p) * decay;
        skewXRad = 0.14 * Math.cos(2 * Math.PI * p);
        break;
      }
    }

    const buildTransform = (dx = 0, dy = 0, extraAngle = 0, extraScale = 1) => {
      const parts: string[] = [];
      const tx = shiftX + dx;
      const ty = liftY + dy;
      if (Math.abs(tx) > 0.01 || Math.abs(ty) > 0.01) {
        parts.push(`translate3d(${tx.toFixed(2)}px, ${ty.toFixed(2)}px, 0)`);
      }
      const rot = angleRad + extraAngle;
      if (Math.abs(rot) > 0.001) {
        parts.push(`rotate(${rot.toFixed(4)}rad)`);
      }
      if (Math.abs(skewXRad) > 0.001) {
        parts.push(`skewX(${skewXRad.toFixed(4)}rad)`);
      }
      const sx = scaleX * extraScale;
      const sy = scaleY * extraScale;
      if (Math.abs(sx - 1) > 0.001 || Math.abs(sy - 1) > 0.001) {
        parts.push(`scale3d(${sx.toFixed(3)}, ${sy.toFixed(3)}, 1)`);
      }
      return parts.length ? parts.join(' ') : 'none';
    };

    let trailA = '';
    let trailB = '';
    if (animationStyle === 'hyper_warp') {
      const trail = 1 - p;
      trailB = buildTransform(-4.5 * trail, 1.8 * trail, 0, 1.02);
      trailA = buildTransform(3.5 * trail, -1.2 * trail, 0, 1.0);
    } else if (animationStyle === 'chaos_vortex') {
      const orbitR = 5.0 * Math.sin(Math.PI * p);
      const spin = p * 4.0 * Math.PI;
      trailA = buildTransform(Math.cos(spin) * orbitR, Math.sin(spin) * orbitR, 0.04 * Math.sin(spin), 0.99);
      const spinB = spin + Math.PI;
      trailB = buildTransform(Math.cos(spinB) * orbitR, Math.sin(spinB) * orbitR, 0.04 * Math.sin(spinB), 0.99);
    }

    return { transform: buildTransform(), trailA, trailB, shiftX, liftY };
  });

  // Complementary feathered masks so sung & unsung portions never double-composite or ghost.
  // Both singing layers use 40px padding (-inset-10 p-10) so large glows (up to 24px blur),
  // italic overhangs, and syllable transforms are never clipped to the layout box.
  const MASK_PAD_PX = 40;
  let masks = $derived.by(() => {
    if (sylState !== 'singing') {
      return null;
    }
    const p = Math.max(0, Math.min(1, progress));
    const isItalic = animationStyle === 'italic_wave' || animationStyle === 'chaos_vortex';
    const overhangPx = isItalic ? 8 : 2;
    const featherPx = 18;
    const dir = isItalic ? (isRtl ? '258deg' : '102deg') : isRtl ? 'to left' : 'to right';
    const spanExpr = `100% - ${MASK_PAD_PX * 2 - overhangPx}px`;
    const posAt = (t: number) =>
      `calc(${p.toFixed(4)} * (${spanExpr}) + ${(MASK_PAD_PX + featherPx * (t - 1 + p)).toFixed(2)}px)`;
    return {
      wipe: `linear-gradient(${dir}, #000 ${posAt(0)}, rgba(0,0,0,0.85) ${posAt(0.25)}, rgba(0,0,0,0.5) ${posAt(0.5)}, rgba(0,0,0,0.15) ${posAt(0.75)}, transparent ${posAt(1)})`,
      idle: `linear-gradient(${dir}, transparent ${posAt(0)}, rgba(0,0,0,0.15) ${posAt(0.25)}, rgba(0,0,0,0.5) ${posAt(0.5)}, rgba(0,0,0,0.85) ${posAt(0.75)}, #000 ${posAt(1)})`,
      wipeOpacity: Math.min(1, p * 8),
    };
  });

  let sylEl = $state<HTMLSpanElement | null>(null);
  let wipeEl = $state<HTMLSpanElement | null>(null);
  let vfxCanvas = $state<HTMLCanvasElement | null>(null);
  let usesWaapi = $derived(
    !isReactorStyle &&
      sylState === 'singing' &&
      typeof Element !== 'undefined' &&
      typeof Element.prototype.animate === 'function'
  );

  function waapiMotionKeyframes(style: string): Keyframe[] | null {
    if (!animateMotion || suppressMotion) return null;
    switch (style) {
      case 'apple_fluid':
        return [
          { transform: 'translate3d(0, 0, 0)' },
          { transform: 'translate3d(0, -1.2px, 0)', offset: 0.5 },
          { transform: 'translate3d(0, 0, 0)' },
        ];
      case 'karaoke_bounce':
        return [
          { transform: 'translate3d(0, 0, 0)' },
          { transform: 'translate3d(0, -2.8px, 0)', offset: 0.5 },
          { transform: 'translate3d(0, 0, 0)' },
        ];
      case 'kinetic_pop':
        return [
          { transform: 'translate3d(0, 0, 0) scale3d(1, 1, 1)' },
          { transform: 'translate3d(0, -5.2px, 0) scale3d(1.13, 1.13, 1)', offset: 0.5 },
          { transform: 'translate3d(0, 0, 0) scale3d(1, 1, 1)' },
        ];
      case 'neon_cyber':
        return [
          { transform: 'translate3d(0, 0, 0) skewX(0rad) scale3d(1, 1, 1)' },
          { transform: 'translate3d(0, -3.4px, 0) skewX(-0.11rad) scale3d(1.05, 1.05, 1)', offset: 0.5 },
          { transform: 'translate3d(0, 0, 0) skewX(0rad) scale3d(1, 1, 1)' },
        ];
      case 'italic_wave':
        return [
          { transform: 'translate3d(0, 0, 0) rotate(0rad)' },
          { transform: 'translate3d(0, -2.69px, 0) rotate(-0.045rad)', offset: 0.25 },
          { transform: 'translate3d(0, -3.8px, 0) rotate(0rad)', offset: 0.5 },
          { transform: 'translate3d(0, -2.69px, 0) rotate(0.045rad)', offset: 0.75 },
          { transform: 'translate3d(0, 0, 0) rotate(0rad)' },
        ];
      case 'glitch_snap':
        return [
          { transform: 'translate3d(1.8px, -2.8px, 0)' },
          { transform: 'translate3d(-1.4px, -2.0px, 0)', offset: 0.25 },
          { transform: 'translate3d(1.0px, -1.1px, 0)', offset: 0.5 },
          { transform: 'translate3d(0, 0, 0)', offset: 0.65 },
          { transform: 'translate3d(0, 0, 0)' },
        ];
      case 'elastic_tilt':
        return [
          { transform: 'translate3d(0, 0, 0) scale3d(1, 1, 1) rotate(0rad)' },
          { transform: 'translate3d(0, -2.97px, 0) scale3d(1.07, 1.07, 1) rotate(0.032rad)', offset: 0.25 },
          { transform: 'translate3d(0, -4.2px, 0) scale3d(1.1, 1.1, 1) rotate(0rad)', offset: 0.5 },
          { transform: 'translate3d(0, -2.97px, 0) scale3d(1.07, 1.07, 1) rotate(-0.032rad)', offset: 0.75 },
          { transform: 'translate3d(0, 0, 0) scale3d(1, 1, 1) rotate(0rad)' },
        ];
      default:
        return null;
    }
  }

  let wipeAnim: Animation | null = null;
  let motionAnim: Animation | null = null;

  $effect(() => {
    const el = wipeEl;
    const activeWaapi = usesWaapi;
    const duration = durMs;
    const rtl = isRtl;
    const style = animationStyle;
    const runMotion = animateMotion && !suppressMotion;
    void runMotion;

    wipeAnim?.cancel();
    motionAnim?.cancel();
    wipeAnim = null;
    motionAnim = null;

    if (!el || !activeWaapi) return;

    const startClip = rtl
      ? `inset(0px 0px 0px calc(100% - ${MASK_PAD_PX}px))`
      : `inset(0px calc(100% - ${MASK_PAD_PX}px) 0px 0px)`;
    const endClip = 'inset(0px 0px 0px 0px)';

    wipeAnim = el.animate(
      [
        { clipPath: startClip, opacity: 0.45 },
        { clipPath: startClip, opacity: 1, offset: 0.12 },
        { clipPath: endClip, opacity: 1 },
      ],
      { duration, fill: 'forwards', easing: 'linear' }
    );
    const motionKf = waapiMotionKeyframes(style);
    if (motionKf) {
      motionAnim = el.animate(motionKf, { duration, fill: 'forwards', easing: 'linear' });
    }
    return () => {
      wipeAnim?.cancel();
      motionAnim?.cancel();
      wipeAnim = null;
      motionAnim = null;
    };
  });

  $effect(() => {
    const anim = wipeAnim;
    const mAnim = motionAnim;
    if (!anim) return;
    const elapsed = Math.max(0, Math.min(durMs, posMs - startMs));
    const rate = speed > 0 ? speed : 1;
    anim.playbackRate = rate;
    if (Math.abs(Number(anim.currentTime ?? 0) - elapsed) > 45 || !playing) {
      anim.currentTime = elapsed;
    }
    if (playing) anim.play();
    else anim.pause();
    if (mAnim) {
      mAnim.playbackRate = rate;
      if (Math.abs(Number(mAnim.currentTime ?? 0) - elapsed) > 45 || !playing) {
        mAnim.currentTime = elapsed;
      }
      if (playing) mAnim.play();
      else mAnim.pause();
    }
  });
  let usesVfx = $derived(
    animateMotion &&
      !suppressMotion &&
      playing &&
      sylState === 'singing' &&
      (animationStyle === 'hyper_warp' || animationStyle === 'chaos_vortex')
  );
  let vfxBox = $derived.by(() => {
    if (!usesVfx) return { w: 0, h: 0, baseRadius: 0 };
    const rw = sylEl?.offsetWidth ?? 56;
    const rh = sylEl?.offsetHeight ?? 48;
    const baseRadius = Math.max(18, Math.min(rw, rh) * 0.55);
    const pad = Math.ceil(baseRadius * 1.45);
    return {
      w: Math.max(96, Math.ceil(rw + pad * 2)),
      h: Math.max(84, Math.ceil(rh + pad * 2)),
      baseRadius,
    };
  });

  $effect(() => {
    if (!usesVfx || !vfxCanvas || (typeof document !== 'undefined' && document.hidden)) return;
    const p = progress;
    const { w, h, baseRadius } = vfxBox;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const targetW = Math.round(w * dpr);
    const targetH = Math.round(h * dpr);
    if (vfxCanvas.width !== targetW || vfxCanvas.height !== targetH) {
      vfxCanvas.width = targetW;
      vfxCanvas.height = targetH;
    }
    const ctx = vfxCanvas.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const cx = w * 0.5;
    const cy = h * 0.5;

    if (animationStyle === 'hyper_warp') {
      const fadeOut = Math.max(0, Math.min(1, 1 - p));
      const ringRadius = baseRadius * (0.35 + 0.85 * p);

      ctx.beginPath();
      ctx.arc(cx, cy, ringRadius, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(0, 245, 255, ${(0.55 * fadeOut).toFixed(3)})`;
      ctx.lineWidth = Math.max(0.5, Math.min(2.5, 2.2 * fadeOut));
      ctx.stroke();

      ctx.beginPath();
      ctx.arc(cx, cy, ringRadius * 0.72, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(184, 41, 255, ${(0.42 * fadeOut).toFixed(3)})`;
      ctx.lineWidth = Math.max(0.5, Math.min(2.0, 1.5 * fadeOut));
      ctx.stroke();

      ctx.strokeStyle = `rgba(0, 245, 255, ${(0.65 * fadeOut).toFixed(3)})`;
      ctx.lineWidth = Math.max(0.5, 1.5 * fadeOut);
      ctx.lineCap = 'round';
      for (let k = 0; k < 8; k++) {
        const theta = (k / 8) * Math.PI * 2 + p * 1.2;
        const r0 = baseRadius * (0.5 + 0.45 * p);
        const r1 = r0 + 10 * (0.4 + p);
        ctx.beginPath();
        ctx.moveTo(cx + Math.cos(theta) * r0, cy + Math.sin(theta) * r0);
        ctx.lineTo(cx + Math.cos(theta) * r1, cy + Math.sin(theta) * r1);
        ctx.stroke();
      }
    } else if (animationStyle === 'chaos_vortex') {
      const fadeOut = Math.max(0, Math.min(1, 1 - p * 0.85));
      ctx.beginPath();
      ctx.arc(cx, cy, baseRadius * (0.4 + 0.8 * p), 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(255, 30, 110, ${(0.55 * fadeOut).toFixed(3)})`;
      ctx.lineWidth = Math.max(0.5, 1.8 * fadeOut);
      ctx.stroke();

      for (let k = 0; k < 8; k++) {
        const theta = (k / 8) * Math.PI * 2 + p * 3.5;
        const dist = baseRadius * (0.45 + 0.85 * p);
        const sx = cx + Math.cos(theta) * dist;
        const sy = cy + Math.sin(theta) * dist;
        ctx.save();
        ctx.translate(sx, sy);
        ctx.rotate(theta + p * 6.0);
        ctx.fillStyle =
          k % 2 === 0
            ? `rgba(255, 30, 110, ${(0.78 * fadeOut).toFixed(3)})`
            : `rgba(255, 208, 0, ${(0.78 * fadeOut).toFixed(3)})`;
        ctx.fillRect(-2.5, -1.5, 5, 3);
        ctx.restore();
      }
    }
  });
</script>

{#if text}
  <span
    bind:this={sylEl}
    data-singing={sylState === 'singing' ? '' : undefined}
    class="lw-syl relative inline-block select-none"
  ><span
      class="inline-block text-[var(--lw-lyric-ink)]"
      style:opacity={sylState === 'singing' && (usesWaapi || masks) ? (usesWaapi ? 0.38 : 0) : sylState === 'sung' ? 1 : 0.38}
      style:text-shadow={sylState === 'sung' ? activeShadow : 'none'}
    >{text}</span>{#if sylState === 'singing' && usesWaapi}<span
      bind:this={wipeEl}
      aria-hidden="true"
      class="pointer-events-none absolute -inset-10 z-2 inline-block p-10 whitespace-pre text-[var(--lw-lyric-ink)]"
      style:transform-origin="center center"
      style:text-shadow={activeShadow}
    >{text}</span>{:else if sylState === 'singing' && masks}<span
        aria-hidden="true"
        class="pointer-events-none absolute -inset-10 z-0 inline-block p-10 whitespace-pre text-[var(--lw-lyric-ink)]"
        style:opacity={0.38}
        style:-webkit-mask-image={masks.idle}
        style:mask-image={masks.idle}
      >{text}</span>{#if usesVfx}<canvas
        bind:this={vfxCanvas}
        aria-hidden="true"
        class="pointer-events-none absolute top-1/2 left-1/2 z-0"
        style:width={`${vfxBox.w}px`}
        style:height={`${vfxBox.h}px`}
        style:transform={`translate3d(calc(-50% + ${motion.shiftX.toFixed(2)}px), calc(-50% + ${motion.liftY.toFixed(2)}px), 0)`}
      ></canvas>{/if}{#if animationStyle === 'hyper_warp' && motion.trailA}<span
        aria-hidden="true"
        class="pointer-events-none absolute inset-0 z-1 inline-block whitespace-pre"
        style:color="rgba(184, 41, 255, 0.72)"
        style:transform={motion.trailB}
        style:transform-origin="center center"
      >{text}</span><span
        aria-hidden="true"
        class="pointer-events-none absolute inset-0 z-1 inline-block whitespace-pre"
        style:color="rgba(0, 245, 255, 0.72)"
        style:transform={motion.trailA}
        style:transform-origin="center center"
      >{text}</span>{:else if animationStyle === 'chaos_vortex' && motion.trailA}<span
        aria-hidden="true"
        class="pointer-events-none absolute inset-0 z-1 inline-block whitespace-pre"
        style:color="rgba(255, 30, 110, 0.75)"
        style:transform={motion.trailA}
        style:transform-origin="center center"
      >{text}</span><span
        aria-hidden="true"
        class="pointer-events-none absolute inset-0 z-1 inline-block whitespace-pre"
        style:color="rgba(255, 208, 0, 0.75)"
        style:transform={motion.trailB}
        style:transform-origin="center center"
      >{text}</span>{/if}<span
      aria-hidden="true"
      class="pointer-events-none absolute -inset-10 z-2 inline-block p-10 whitespace-pre text-[var(--lw-lyric-ink)]"
      style:opacity={masks.wipeOpacity}
      style:transform={motion.transform !== 'none' ? motion.transform : undefined}
      style:transform-origin="center center"
      style:text-shadow={activeShadow}
      style:-webkit-mask-image={masks.wipe}
      style:mask-image={masks.wipe}
    >{text}</span>{/if}</span>
{/if}

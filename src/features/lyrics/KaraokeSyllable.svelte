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
    activeShadow?: string;
  }

  let {
    syllable,
    posMs,
    isRtl = false,
    animationStyle = 'apple_fluid',
    animateMotion = true,
    suppressMotion = false,
    activeShadow = 'none',
  }: Props = $props();

  let text = $derived(syllable.text.replace(/\s+$/, ''));
  let startMs = $derived(syllable.startMs);
  let durMs = $derived(Math.max(1, syllable.endMs - syllable.startMs));
  let endMs = $derived(startMs + durMs);

  let sylState = $derived<'idle' | 'singing' | 'sung'>(
    posMs >= endMs ? 'sung' : posMs > startMs ? 'singing' : 'idle'
  );

  let progress = $derived(
    sylState === 'sung'
      ? 1
      : sylState === 'idle'
        ? 0
        : Math.max(0, Math.min(1, (posMs - startMs) / durMs))
  );

  let joined = $derived(isJoinedScript(text));

  // Per-syllable live motion (damped on short syllables so rapid cues never twitch)
  let motion = $derived.by(() => {
    if (
      !animateMotion ||
      suppressMotion ||
      sylState !== 'singing' ||
      progress <= 0 ||
      progress >= 1
    ) {
      return { transform: 'none', trailA: '', trailB: '' };
    }
    const p = progress;
    const amp = Math.min(1, Math.max(0.25, durMs / 260));
    const bounce = Math.sin(Math.PI * p) * amp;
    let liftY = 0;
    let shiftX = 0;
    let scaleX = 1;
    let scaleY = 1;
    let angleRad = 0;
    let skewXRad = 0;

    switch (animationStyle) {
      case 'karaoke_bounce':
        liftY = -2.4 * bounce;
        break;
      case 'apple_fluid':
        liftY = -1.2 * bounce;
        break;
      case 'kinetic_pop':
        liftY = -4.2 * bounce;
        scaleX = scaleY = 1 + 0.09 * bounce;
        break;
      case 'neon_cyber':
        liftY = -2.8 * bounce;
        skewXRad = -0.09 * bounce;
        scaleX = scaleY = 1 + 0.04 * bounce;
        break;
      case 'italic_wave':
        liftY = -3.0 * bounce;
        angleRad = -0.035 * Math.sin(2 * Math.PI * p) * amp;
        break;
      case 'glitch_snap':
        if (p < 0.65) {
          const step = Math.floor(p * 8) % 2 === 0 ? 1 : -1;
          const decay = (1 - p / 0.65) * amp;
          shiftX = step * 1.4 * decay;
          liftY = -2.2 * decay;
        }
        break;
      case 'elastic_tilt':
        liftY = -3.4 * bounce;
        scaleX = scaleY = 1 + 0.08 * bounce;
        angleRad = 0.028 * Math.sin(2 * Math.PI * p) * amp;
        break;
      case 'hyper_warp': {
        const surge = bounce * Math.exp(-1.1 * p);
        liftY = -4.5 * bounce;
        shiftX = 2.0 * Math.sin(2 * Math.PI * p) * (1 - p) * amp;
        scaleX = 1 + 0.09 * surge;
        scaleY = 1 + 0.07 * surge;
        skewXRad = -0.13 * Math.sin(2 * Math.PI * p) * amp;
        angleRad = 0.036 * Math.sin(3 * Math.PI * p) * amp;
        break;
      }
      case 'chaos_vortex': {
        const decay = (1 - p * 0.25) * amp;
        liftY = -5.0 * bounce - 1.5 * Math.sin(3 * Math.PI * p) * (1 - p) * amp;
        shiftX = 2.2 * Math.cos(3 * Math.PI * p) * (1 - p) * amp;
        scaleX = 1 + 0.09 * bounce;
        scaleY = 1 + 0.1 * Math.abs(Math.sin(2 * Math.PI * p)) * amp;
        angleRad = 0.065 * Math.sin(2.5 * Math.PI * p) * decay;
        skewXRad = 0.11 * Math.cos(2 * Math.PI * p) * amp;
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
      const trail = (1 - p) * amp;
      trailB = buildTransform(-3.6 * trail, 1.4 * trail, 0, 1.015);
      trailA = buildTransform(2.8 * trail, -1.0 * trail, 0, 1.0);
    } else if (animationStyle === 'chaos_vortex') {
      const orbitR = 4.0 * Math.sin(Math.PI * p) * amp;
      const spin = p * 4.0 * Math.PI;
      trailA = buildTransform(
        Math.cos(spin) * orbitR,
        Math.sin(spin) * orbitR,
        0.03 * Math.sin(spin),
        0.99
      );
      const spinB = spin + Math.PI;
      trailB = buildTransform(
        Math.cos(spinB) * orbitR,
        Math.sin(spinB) * orbitR,
        0.03 * Math.sin(spinB),
        0.99
      );
    }

    return { transform: buildTransform(), trailA, trailB };
  });

  // Complementary 3-band feathered masks so sung & unsung portions never double-composite or ghost
  let masks = $derived.by(() => {
    if (sylState !== 'singing') {
      return { wipe: 'none', idle: 'none' };
    }
    const frontPct = Math.max(0, Math.min(100, progress * 100));
    const featherPct = Math.min(12, frontPct * 0.85, (100 - frontPct) * 0.85);
    const innerPct = Math.max(0, frontPct - featherPct);
    const mid1 = innerPct + featherPct * 0.33;
    const mid2 = innerPct + featherPct * 0.66;
    const dir = isRtl ? 'to left' : 'to right';
    return {
      wipe: `linear-gradient(${dir}, #000 0%, #000 ${innerPct.toFixed(1)}%, rgba(0,0,0,0.68) ${mid1.toFixed(1)}%, rgba(0,0,0,0.32) ${mid2.toFixed(1)}%, transparent ${frontPct.toFixed(1)}%, transparent 100%)`,
      idle: `linear-gradient(${dir}, transparent 0%, transparent ${innerPct.toFixed(1)}%, rgba(0,0,0,0.32) ${mid1.toFixed(1)}%, rgba(0,0,0,0.68) ${mid2.toFixed(1)}%, #000 ${frontPct.toFixed(1)}%, #000 100%)`,
    };
  });

  let vfxCanvas = $state<HTMLCanvasElement | null>(null);
  let usesVfx = $derived(
    animateMotion &&
      !suppressMotion &&
      sylState === 'singing' &&
      (animationStyle === 'hyper_warp' || animationStyle === 'chaos_vortex')
  );

  $effect(() => {
    if (!usesVfx || !vfxCanvas) return;
    const p = progress;
    const ctx = vfxCanvas.getContext('2d');
    if (!ctx) return;
    const w = vfxCanvas.width;
    const h = vfxCanvas.height;
    ctx.clearRect(0, 0, w, h);

    const cx = w * 0.5;
    const cy = h * 0.5;
    const baseRadius = Math.min(w, h) * 0.28;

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
    data-singing={sylState === 'singing' ? '' : undefined}
    class="lw-syl relative inline-block select-none"
    style:transform={motion.transform}
    style:transform-origin="center center"
  ><span
      class="inline-block text-[var(--lw-lyric-ink)]"
      style:opacity={sylState === 'sung' ? 1 : 0.38}
      style:text-shadow={sylState === 'sung' && !joined ? activeShadow : 'none'}
      style:-webkit-mask-image={masks.idle}
      style:mask-image={masks.idle}
    >{text}</span>{#if usesVfx}<canvas
        bind:this={vfxCanvas}
        width={120}
        height={84}
        aria-hidden="true"
        class="pointer-events-none absolute top-1/2 left-1/2 z-0 h-[84px] w-[120px] -translate-x-1/2 -translate-y-1/2"
      ></canvas>{/if}{#if sylState === 'singing' && animationStyle === 'hyper_warp' && motion.trailA}<span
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
      >{text}</span>{:else if sylState === 'singing' && animationStyle === 'chaos_vortex' && motion.trailA}<span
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
      class="pointer-events-none absolute inset-0 z-2 inline-block whitespace-pre text-[var(--lw-lyric-ink)]"
      style:opacity={sylState === 'singing' ? 1 : 0}
      style:text-shadow={joined ? 'none' : activeShadow}
      style:-webkit-mask-image={masks.wipe}
      style:mask-image={masks.wipe}
    >{text}</span></span>
{/if}

<style>
  .lw-syl {
    backface-visibility: hidden;
  }
</style>

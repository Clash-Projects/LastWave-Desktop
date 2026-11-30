<script lang="ts">
  import { onMount } from 'svelte';
  import { windowState } from '$src/app/window.svelte';
  import { isTauriRuntime } from '$src/lib/ipc';
  import { EQ_FREQUENCIES, EQ_PRESETS, featuresStore } from '$src/state/features.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Switch from '$src/ui/components/Switch.svelte';
  import WaveSlider from '$src/ui/components/WaveSlider.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import WaveHaze from '$src/ui/theme/WaveHaze.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    embedded?: boolean;
  }

  let { embedded = false }: Props = $props();

  const presetNames = Object.keys(EQ_PRESETS);

  onMount(() => {
    if (!isTauriRuntime()) return;
    void featuresStore.refreshEqState();
  });

  function fmtFreq(hz: number): string {
    return hz >= 1000 ? `${hz / 1000}k` : String(hz);
  }

  const MAX_DB = 8;

  let isProcessing = $derived(featuresStore.eqEnabled);

  let statusSubtitle = $derived(
    isProcessing ? featuresStore.eqPreset : 'Off · audio passes through unchanged'
  );

  function fmtDb(db: number): string {
    return `${db > 0 ? '+' : ''}${db.toFixed(1)}`;
  }

  // Response curve in a 330x96 box; gain +-MAX_DB spans 80% of the height.
  const CURVE_W = 330;
  const CURVE_H = 96;
  const dbToY = (db: number) =>
    CURVE_H / 2 - (Math.max(-MAX_DB, Math.min(MAX_DB, db)) / MAX_DB) * CURVE_H * 0.4;

  let curveGeometry = $derived.by(() => {
    const gains = featuresStore.eqBands;
    const n = gains.length;
    if (n < 2) return { line: '', fill: '' };
    const pts = gains.map((g, i) => ({ x: (i / (n - 1)) * CURVE_W, y: dbToY(g) }));
    let line = `M ${pts[0].x.toFixed(1)} ${pts[0].y.toFixed(1)}`;
    for (let i = 0; i < pts.length - 1; i++) {
      const p0 = pts[i];
      const p1 = pts[i + 1];
      const cx = (p0.x + p1.x) / 2;
      line += ` C ${cx.toFixed(1)} ${p0.y.toFixed(1)}, ${cx.toFixed(1)} ${p1.y.toFixed(1)}, ${p1.x.toFixed(1)} ${p1.y.toFixed(1)}`;
    }
    const zeroY = CURVE_H / 2;
    return { line, fill: `${line} L ${CURVE_W} ${zeroY} L 0 ${zeroY} Z` };
  });
</script>

<WaveHaze
  level={embedded ? 'l1' : 'l2'}
  enableBlur={!embedded}
  panel={!embedded}
  dataLw="equalizer-panel"
  class={embedded
    ? 'flex w-full flex-col rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)]'
    : 'flex h-full w-[min(390px,100vw)] shrink-0 flex-col border-l border-[var(--lw-divider)] bg-[var(--lw-panel-translucent)] shadow-[var(--lw-shadow-panel)]'}
>
  <!-- Header -->
  <div class="flex h-[52px] shrink-0 items-center gap-2.5 border-b border-[var(--lw-divider)] px-4">
    <WaveIcon
      name="eq"
      size={18}
      class={isProcessing ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'}
    />
    <div class="min-w-0 flex-1">
      <h2 class="truncate text-[13.5px] font-semibold text-[var(--lw-text-primary)]">Equalizer</h2>
      <p class="truncate text-[11px] text-[var(--lw-text-secondary)]">{statusSubtitle}</p>
    </div>

    <Switch
      checked={featuresStore.eqEnabled}
      onchange={(v) => featuresStore.setEqEnabled(v)}
      label="Enable Equalizer"
    />

    {#if !embedded}
      <button
        type="button"
        use:waveTooltip={'Close panel'}
        onclick={() => windowState.closeRightPanel()}
        aria-label="Close equalizer"
        class="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
      >
        <WaveIcon name="close" size={12} />
      </button>
    {/if}
  </div>

  <!-- Body -->
  <div use:waveSmoothScroll class="lw-scroll flex-1 space-y-4 px-4 py-4">
    <!-- Response curve -->
    <div
      class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3 py-2.5 transition-opacity {isProcessing
        ? ''
        : 'opacity-55'}"
    >
      <svg
        viewBox="0 0 {CURVE_W} {CURVE_H}"
        preserveAspectRatio="none"
        class="h-[96px] w-full overflow-visible"
        role="img"
        aria-label="Equalizer response curve"
      >
        <defs>
          <linearGradient id="lw-eq-curve-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="var(--lw-accent-ink)" stop-opacity="0.22" />
            <stop offset="50%" stop-color="var(--lw-accent-ink)" stop-opacity="0.04" />
            <stop offset="100%" stop-color="var(--lw-accent-ink)" stop-opacity="0.22" />
          </linearGradient>
        </defs>
        {#each [MAX_DB / 2, -MAX_DB / 2] as db (db)}
          <line
            x1="0"
            x2={CURVE_W}
            y1={dbToY(db)}
            y2={dbToY(db)}
            stroke="var(--lw-divider)"
            stroke-dasharray="2 4"
            vector-effect="non-scaling-stroke"
          />
        {/each}
        <line
          x1="0"
          x2={CURVE_W}
          y1={CURVE_H / 2}
          y2={CURVE_H / 2}
          stroke="var(--lw-outline)"
          vector-effect="non-scaling-stroke"
        />
        {#if curveGeometry.line}
          <path d={curveGeometry.fill} fill="url(#lw-eq-curve-grad)" />
          <path
            d={curveGeometry.line}
            fill="none"
            stroke="var(--lw-accent-ink)"
            stroke-width="2"
            stroke-linecap="round"
            vector-effect="non-scaling-stroke"
          />
        {/if}
      </svg>
    </div>

    <!-- Presets -->
    <section>
      <div class="mb-2 text-[11px] font-semibold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">
        Presets
      </div>
      <div class="flex flex-wrap gap-1.5">
        {#each presetNames as name (name)}
          <Buttons
            variant="chip"
            size="sm"
            active={isProcessing && featuresStore.eqPreset.toLowerCase() === name.toLowerCase()}
            class="!h-7 !px-2.5 !text-[11.5px]"
            onclick={() => featuresStore.applyEqPreset(name)}
          >
            {name}
          </Buttons>
        {/each}
      </div>
    </section>

    <!-- Bands -->
    <section>
      <div class="mb-2 flex items-center justify-between">
        <span class="text-[11px] font-semibold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">
          Bands
        </span>
        <button
          type="button"
          onclick={() => featuresStore.resetEq()}
          class="flex cursor-pointer items-center gap-1 rounded-[6px] px-1.5 py-0.5 text-[11.5px] font-medium text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
        >
          <WaveIcon name="refresh" size={11} />
          Reset to flat
        </button>
      </div>

      <div
        class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-2 py-3 transition-opacity {isProcessing
          ? ''
          : 'opacity-55'}"
      >
        <div class="grid grid-cols-[20px_repeat(15,minmax(0,1fr))]">
          <!-- dB scale, aligned with the 140px faders -->
          <div class="flex flex-col" aria-hidden="true">
            <div class="h-5"></div>
            <div class="relative h-[140px] text-[9px] text-[var(--lw-text-tertiary)] tabular-nums">
              <span class="absolute top-0 left-0 -translate-y-1/2">+{MAX_DB}</span>
              <span class="absolute top-1/2 left-0 -translate-y-1/2">0</span>
              <span class="absolute bottom-0 left-0 translate-y-1/2">&minus;{MAX_DB}</span>
            </div>
          </div>

          {#each EQ_FREQUENCIES as hz, idx (hz)}
            {@const val = featuresStore.eqBands[idx] ?? 0}
            <div class="flex min-w-0 flex-col items-center">
              <span
                class="flex h-5 items-start text-[9.5px] font-semibold tabular-nums {val === 0
                  ? 'text-[var(--lw-text-tertiary)]'
                  : 'text-[var(--lw-text-primary)]'}"
              >
                {val === 0 ? '0' : fmtDb(val)}
              </span>

              <div
                class="flex h-[140px] w-full justify-center"
                role="presentation"
                ondblclick={() => featuresStore.setEqBand(idx, 0)}
              >
                <WaveSlider
                  orientation="vertical"
                  height={140}
                  min={-MAX_DB}
                  max={MAX_DB}
                  step={0.5}
                  label={`${fmtFreq(hz)}Hz gain`}
                  valuetext={`${fmtDb(val)} dB`}
                  value={val}
                  oninput={(v) => featuresStore.setEqBand(idx, v)}
                />
              </div>

              <span class="mt-2 text-[9.5px] font-medium text-[var(--lw-text-secondary)] tabular-nums">
                {fmtFreq(hz)}
              </span>
            </div>
          {/each}
        </div>
        <p class="mt-3 text-center text-[10.5px] text-[var(--lw-text-tertiary)]">
          Hz &middot; double-click a band to reset it
        </p>
      </div>
    </section>
  </div>
</WaveHaze>

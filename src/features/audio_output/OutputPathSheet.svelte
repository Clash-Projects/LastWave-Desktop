<script lang="ts">
  import { onMount } from 'svelte';
  import Switch from '$src/ui/components/Switch.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';
  import { windowState } from '$src/app/window.svelte';
  import {
    computeSignalMetrics,
    describeOutputPath,
    formatDriverMode,
    formatGainDb,
    getPlatformAudioCopy,
    isLosslessTrackSource,
  } from '$src/features/audio_output/platformAudio';
  import { featuresStore } from '$src/state/features.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import WaveHaze from '$src/ui/theme/WaveHaze.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  onMount(() => {
    void featuresStore.refreshAudioOutput();
  });

  type NodeTone = 'clean' | 'modified' | 'warn';
  interface SignalPathStep {
    id: string;
    label: string;
    value: string;
    detail?: string;
    badge?: string;
    flags?: string[];
    tone: NodeTone;
  }

  function formatPcm(hz?: number, bits?: number): string {
    if (!hz || hz <= 0) return '—';
    const khz = (hz / 1000).toFixed(hz % 1000 === 0 ? 0 : 1);
    return bits && bits > 0 ? `${khz} kHz / ${bits}-bit` : `${khz} kHz`;
  }

  let track = $derived(playerStore.currentTrack);
  let device = $derived(featuresStore.selectedDevice);
  let audioCopy = $derived(getPlatformAudioCopy(settingsStore.platform));
  let path = $derived(featuresStore.outputPath);
  let volRatio = $derived(playerStore.muted ? 0 : playerStore.volume);
  let volPct = $derived(Math.round(volRatio * 100));

  // Keep output path diagnostics in sync as playback or DSP toggles change while open.
  $effect(() => {
    void track?.id;
    void featuresStore.eqEnabled;
    void featuresStore.clarity;
    void settingsStore.loudnessMode;
    void settingsStore.crossfadeEnabled;
    void settingsStore.autoMixEnabled;
    void playerStore.speed;
    void volPct;
    const timer = setTimeout(() => {
      void featuresStore.syncAudioOutputState();
    }, 120);
    return () => clearTimeout(timer);
  });

  let exclusiveOn = $derived(
    Boolean(
      path?.exclusiveActive ??
        (settingsStore.exclusiveMode &&
          settingsStore.bitPerfectEnabled &&
          (device?.supportsExclusive ?? true) &&
          !featuresStore.eqEnabled)
    )
  );
  let eqActive = $derived(Boolean(path?.peqActive ?? featuresStore.eqEnabled));
  // Studio Master Clarity is bypassed whenever EQ or exclusive mode is active (playback_service.rs).
  let clarityOn = $derived(!eqActive && !exclusiveOn && featuresStore.clarity);
  let loudnessOn = $derived(settingsStore.loudnessMode !== 'off');
  let crossfadeOn = $derived(Boolean(path?.crossfade ?? settingsStore.crossfadeEnabled));
  let autoMixOn = $derived(settingsStore.autoMixEnabled);
  let speedVal = $derived(path?.speed ?? playerStore.speed ?? 1);
  let speedChanged = $derived(Math.abs(speedVal - 1) > 0.005);

  let dspModifiers = $derived.by(() => {
    const eqKind = featuresStore.autoeq
      ? `AutoEQ (${featuresStore.autoeq.name})`
      : `15-Band PEQ (${featuresStore.eqPreset})`;
    const list: string[] = [];
    if (eqActive) list.push(eqKind);
    if (clarityOn) list.push('Studio Master Clarity');
    if (loudnessOn) list.push(`Loudness (${settingsStore.loudnessMode})`);
    if (crossfadeOn) list.push(`Crossfade (${settingsStore.crossfadeSeconds}s)`);
    if (autoMixOn) list.push('Timed AutoMix');
    if (speedChanged) list.push(`Speed ${speedVal.toFixed(2)}×`);
    return list;
  });

  let pathView = $derived(
    describeOutputPath(settingsStore.platform, {
      reason: path?.reason,
      error: path?.error,
      exclusiveRequested: path?.exclusiveRequested,
      exclusiveActive: exclusiveOn,
      softwareVolume: path?.softwareVolume,
      hardwareVolume: exclusiveOn && Boolean(path?.hardwareVolume),
      peqActive: eqActive,
      dspActive: clarityOn || loudnessOn || autoMixOn,
      crossfade: crossfadeOn,
      speed: speedVal,
      resampling: path?.resampling,
      bitPerfectEnabled: settingsStore.bitPerfectEnabled,
      exclusiveMode: settingsStore.exclusiveMode,
      eqEnabled: featuresStore.eqEnabled,
      supportsExclusive: device ? device.supportsExclusive : true,
      volumeRatio: volRatio,
    })
  );
  let bitPerfectActive = $derived(pathView.bitPerfect);
  let blockingReason = $derived(pathView.detail);

  let srcHz = $derived(path?.source?.sampleRate || track?.sampleRateHz || 0);
  let srcBits = $derived(path?.source?.bitDepth || track?.bitDepth || 0);
  let outHz = $derived(path?.output?.sampleRate || srcHz);
  let outBits = $derived(path?.output?.bitDepth || srcBits);
  let resampled = $derived(Boolean(path?.resampling) || (srcHz > 0 && outHz > 0 && srcHz !== outHz));
  let bitConverted = $derived(srcBits > 0 && outBits > 0 && srcBits !== outBits);
  let sourceIsLossless = $derived(isLosslessTrackSource(track?.codec, track?.qualityTier));
  let hwVol = $derived(exclusiveOn && Boolean(path?.hardwareVolume));

  let metrics = $derived(
    computeSignalMetrics({
      bitPerfect: bitPerfectActive,
      exclusiveActive: exclusiveOn,
      sourceIsLossless,
      sourceSampleRateHz: srcHz,
      outputSampleRateHz: outHz,
      resampling: resampled,
      dspStageCount: dspModifiers.length,
      hardwareVolume: hwVol,
      volumeRatio: volRatio,
      deviceAvailable: Boolean(path?.deviceName || device?.name),
    })
  );

  let signalSteps = $derived.by((): SignalPathStep[] => {
    const driverMode = formatDriverMode(settingsStore.platform, device?.driver, exclusiveOn);
    const sourceOrigin = track?.isLocal
      ? 'Local file'
      : track?.isDownloaded
        ? 'Downloaded offline'
        : sourceIsLossless
          ? 'Lossless stream'
          : 'Lossy stream';

    const unityVol = volPct >= 100;
    const gainDb = formatGainDb(volRatio);
    const volClean = exclusiveOn && (hwVol || (unityVol && dspModifiers.length === 0 && !resampled));

    const steps: SignalPathStep[] = [
      {
        id: 'source',
        label: 'Source',
        value: track
          ? `${(track.codec || 'PCM').toUpperCase()} · ${formatPcm(srcHz, srcBits)}`
          : 'No track loaded',
        detail: track
          ? `${sourceOrigin}${track.bitrateKbps > 0 ? ` · ${track.bitrateKbps} kbps` : ''}`
          : undefined,
        badge: !track
          ? undefined
          : track.qualityTier === 'hiRes192' || track.qualityTier === 'hiRes96'
            ? 'Hi-Res'
            : sourceIsLossless
              ? 'Lossless'
              : track.qualityTier === 'atmos'
                ? 'Atmos'
                : 'Lossy',
        tone: !track || sourceIsLossless ? 'clean' : 'modified',
      },
      {
        id: 'dsp',
        label: 'Processing & DSP',
        value: dspModifiers.length === 0 ? 'Bypassed (Untouched PCM)' : dspModifiers.join(' · '),
        detail: `${metrics.dspSummary}${outHz > 0 ? ` · ${Math.round(outHz / 1000)} kHz pipeline` : ''}`,
        badge: dspModifiers.length === 0 ? 'Bypassed' : 'Active',
        tone: dspModifiers.length === 0 ? 'clean' : 'modified',
      },
      {
        id: 'transport',
        label: 'Audio Driver & Clock',
        value: driverMode,
        detail: path?.error
          ? path.error
          : exclusiveOn
            ? resampled
              ? `Resampled to ${formatPcm(outHz, outBits)}`
              : bitConverted
                ? `Packed to ${formatPcm(outHz, outBits)}`
                : outHz > 0
                  ? `Native clock match · ${formatPcm(outHz, outBits)}`
                  : 'OS mixer bypassed'
            : `OS mixer in path${outHz > 0 ? ` · ${formatPcm(outHz, outBits)}` : ''}`,
        badge: path?.error
          ? 'Error'
          : exclusiveOn && !resampled
            ? 'Direct'
            : resampled
              ? 'Resampled'
              : 'Mixer',
        flags: metrics.flags,
        tone: path?.error ? 'warn' : exclusiveOn && !resampled && !bitConverted ? 'clean' : 'modified',
      },
      {
        id: 'volume',
        label: 'Volume Stage',
        value: hwVol
          ? `DAC Hardware Volume (${volPct}%)`
          : exclusiveOn && unityVol
            ? '100% Unity Gain (Transparent)'
            : unityVol
              ? 'System Mixer · Unity Gain (100%)'
              : `Software Attenuation (${volPct}%)`,
        detail: hwVol
          ? `Gain: ${gainDb} · Hardware DAC control`
          : !unityVol && exclusiveOn
            ? `Gain: ${gainDb} · Set volume to 100% for bit-perfect output`
            : `Gain: ${gainDb}${!exclusiveOn ? ' · Routed through OS mixer' : ''}`,
        badge: hwVol
          ? bitPerfectActive
            ? 'Bit-Perfect'
            : 'Hardware'
          : unityVol && exclusiveOn && dspModifiers.length === 0 && !resampled
            ? 'Bit-Perfect'
            : unityVol && !exclusiveOn
              ? 'Mixer'
              : unityVol
                ? 'Unity'
                : 'Scaled',
        tone: volClean ? 'clean' : 'modified',
      },
      {
        id: 'output',
        label: 'Output Endpoint',
        value: path?.deviceName || device?.name || 'System Default',
        detail: device
          ? `${device.driver} · up to ${device.maxBitDepth}-bit / ${Math.round(device.maxSampleRateHz / 1000)} kHz`
          : undefined,
        badge: bitPerfectActive
          ? 'Bit-Perfect'
          : exclusiveOn
            ? 'Direct'
            : device?.supportsExclusive === false
              ? 'Shared only'
              : 'Shared',
        tone: bitPerfectActive ? 'clean' : 'modified',
      },
    ];

    return steps;
  });

  function toggleBitPerfect(enabled: boolean) {
    featuresStore.setExclusiveMode(enabled);
  }
</script>

<WaveHaze
  level="l2"
  enableBlur
  panel
  dataLw="output-path-panel"
  class="flex h-full w-[min(390px,100vw)] shrink-0 flex-col border-l border-[var(--lw-divider)] bg-[var(--lw-panel-translucent)] shadow-[var(--lw-shadow-panel)]"
>
  <!-- Header matching EqualizerPanel -->
  <div class="flex h-[52px] shrink-0 items-center gap-2.5 border-b border-[var(--lw-divider)] px-4">
    <WaveIcon
      name="streamPath"
      size={18}
      class={bitPerfectActive ? 'text-[var(--lw-success)]' : 'text-[var(--lw-text-secondary)]'}
    />
    <div class="min-w-0 flex-1">
      <h2 class="truncate text-[13.5px] font-semibold text-[var(--lw-text-primary)]">Signal Path</h2>
      <p class="truncate text-[11px] text-[var(--lw-text-secondary)]">
        {pathView.badge}{track ? ` · ${formatPcm(path?.output?.sampleRate || track.sampleRateHz, path?.output?.bitDepth || track.bitDepth)}` : ''}
      </p>
    </div>

    <span
      class="shrink-0 rounded-full px-2 py-0.5 text-[10.5px] font-semibold {bitPerfectActive
        ? 'bg-[var(--lw-success)]/15 text-[var(--lw-success)]'
        : path?.error
          ? 'bg-[var(--lw-danger)]/15 text-[var(--lw-danger)]'
          : 'bg-[var(--lw-warn)]/15 text-[var(--lw-warn)]'}"
    >
      {pathView.badge}
    </span>

    <button
      type="button"
      use:waveTooltip={'Refresh output devices'}
      onclick={() => void featuresStore.refreshAudioOutput()}
      aria-label="Refresh output devices"
      class="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
    >
      <WaveIcon name="refresh" size={14} />
    </button>
    <button
      type="button"
      use:waveTooltip={'Close panel'}
      onclick={() => windowState.closeRightPanel()}
      aria-label="Close signal path"
      class="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[8px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
    >
      <WaveIcon name="close" size={12} />
    </button>
  </div>

  <div use:waveSmoothScroll class="lw-scroll flex-1 space-y-4 px-4 py-4">
    <!-- Full step-by-step Signal Path Chain -->
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3.5">
      {#if blockingReason}
        <p class="mb-3 border-b border-[var(--lw-divider)] pb-2.5 text-[11.5px] leading-snug text-[var(--lw-text-secondary)]">
          {blockingReason}
        </p>
      {/if}

      <div>
        {#each signalSteps as step, idx (step.id)}
          {@const last = idx === signalSteps.length - 1}
          {@const dotClass =
            step.tone === 'clean'
              ? 'bg-[var(--lw-success)]'
              : step.tone === 'warn'
                ? 'bg-[var(--lw-danger)]'
                : 'bg-[var(--lw-warn)]'}
          <div class="relative flex gap-3 {last ? '' : 'pb-3.5'}">
            <div class="relative flex w-3.5 flex-col items-center pt-1.5">
              <span class="h-2.5 w-2.5 shrink-0 rounded-full {dotClass}"></span>
              {#if !last}
                <span class="mt-1.5 w-[1.5px] flex-1 bg-[var(--lw-divider)]"></span>
              {/if}
            </div>
            <div class="min-w-0 flex-1">
              <div class="flex items-center justify-between gap-2">
                <span class="text-[10.5px] font-bold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">
                  {step.label}
                </span>
                {#if step.badge}
                  <span
                    class="shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-semibold {step.tone === 'clean'
                      ? 'bg-[var(--lw-success)]/12 text-[var(--lw-success)]'
                      : step.tone === 'warn'
                        ? 'bg-[var(--lw-danger)]/15 text-[var(--lw-danger)]'
                        : 'bg-[var(--lw-warn)]/12 text-[var(--lw-warn)]'}"
                  >
                    {step.badge}
                  </span>
                {/if}
              </div>
              <div class="mt-0.5 break-words text-[12.5px] leading-snug font-medium text-[var(--lw-text-primary)] tabular-nums">
                {step.value}
              </div>
              {#if step.detail}
                <div class="mt-0.5 break-words text-[11px] leading-snug text-[var(--lw-text-secondary)] tabular-nums">
                  {step.detail}
                </div>
              {/if}
              {#if step.flags && step.flags.length > 0}
                <div class="mt-1.5 flex flex-wrap gap-1">
                  {#each step.flags as flag (flag)}
                    <span class="rounded px-1.5 py-0.5 font-mono text-[9.5px] font-semibold tracking-wide bg-[var(--lw-wash-hover)] text-[var(--lw-text-secondary)]">
                      {flag}
                    </span>
                  {/each}
                </div>
              {/if}
            </div>
          </div>
        {/each}
      </div>
    </div>

    <!-- LastWave-Native Fidelity & DSP Summary Card -->
    <div class="grid grid-cols-2 gap-2.5">
      <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3.5 py-3">
        <div class="flex items-center justify-between">
          <span class="text-[11px] font-bold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">Fidelity</span>
          <span
            use:waveTooltip={'Signal path fidelity out of 100 (100 requires untouched lossless pass-through in exclusive mode)'}
            class="flex h-4 w-4 items-center justify-center rounded-full bg-[var(--lw-wash-hover)] text-[10px] font-bold text-[var(--lw-text-secondary)]"
          >i</span>
        </div>
        <div
          class="mt-1 text-[26px] leading-none font-extrabold tabular-nums {bitPerfectActive
            ? 'text-[var(--lw-success)]'
            : metrics.fidelityScore >= 80
              ? 'text-[var(--lw-accent-ink)]'
              : 'text-[var(--lw-text-primary)]'}"
        >
          {metrics.fidelityScore}
        </div>
        <div class="mt-1 truncate text-[10.5px] text-[var(--lw-text-secondary)]">{metrics.fidelityNote}</div>
      </div>

      <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3.5 py-3">
        <div class="flex items-center justify-between">
          <span class="text-[11px] font-bold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">DSP</span>
          <span
            use:waveTooltip={'Float DSP precision and active stages (PEQ, Clarity, Loudness, Crossfade, AutoMix, Speed)'}
            class="flex h-4 w-4 items-center justify-center rounded-full bg-[var(--lw-wash-hover)] text-[10px] font-bold text-[var(--lw-text-secondary)]"
          >i</span>
        </div>
        <div class="mt-1 text-[26px] leading-none font-extrabold tabular-nums {dspModifiers.length > 0 ? 'text-[var(--lw-warn)]' : 'text-[var(--lw-text-primary)]'}">
          {metrics.dspScore}
        </div>
        <div class="mt-1 truncate text-[10.5px] text-[var(--lw-text-secondary)]">{metrics.dspDetail}</div>
      </div>
    </div>

    <!-- Verified Signal Path Checks -->
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3.5 py-3">
      <div class="mb-2 text-[10.5px] font-bold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">
        Path Verification
      </div>
      <div class="space-y-1.5">
        {#each metrics.checks as chk (chk.id)}
          <div class="flex items-center justify-between gap-2 text-[11.5px]">
            <div class="flex min-w-0 items-center gap-2">
              <span class="h-1.5 w-1.5 shrink-0 rounded-full {chk.passed ? 'bg-[var(--lw-success)]' : 'bg-[var(--lw-warn)]'}"></span>
              <span class="font-medium text-[var(--lw-text-primary)]">{chk.label}</span>
            </div>
            <span class="truncate text-right text-[11px] text-[var(--lw-text-secondary)]">{chk.detail}</span>
          </div>
        {/each}
      </div>
    </div>

    <label class="flex cursor-pointer items-center justify-between gap-3 rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3.5 py-3 transition-colors hover:bg-[var(--lw-wash-hover)]">
      <div class="min-w-0 flex-1">
        <div class="text-[12.5px] font-semibold text-[var(--lw-text-primary)]">{audioCopy.exclusiveTitle}</div>
        <div class="mt-0.5 text-[11px] leading-snug text-[var(--lw-text-tertiary)]">{audioCopy.exclusiveDescription}</div>
      </div>
      <Switch
        checked={settingsStore.bitPerfectEnabled && settingsStore.exclusiveMode}
        onchange={toggleBitPerfect}
        label={audioCopy.exclusiveTitle}
      />
    </label>

    <div class="space-y-2">
      <div class="px-0.5 text-[11px] font-bold tracking-[0.8px] text-[var(--lw-text-tertiary)] uppercase">Output Device</div>
      {#if featuresStore.devices.length === 0}
        <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3.5 py-3 text-[12px] text-[var(--lw-text-secondary)]">
          No audio devices available yet.
        </div>
      {:else}
        <div class="space-y-1.5">
          {#each featuresStore.devices as dev (dev.id)}
            {@const selected = dev.id === featuresStore.selectedDeviceId || (!featuresStore.selectedDeviceId && dev.id === device?.id)}
            <button
              type="button"
              onclick={() => featuresStore.selectDevice(dev.id)}
              class="flex w-full cursor-pointer items-center justify-between gap-2.5 rounded-[12px] border px-3.5 py-2.5 text-left transition-colors {selected
                ? 'border-[var(--lw-accent)] bg-[var(--lw-wash-pressed)]'
                : 'border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] hover:bg-[var(--lw-wash-hover)]'}"
            >
              <div class="min-w-0 flex-1">
                <div class="truncate text-[12.5px] font-semibold text-[var(--lw-text-primary)]">{dev.name}</div>
                <div class="mt-0.5 text-[11px] text-[var(--lw-text-tertiary)] tabular-nums">
                  {dev.driver} · up to {dev.maxBitDepth}-bit / {(dev.maxSampleRateHz / 1000).toFixed(0)} kHz{dev.isDefault ? ' · Default' : ''}
                </div>
              </div>
              {#if selected}
                <WaveIcon name="check" size={15} class="shrink-0 text-[var(--lw-accent-ink)]" />
              {/if}
            </button>
          {/each}
        </div>
      {/if}
    </div>
  </div>
</WaveHaze>

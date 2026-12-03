<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { onDestroy, onMount } from 'svelte';
  import { isTauriRuntime } from '$src/lib/ipc';
  import { EQ_FREQUENCIES, featuresStore } from '$src/state/features.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { waveSmoothScroll } from '$src/ui/theme/smoothScroll';

  type EarTestMode = 'quick' | 'detailed';
  type CalibrationStrength = 'gentle' | 'balanced' | 'full';
  type ListenerResponse = 'hearIt' | 'barely' | 'cantHear';
  type EarChannel = 'both' | 'left' | 'right';

  interface EarProbeStep {
    index: number;
    total: number;
    freqHz: number;
    levelDb: number;
    minDb: number;
    maxDb: number;
    trial: number;
    reversals: number;
    channel: EarChannel;
  }

  interface EarCalibrationResult {
    id: string;
    name: string;
    mode: EarTestMode;
    testedAtMs: number;
    thresholdsDb: Record<string, number>;
    eqGains15: number[];
    strength: CalibrationStrength;
    perEar: boolean;
    overallConfidence: number;
  }

  interface EarCalibrationState {
    active: boolean;
    finished: boolean;
    cuePlaying: boolean;
    mode: EarTestMode;
    perEar: boolean;
    strength: CalibrationStrength;
    currentStep: EarProbeStep | null;
    result: EarCalibrationResult | null;
    lastError: string | null;
  }

  let { onApplied }: { onApplied?: () => void } = $props();

  let stage = $state<'setup' | 'comfort' | 'testing' | 'result'>('setup');
  let mode = $state<EarTestMode>('quick');
  let perEar = $state(false);
  let strength = $state<CalibrationStrength>('balanced');
  let profileName = $state('My Ear Profile');
  let pausedMusicForTest = $state(false);
  let busy = $state(false);
  let statusMsg = $state<string | null>(null);

  let calState = $state<EarCalibrationState>({
    active: false,
    finished: false,
    cuePlaying: false,
    mode: 'quick',
    perEar: false,
    strength: 'balanced',
    currentStep: null,
    result: null,
    lastError: null,
  });
  let savedProfiles = $state<EarCalibrationResult[]>([]);

  onMount(() => {
    if (!isTauriRuntime()) return;
    void refreshSavedProfiles();
  });

  onDestroy(() => {
    if (!isTauriRuntime()) return;
    void invoke('ear_calibration_stop').catch(() => {});
  });

  async function refreshSavedProfiles() {
    try {
      savedProfiles = await invoke<EarCalibrationResult[]>('ear_calibration_saved_profiles');
    } catch {
      savedProfiles = [];
    }
  }

  function syncStage(next: EarCalibrationState) {
    calState = next;
    if (next.finished && next.result) {
      stage = 'result';
      profileName = next.result.name;
    } else if (next.active && next.currentStep) {
      stage = 'testing';
    }
  }

  async function goToComfort() {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    statusMsg = null;
    try {
      if (playerStore.isPlaying) {
        await playerStore.pause();
        pausedMusicForTest = true;
      }
      calState = await invoke<EarCalibrationState>('ear_calibration_play_comfort');
      stage = 'comfort';
    } catch (e) {
      statusMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function startTest() {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    statusMsg = null;
    try {
      const next = await invoke<EarCalibrationState>('ear_calibration_start', {
        mode,
        perEar,
        strength,
      });
      syncStage(next);
    } catch (e) {
      statusMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function sendResponse(response: ListenerResponse) {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    statusMsg = null;
    try {
      const next = await invoke<EarCalibrationState>('ear_calibration_respond', { response });
      syncStage(next);
      if (next.finished) {
        await refreshSavedProfiles();
      }
    } catch (e) {
      statusMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function toggleCue() {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    try {
      calState = await invoke<EarCalibrationState>('ear_calibration_toggle_cue');
    } finally {
      busy = false;
    }
  }

  async function updateStrength(nextStrength: CalibrationStrength) {
    strength = nextStrength;
    if (!isTauriRuntime() || !calState.active) return;
    calState = await invoke<EarCalibrationState>('ear_calibration_set_strength', {
      strength: nextStrength,
    });
  }

  async function cancelTest() {
    if (isTauriRuntime()) {
      calState = await invoke<EarCalibrationState>('ear_calibration_stop');
    }
    stage = 'setup';
    if (pausedMusicForTest) {
      pausedMusicForTest = false;
      void playerStore.play();
    }
  }

  async function applyCurrentResult() {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    statusMsg = null;
    try {
      calState = await invoke<EarCalibrationState>('ear_calibration_apply', {
        name: profileName.trim() || null,
      });
      await featuresStore.refreshEqState();
      await refreshSavedProfiles();
      statusMsg = 'Applied to 15-band Equalizer and saved.';
      if (pausedMusicForTest) {
        pausedMusicForTest = false;
        void playerStore.play();
      }
      onApplied?.();
    } catch (e) {
      statusMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function applySaved(id: string) {
    if (!isTauriRuntime() || busy) return;
    busy = true;
    statusMsg = null;
    try {
      savedProfiles = await invoke<EarCalibrationResult[]>('ear_calibration_apply_saved', { id });
      await featuresStore.refreshEqState();
      statusMsg = 'Saved ear profile applied.';
      onApplied?.();
    } catch (e) {
      statusMsg = String(e);
    } finally {
      busy = false;
    }
  }

  async function deleteSaved(id: string) {
    if (!isTauriRuntime() || busy) return;
    savedProfiles = await invoke<EarCalibrationResult[]>('ear_calibration_delete_saved', { id });
  }

  function fmtFreq(hz: number): string {
    return hz >= 1000 ? `${(hz / 1000).toFixed(hz % 1000 === 0 ? 0 : 1)} kHz` : `${hz} Hz`;
  }

  let progressPct = $derived.by(() => {
    const s = calState.currentStep;
    if (!s || s.total <= 0) return 0;
    return Math.round(((s.index + 0.5) / s.total) * 100);
  });
</script>

<div use:waveSmoothScroll class="lw-scroll flex-1 space-y-4 px-4 py-4">
  {#if calState.lastError || statusMsg}
    <div
      class="rounded-[10px] border px-3 py-2 text-[11.5px] {calState.lastError
        ? 'border-[var(--lw-danger)]/40 bg-[var(--lw-danger)]/10 text-[var(--lw-danger)]'
        : 'border-[var(--lw-accent-ink)]/30 bg-[var(--lw-accent-soft)] text-[var(--lw-accent-ink)]'}"
    >
      {calState.lastError ?? statusMsg}
    </div>
  {/if}

  {#if stage === 'setup'}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3.5 space-y-3">
      <div>
        <h3 class="text-[13px] font-semibold text-[var(--lw-text-primary)]">
          Personal Ear Calibration
        </h3>
        <p class="mt-0.5 text-[11px] leading-relaxed text-[var(--lw-text-secondary)]">
          Measures your hearing sensitivity across frequencies using pure Rust warble tones played through libmpv, then builds a custom 15-band EQ curve.
        </p>
      </div>

      <div class="space-y-1.5">
        <span class="text-[10.5px] font-medium text-[var(--lw-text-secondary)]">Test Depth</span>
        <div class="grid grid-cols-2 gap-2">
          <button
            type="button"
            onclick={() => (mode = 'quick')}
            class="cursor-pointer rounded-[10px] border px-3 py-2 text-left transition-colors {mode === 'quick'
              ? 'border-[var(--lw-accent-ink)] bg-[var(--lw-accent-soft)] text-[var(--lw-text-primary)]'
              : 'border-[var(--lw-outline-soft)] bg-[var(--lw-surface-muted)] text-[var(--lw-text-secondary)]'}"
          >
            <div class="text-[12px] font-semibold">Quick (6 bands)</div>
            <div class="text-[10px] opacity-80">~1–2 min · 125 Hz – 10 kHz</div>
          </button>
          <button
            type="button"
            onclick={() => (mode = 'detailed')}
            class="cursor-pointer rounded-[10px] border px-3 py-2 text-left transition-colors {mode === 'detailed'
              ? 'border-[var(--lw-accent-ink)] bg-[var(--lw-accent-soft)] text-[var(--lw-text-primary)]'
              : 'border-[var(--lw-outline-soft)] bg-[var(--lw-surface-muted)] text-[var(--lw-text-secondary)]'}"
          >
            <div class="text-[12px] font-semibold">Detailed (12 bands)</div>
            <div class="text-[10px] opacity-80">~3 min · 63 Hz – 12.5 kHz</div>
          </button>
        </div>
      </div>

      <div class="space-y-1.5">
        <span class="text-[10.5px] font-medium text-[var(--lw-text-secondary)]">Correction Strength</span>
        <div class="grid grid-cols-3 gap-1.5">
          {#each ['gentle', 'balanced', 'full'] as s}
            <button
              type="button"
              onclick={() => (strength = s as CalibrationStrength)}
              class="cursor-pointer rounded-[8px] border px-2 py-1.5 text-[11px] font-medium capitalize {strength === s
                ? 'border-[var(--lw-accent-ink)] bg-[var(--lw-accent-soft)] text-[var(--lw-accent-ink)]'
                : 'border-[var(--lw-outline-soft)] text-[var(--lw-text-secondary)]'}"
            >
              {s}
            </button>
          {/each}
        </div>
      </div>

      <label class="flex cursor-pointer items-center justify-between rounded-[10px] border border-[var(--lw-outline-soft)] px-3 py-2">
        <div>
          <div class="text-[12px] font-medium text-[var(--lw-text-primary)]">Per-Ear Scan (L / R)</div>
          <div class="text-[10px] text-[var(--lw-text-tertiary)]">Tests left &amp; right channels separately</div>
        </div>
        <input type="checkbox" bind:checked={perEar} class="accent-[var(--lw-accent-ink)]" />
      </label>

      <button
        type="button"
        disabled={busy}
        onclick={goToComfort}
        class="w-full cursor-pointer rounded-[10px] bg-[var(--lw-accent)] px-3.5 py-2.5 text-[12.5px] font-semibold text-white transition-opacity hover:opacity-90 disabled:opacity-50"
      >
        {busy ? 'Preparing audio...' : 'Check Comfort Volume'}
      </button>
    </div>

    {#if savedProfiles.length > 0}
      <div class="space-y-2">
        <div class="text-[11px] font-semibold uppercase tracking-[0.06em] text-[var(--lw-text-tertiary)]">
          Saved Ear Profiles
        </div>
        {#each savedProfiles as prof (prof.id)}
          <div class="flex items-center justify-between gap-2 rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3 py-2">
            <div class="min-w-0">
              <div class="truncate text-[12px] font-medium text-[var(--lw-text-primary)]">{prof.name}</div>
              <div class="text-[10px] text-[var(--lw-text-tertiary)] capitalize">
                {prof.mode} · {prof.strength} · {Math.round(prof.overallConfidence * 100)}% conf.
              </div>
            </div>
            <div class="flex shrink-0 items-center gap-1.5">
              <button
                type="button"
                onclick={() => applySaved(prof.id)}
                class="cursor-pointer rounded-[7px] bg-[var(--lw-accent-soft)] px-2.5 py-1 text-[11px] font-semibold text-[var(--lw-accent-ink)]"
              >
                Apply
              </button>
              <button
                type="button"
                aria-label={`Delete ${prof.name}`}
                onclick={() => deleteSaved(prof.id)}
                class="cursor-pointer rounded-[7px] px-2 py-1 text-[11px] text-[var(--lw-text-tertiary)] hover:text-[var(--lw-danger)]"
              >
                <WaveIcon name="close" size={10} />
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}

  {:else if stage === 'comfort'}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-4 space-y-3">
      <div class="text-[13px] font-semibold text-[var(--lw-text-primary)]">
        Set a Comfortable Reference Volume
      </div>
      <p class="text-[11.5px] leading-relaxed text-[var(--lw-text-secondary)]">
        A gentle 1 kHz reference tone is playing. Adjust your system or headphone volume until it sounds clearly audible yet comfortable, then begin.
      </p>
      <div class="flex items-center gap-2">
        <button
          type="button"
          onclick={toggleCue}
          class="cursor-pointer rounded-[9px] border border-[var(--lw-outline-soft)] px-3 py-2 text-[12px] font-medium text-[var(--lw-text-primary)]"
        >
          {calState.cuePlaying ? 'Pause Tone' : 'Replay Tone'}
        </button>
        <button
          type="button"
          disabled={busy}
          onclick={startTest}
          class="flex-1 cursor-pointer rounded-[9px] bg-[var(--lw-accent)] px-3 py-2 text-[12px] font-semibold text-white disabled:opacity-50"
        >
          Start Calibration
        </button>
      </div>
      <button
        type="button"
        onclick={cancelTest}
        class="w-full cursor-pointer text-center text-[11px] text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]"
      >
        Cancel
      </button>
    </div>

  {:else if stage === 'testing' && calState.currentStep}
    {@const step = calState.currentStep}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-4 space-y-4">
      <div class="flex items-center justify-between text-[11px] text-[var(--lw-text-secondary)]">
        <span>Band {step.index + 1} of {step.total}</span>
        <span class="capitalize">{step.channel === 'both' ? 'Stereo' : `${step.channel} ear`}</span>
      </div>

      <div class="h-1.5 w-full overflow-hidden rounded-full bg-[var(--lw-surface-muted)]">
        <div
          class="h-full rounded-full bg-[var(--lw-accent)] transition-all"
          style={`width: ${progressPct}%`}
        ></div>
      </div>

      <div class="py-2 text-center">
        <div class="text-[26px] font-bold tracking-tight text-[var(--lw-text-primary)] tabular-nums">
          {fmtFreq(step.freqHz)}
        </div>
        <div class="mt-0.5 text-[12px] text-[var(--lw-text-secondary)] tabular-nums">
          Cue level: {step.levelDb.toFixed(1)} dB · Trial {step.trial + 1}
        </div>
      </div>

      <div class="grid grid-cols-1 gap-2">
        <button
          type="button"
          disabled={busy}
          onclick={() => sendResponse('hearIt')}
          class="cursor-pointer rounded-[10px] border border-[var(--lw-accent-ink)]/40 bg-[var(--lw-accent-soft)] py-2.5 text-[12.5px] font-semibold text-[var(--lw-accent-ink)] disabled:opacity-50"
        >
          I Hear It Clearly
        </button>
        <button
          type="button"
          disabled={busy}
          onclick={() => sendResponse('barely')}
          class="cursor-pointer rounded-[10px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface-muted)] py-2.5 text-[12.5px] font-semibold text-[var(--lw-text-primary)] disabled:opacity-50"
        >
          Barely Audible
        </button>
        <button
          type="button"
          disabled={busy}
          onclick={() => sendResponse('cantHear')}
          class="cursor-pointer rounded-[10px] border border-[var(--lw-outline-soft)] py-2.5 text-[12.5px] font-medium text-[var(--lw-text-secondary)] disabled:opacity-50"
        >
          Can&apos;t Hear It
        </button>
      </div>

      <div class="flex items-center justify-between pt-1">
        <button
          type="button"
          onclick={toggleCue}
          class="cursor-pointer text-[11.5px] font-medium text-[var(--lw-accent-ink)]"
        >
          {calState.cuePlaying ? 'Pause Tone' : 'Play Tone'}
        </button>
        <button
          type="button"
          onclick={cancelTest}
          class="cursor-pointer text-[11.5px] text-[var(--lw-text-tertiary)] hover:text-[var(--lw-danger)]"
        >
          Stop Test
        </button>
      </div>
    </div>

  {:else if stage === 'result' && calState.result}
    {@const res = calState.result}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-4 space-y-3.5">
      <div class="flex items-center justify-between">
        <div>
          <h3 class="text-[13px] font-semibold text-[var(--lw-text-primary)]">Calibration Complete</h3>
          <p class="text-[11px] text-[var(--lw-text-secondary)]">
            Confidence: {Math.round(res.overallConfidence * 100)}%
          </p>
        </div>
        <button
          type="button"
          onclick={() => (stage = 'setup')}
          class="cursor-pointer text-[11px] text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]"
        >
          Retest
        </button>
      </div>

      <div class="grid grid-cols-5 gap-1.5 rounded-[10px] bg-[var(--lw-surface-muted)] p-2.5">
        {#each EQ_FREQUENCIES as hz, idx (hz)}
          {@const g = res.eqGains15[idx] ?? 0}
          <div class="text-center">
            <div class="text-[9.5px] text-[var(--lw-text-tertiary)]">
              {hz >= 1000 ? `${hz / 1000}k` : hz}
            </div>
            <div class="text-[10.5px] font-semibold tabular-nums {g >= 0 ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-primary)]'}">
              {g > 0 ? `+${g.toFixed(1)}` : g.toFixed(1)}
            </div>
          </div>
        {/each}
      </div>

      <div class="space-y-1">
        <span class="text-[10.5px] font-medium text-[var(--lw-text-secondary)]">Strength</span>
        <div class="grid grid-cols-3 gap-1.5">
          {#each ['gentle', 'balanced', 'full'] as s}
            <button
              type="button"
              onclick={() => updateStrength(s as CalibrationStrength)}
              class="cursor-pointer rounded-[8px] border py-1 text-[11px] font-medium capitalize {strength === s
                ? 'border-[var(--lw-accent-ink)] bg-[var(--lw-accent-soft)] text-[var(--lw-accent-ink)]'
                : 'border-[var(--lw-outline-soft)] text-[var(--lw-text-secondary)]'}"
            >
              {s}
            </button>
          {/each}
        </div>
      </div>

      <input
        type="text"
        bind:value={profileName}
        placeholder="Profile name"
        class="w-full rounded-[9px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface-muted)] px-3 py-1.5 text-[12px] text-[var(--lw-text-primary)] outline-none focus:border-[var(--lw-accent-ink)]"
      />

      <button
        type="button"
        disabled={busy}
        onclick={applyCurrentResult}
        class="w-full cursor-pointer rounded-[10px] bg-[var(--lw-accent)] px-3.5 py-2.5 text-[12.5px] font-semibold text-white disabled:opacity-50"
      >
        {busy ? 'Applying...' : 'Apply to Equalizer & Save'}
      </button>
    </div>
  {/if}
</div>

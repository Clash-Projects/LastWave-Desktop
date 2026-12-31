<script lang="ts">
  import { featuresStore } from '$src/state/features.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import WaveSlider from '$src/ui/components/WaveSlider.svelte';

  let pitch = $derived(playerStore.pitch);
  let reverb = $derived(featuresStore.reverb);
  let speed = $derived(playerStore.speed);

  let isModified = $derived(
    Math.abs(pitch - 1) > 0.005 || reverb !== 0 || Math.abs(speed - 1) > 0.005
  );

  let pitchLabel = $derived(Math.abs(pitch - 1) <= 0.005 ? 'Normal' : `${pitch.toFixed(2)}×`);
  let reverbLabel = $derived(reverb === 0 ? 'Off' : `${reverb}%`);
  let speedLabel = $derived(Math.abs(speed - 1) <= 0.005 ? 'Off' : `${speed.toFixed(2)}×`);

  function resetAll() {
    playerStore.setPitch(1);
    featuresStore.setReverb(0);
    playerStore.setSpeed(1);
  }
</script>

<section class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3 py-2.5">
  <div class="flex items-baseline justify-between gap-2">
    <h3 class="text-[12.5px] font-semibold">Pitch, Reverb &amp; Slowed</h3>
    {#if isModified}
      <button
        type="button"
        onclick={resetAll}
        class="cursor-pointer text-[11px] font-semibold text-[var(--lw-accent-ink)] hover:underline"
      >
        Reset
      </button>
    {/if}
  </div>

  <div class="mt-2.5 space-y-2.5">
    <div>
      <div class="mb-1 flex items-baseline justify-between gap-2">
        <span class="text-[11.5px] font-medium text-[var(--lw-text-secondary)]">Pitch</span>
        <span class="text-[11px] text-[var(--lw-text-secondary)] tabular-nums">{pitchLabel}</span>
      </div>
      <WaveSlider
        value={pitch}
        min={0.5}
        max={1.5}
        step={0.02}
        label="Pitch"
        valuetext={pitchLabel}
        oninput={(value) => playerStore.setPitch(value)}
      />
    </div>

    <div>
      <div class="mb-1 flex items-baseline justify-between gap-2">
        <span class="text-[11.5px] font-medium text-[var(--lw-text-secondary)]">Reverb</span>
        <span class="text-[11px] text-[var(--lw-text-secondary)] tabular-nums">{reverbLabel}</span>
      </div>
      <WaveSlider
        value={reverb}
        min={0}
        max={100}
        step={5}
        label="Reverb"
        valuetext={reverbLabel}
        onchange={(value) => featuresStore.setReverb(value)}
      />
    </div>

    <div>
      <div class="mb-1 flex items-baseline justify-between gap-2">
        <span class="text-[11.5px] font-medium text-[var(--lw-text-secondary)]">Slowed</span>
        <span class="text-[11px] text-[var(--lw-text-secondary)] tabular-nums">{speedLabel}</span>
      </div>
      <WaveSlider
        value={speed}
        min={0.5}
        max={1.5}
        step={0.02}
        label="Slowed speed"
        valuetext={speedLabel}
        oninput={(value) => playerStore.setSpeed(value)}
      />
    </div>
  </div>
</section>

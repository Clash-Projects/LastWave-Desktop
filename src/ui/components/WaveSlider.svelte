<script lang="ts">
  interface Props {
    value: number;
    min?: number;
    max?: number;
    step?: number;
    disabled?: boolean;
    label: string;
    valuetext?: string;
    orientation?: 'horizontal' | 'vertical';
    height?: number;
    class?: string;
    oninput?: (value: number) => void;
    onchange?: (value: number) => void;
  }

  let {
    value = $bindable(0),
    min = 0,
    max = 100,
    step = 1,
    disabled = false,
    label,
    valuetext,
    orientation = 'horizontal',
    height = 148,
    class: className = '',
    oninput,
    onchange,
  }: Props = $props();

  let inputEl = $state<HTMLInputElement | null>(null);

  let pct = $derived(
    max > min ? Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100)) : 0
  );
  let frac = $derived(pct / 100);

  // Bipolar ranges (EQ gain) fill from the zero point instead of the bottom.
  let zeroPct = $derived(min < 0 && max > 0 ? (-min / (max - min)) * 100 : 0);

  function handleInput(e: Event) {
    const num = Number((e.currentTarget as HTMLInputElement).value);
    value = num;
    oninput?.(num);
  }

  function handleChange(e: Event) {
    const num = Number((e.currentTarget as HTMLInputElement).value);
    value = num;
    onchange?.(num);
  }
</script>

{#if orientation === 'vertical'}
  <div class="wave-vslider {disabled ? 'disabled' : ''} {className}" style:height="{height}px">
    <div class="vslider-track" aria-hidden="true">
      <div
        class="vslider-fill"
        style:bottom="{Math.min(pct, zeroPct)}%"
        style:height="{Math.abs(pct - zeroPct)}%"
      ></div>
    </div>
    {#if zeroPct > 0}
      <div class="vslider-zero" style:bottom="{zeroPct}%" aria-hidden="true"></div>
    {/if}
    <input
      bind:this={inputEl}
      type="range"
      {min}
      {max}
      {step}
      {disabled}
      {value}
      aria-label={label}
      aria-valuetext={valuetext}
      oninput={handleInput}
      onchange={handleChange}
      class="vslider-input"
      style:width="{height}px"
    />
    <div class="vslider-thumb" style:bottom="calc({pct}% - 4px)" aria-hidden="true"></div>
  </div>
{:else}
  <div
    class="wave-hslider {disabled ? 'disabled' : ''} {className}"
    style:--slider-frac={frac}
  >
    <div class="hslider-track" aria-hidden="true">
      <div class="hslider-fill"></div>
    </div>
    <div class="hslider-thumb-rail" aria-hidden="true">
      <div class="hslider-thumb-mover">
        <div class="hslider-thumb"></div>
      </div>
    </div>
    <input
      bind:this={inputEl}
      type="range"
      {min}
      {max}
      {step}
      {disabled}
      {value}
      aria-label={label}
      aria-valuetext={valuetext}
      oninput={handleInput}
      onchange={handleChange}
      class="wave-slider"
    />
  </div>
{/if}

<style>
  .wave-hslider {
    --slider-track-size: 3px;
    --slider-thumb-size: 10px;
    --slider-track-color: var(--lw-outline);
    --slider-fill-color: var(--lw-text-primary);
    --slider-thumb-color: var(--lw-text-primary);
    --slider-frac: 0;
    position: relative;
    display: flex;
    align-items: center;
    inline-size: 100%;
    block-size: 20px;
  }

  .wave-hslider.disabled {
    opacity: 0.4;
  }

  .hslider-track {
    position: relative;
    inline-size: 100%;
    block-size: var(--slider-track-size);
    border-radius: 999px;
    background: var(--slider-track-color);
    overflow: hidden;
    pointer-events: none;
  }

  .hslider-fill {
    position: absolute;
    inset: 0;
    border-radius: 999px;
    background: var(--slider-fill-color);
    transform-origin: left center;
    transform: scaleX(var(--slider-frac));
  }

  .hslider-thumb-rail {
    position: absolute;
    inset-block: 0;
    inset-inline: calc(var(--slider-thumb-size) / 2);
    pointer-events: none;
  }

  .hslider-thumb-mover {
    inline-size: 100%;
    block-size: 100%;
    transform: translate3d(calc(var(--slider-frac) * 100%), 0, 0);
  }

  .hslider-thumb {
    position: absolute;
    top: 50%;
    left: 0;
    inline-size: var(--slider-thumb-size);
    block-size: var(--slider-thumb-size);
    border-radius: 50%;
    background: var(--slider-thumb-color);
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.35);
    transform: translate(-50%, -50%) scale(1);
    transition: transform 110ms var(--ease-wave), background-color 110ms ease;
  }

  .wave-hslider:not(.disabled):hover .hslider-thumb,
  .wave-hslider:not(.disabled):has(.wave-slider:active) .hslider-thumb {
    transform: translate(-50%, -50%) scale(1.2);
  }

  .wave-slider {
    position: absolute;
    inset: 0;
    appearance: none;
    inline-size: 100%;
    block-size: 100%;
    margin: 0;
    padding: 0;
    border: 0;
    opacity: 0;
    background: transparent;
    cursor: pointer;
  }

  .wave-slider:disabled {
    cursor: default;
  }

  .wave-hslider:has(.wave-slider:focus-visible) {
    outline: 2px solid var(--lw-focus-ring);
    outline-offset: 4px;
    border-radius: 4px;
  }

  /* Vertical EQ fader rack */
  .wave-vslider {
    position: relative;
    display: flex;
    width: 100%;
    max-width: 24px;
    align-items: center;
    justify-content: center;
  }

  .wave-vslider.disabled {
    opacity: 0.42;
  }

  .vslider-track {
    position: relative;
    width: 4px;
    height: 100%;
    border-radius: 999px;
    background: var(--lw-wash-hover);
  }

  .vslider-zero {
    position: absolute;
    left: 50%;
    width: 12px;
    height: 1px;
    transform: translate(-50%, 0.5px);
    background: var(--lw-text-tertiary);
    pointer-events: none;
  }

  .vslider-fill {
    position: absolute;
    left: 0;
    right: 0;
    border-radius: 999px;
    background: var(--lw-accent-ink);
  }

  .vslider-thumb {
    position: absolute;
    left: 50%;
    width: 16px;
    height: 8px;
    transform: translateX(-50%);
    border-radius: 4px;
    background: var(--lw-text-primary);
    box-shadow:
      0 0 0 1.5px var(--lw-surface),
      0 1px 4px rgba(0, 0, 0, 0.4);
    pointer-events: none;
    transition: transform 110ms var(--ease-wave);
  }

  .wave-vslider:not(.disabled):hover .vslider-thumb,
  .wave-vslider:has(.vslider-input:active) .vslider-thumb {
    transform: translateX(-50%) scale(1.12);
  }

  .vslider-input {
    position: absolute;
    height: 24px;
    margin: 0;
    opacity: 0;
    cursor: pointer;
    transform: rotate(-90deg);
  }

  .wave-vslider.disabled .vslider-input {
    cursor: default;
  }

  .wave-vslider:has(.vslider-input:focus-visible) {
    outline: 2px solid var(--lw-focus-ring);
    outline-offset: 2px;
    border-radius: 6px;
  }
</style>

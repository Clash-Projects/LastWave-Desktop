<script lang="ts">
  import WaveIcon, { type WaveIconName } from '$src/ui/theme/WaveIcon.svelte';

  interface Props {
    value: string;
    placeholder?: string;
    ariaLabel?: string;
    type?: string;
    disabled?: boolean;
    prefixIcon?: WaveIconName;
    class?: string;
    autofocus?: boolean;
    oninput?: (value: string) => void;
    onkeydown?: (e: KeyboardEvent) => void;
  }

  let {
    value = $bindable(''),
    placeholder = '',
    ariaLabel,
    type = 'text',
    disabled = false,
    prefixIcon,
    class: className = '',
    autofocus = false,
    oninput,
    onkeydown,
  }: Props = $props();

  let inputEl = $state<HTMLInputElement | null>(null);
  // Search fields get a clear button like the Flutter TextBox suffix.
  let clearable = $derived(type === 'search' && Boolean(value) && !disabled);

  function clear() {
    value = '';
    oninput?.('');
    inputEl?.focus();
  }

  function keydown(e: KeyboardEvent) {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Escape' && clearable) {
      e.preventDefault();
      clear();
    }
    onkeydown?.(e);
  }
</script>

<div class="field relative flex w-full items-center" class:disabled>
  {#if prefixIcon}
    <WaveIcon name={prefixIcon} size={14} class="field-icon pointer-events-none absolute left-[11px]" />
  {/if}
  <!-- svelte-ignore a11y_autofocus -->
  <input
    bind:this={inputEl}
    {type}
    {placeholder}
    {disabled}
    aria-label={ariaLabel}
    {autofocus}
    bind:value
    oninput={(e) => oninput?.((e.currentTarget as HTMLInputElement).value)}
    onkeydown={keydown}
    class="lw-text-field h-[34px] w-full rounded-[10px] text-[14px] {prefixIcon ? 'pl-[34px]' : 'pl-[11px]'} {clearable ? 'pr-8' : 'pr-[11px]'} {className}"
  />
  {#if clearable}
    <button type="button" class="field-clear" aria-label="Clear" tabindex="-1" onclick={clear}>
      <WaveIcon name="close" size={10} />
    </button>
  {/if}
</div>

<style>
  .field :global(.field-icon) {
    color: var(--lw-text-tertiary);
    transition: color var(--lw-motion-fast) ease;
  }
  .field:focus-within :global(.field-icon) {
    color: var(--lw-text-secondary);
  }
  .field-clear {
    position: absolute;
    right: 5px;
    display: grid;
    width: 24px;
    height: 24px;
    place-items: center;
    border-radius: 6px;
    color: var(--lw-text-tertiary);
    cursor: pointer;
  }
  .field-clear:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }
</style>

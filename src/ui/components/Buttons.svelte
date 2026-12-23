<script lang="ts">
  import type { Snippet } from 'svelte';
  import { waveTooltip } from './tooltip';

  interface Props {
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger' | 'chip' | 'toggle';
    size?: 'sm' | 'md' | 'icon';
    active?: boolean;
    disabled?: boolean;
    autofocus?: boolean;
    tooltip?: string;
    type?: 'button' | 'submit';
    class?: string;
    onclick?: (e: MouseEvent) => void;
    children: Snippet;
  }

  let {
    variant = 'secondary',
    size = 'md',
    active = false,
    disabled = false,
    autofocus = false,
    tooltip,
    type = 'button',
    class: className = '',
    onclick,
    children,
  }: Props = $props();

  const variantClasses: Record<string, string> = {
    primary:
      'bg-[var(--lw-accent)] text-[var(--lw-on-accent)] font-semibold border border-transparent hover:opacity-92',
    secondary:
      'lw-fluent-control text-[var(--lw-text-primary)]',
    toggle:
      'lw-fluent-control text-[var(--lw-text-primary)]',
    ghost:
      'bg-transparent text-[var(--lw-text-secondary)] border border-transparent hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]',
    danger:
      'bg-[var(--lw-danger)]/14 text-[var(--lw-danger)] border border-[var(--lw-danger)]/28 hover:bg-[var(--lw-danger)]/22',
    chip:
      'rounded-full border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]',
  };

  const sizeClasses: Record<string, string> = {
    // Fluent Button text is the 14px body style; small buttons step down one size.
    sm: 'h-[34px] px-3.5 text-[13px]',
    md: 'h-9 px-4 text-[14px]',
    icon: 'h-9 w-9 p-0',
  };
</script>

<button
  {type}
  {disabled}
  {autofocus}
  {onclick}
  use:waveTooltip={tooltip}
  aria-pressed={variant === 'chip' || variant === 'toggle' || active ? active : undefined}
  class="lw-press lw-btn-label inline-flex shrink-0 cursor-pointer items-center justify-center gap-2 text-center leading-none whitespace-nowrap disabled:cursor-default disabled:opacity-45 {variant === 'chip' ? 'rounded-full' : 'rounded-[10px]'} {sizeClasses[size]} {variantClasses[variant]} {active ? '!bg-[var(--lw-accent)] !text-[var(--lw-on-accent)] !border-transparent font-semibold' : ''} {className}"
>
  {@render children()}
</button>

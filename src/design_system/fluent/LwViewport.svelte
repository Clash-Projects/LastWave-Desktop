<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    maxWidth?: number;
    class?: string;
    children: Snippet;
  }

  let { maxWidth, class: className = '', children }: Props = $props();
</script>

<div
  class="w-full px-6 md:px-8 {maxWidth ? 'mx-auto ' : ''}{className}"
  style:max-width={maxWidth ? `${maxWidth}px` : undefined}
>
  {@render children()}
</div>

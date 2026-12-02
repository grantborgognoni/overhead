<script lang="ts">
  import Icon from './Icon.svelte';
  import type { Check } from '../selection.ts';

  let { state }: { state: Check } = $props();
</script>

<span class="check" class:off={state === 'off'} aria-hidden="true">
  {#if state === 'on'}<Icon name="tick" />{:else if state === 'mixed'}<Icon name="dash" />{/if}
</span>

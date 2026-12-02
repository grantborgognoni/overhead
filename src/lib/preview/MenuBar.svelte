<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../components/Icon.svelte';

  // The development preview draws a menu bar above the popover, as the mockup does.
  let { label, children }: { label: string; children: Snippet } = $props();
</script>

<div class="desk-wall">
  <div class="menubar">
    <span class="mb-item active"><Icon name="logo" /><span>{label}</span></span>
    <span class="mb-item"><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M2 6.5a9 9 0 0 1 12 0M4.2 9a6 6 0 0 1 7.6 0M6.4 11.4a2.6 2.6 0 0 1 3.2 0" /></svg></span>
    <span class="mb-item"><svg viewBox="0 0 22 16" fill="none" stroke="currentColor" stroke-width="1.2" style:width="22px" aria-hidden="true"><rect x="1.5" y="4" width="17" height="8" rx="2.2" /><rect x="3" y="5.5" width="10" height="5" rx="1" fill="currentColor" stroke="none" /><path d="M20 7v2" /></svg></span>
    <span class="mb-item">Wed 2 Dec 9:41</span>
  </div>
  {@render children()}
</div>

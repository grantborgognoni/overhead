<script lang="ts" module>
  export type IconName = 'chevR' | 'chevD' | 'tick' | 'dash' | 'pause' | 'clock' | 'logo' | 'updown';
</script>

<script lang="ts">
  let { name }: { name: IconName } = $props();
</script>

{#if name === 'chevR'}
  <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M4.5 3l3 3-3 3" /></svg>
{:else if name === 'chevD'}
  <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M3 4.5l3 3 3-3" /></svg>
{:else if name === 'tick'}
  <svg viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M2 5.2l2 2L8 3" /></svg>
{:else if name === 'dash'}
  <svg viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M2.5 5h5" /></svg>
{:else if name === 'pause'}
  <svg viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="3" y="2.5" width="2.1" height="7" rx="0.6" /><rect x="6.9" y="2.5" width="2.1" height="7" rx="0.6" /></svg>
{:else if name === 'clock'}
  <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true"><circle cx="6" cy="6" r="4.4" /><path d="M6 3.6V6l1.7 1.1" /></svg>
{:else if name === 'logo'}
  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="2" y="3" width="12" height="10" rx="2.5" /><path d="M5 10V8M8 10V6M11 10V7.5" /></svg>
{:else}
  <svg viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M3 4l2-2 2 2M3 6l2 2 2-2" /></svg>
{/if}

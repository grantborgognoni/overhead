<script lang="ts">
  import type { Snippet } from 'svelte';
  import { inPreview } from '../live.svelte.ts';

  // In the app the page is the window. The development preview draws the
  // desktop and the frame around it, as the mockup does.
  let { title, width, settings = false, children }: { title: string; width: number; settings?: boolean; children: Snippet } = $props();

  const height = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('h');
</script>

<svelte:head><title>{title}</title></svelte:head>

{#snippet frame()}
  <div class="titlebar" data-tauri-drag-region>
    <div class="lights" aria-hidden="true" data-tauri-drag-region>
      {#if inPreview}<i></i><i></i><i></i>{/if}
    </div>
    <div class="title" data-tauri-drag-region>{title}</div>
  </div>
  {@render children()}
{/snippet}

{#if import.meta.env.DEV && inPreview}
  <div class="stage">
    <div class="window" class:settings style:width="{width}px" style:height={height ? `${height}px` : 'auto'}>{@render frame()}</div>
  </div>
{:else}
  <div class="window" class:settings>{@render frame()}</div>
{/if}

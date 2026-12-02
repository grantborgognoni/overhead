<script lang="ts">
  import '../app.css';
  import { onMount } from 'svelte';
  import { live } from '#lib/live.svelte.ts';

  let { children } = $props();

  onMount(() => {
    // Follow the system theme unless a preview asked for one.
    const media = matchMedia('(prefers-color-scheme: dark)');
    const follow = () => {
      if (!new URLSearchParams(location.search).get('theme')) document.documentElement.dataset.theme = media.matches ? 'dark' : 'light';
    };
    media.addEventListener('change', follow);
    live.start().catch((e) => console.error(e));
    return () => {
      media.removeEventListener('change', follow);
      live.stop();
    };
  });
</script>

{@render children()}

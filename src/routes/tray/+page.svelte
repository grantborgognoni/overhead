<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { emitTo } from '@tauri-apps/api/event';
  import { getCurrentWindow, LogicalSize } from '@tauri-apps/api/window';
  import Icon from '#lib/components/Icon.svelte';
  import { gb, heroTitle, message, sessionColor, waited } from '#lib/format.ts';
  import { combo, isImeKey } from '#lib/keys.ts';
  import { inPreview, inTauri, live } from '#lib/live.svelte.ts';
  import MenuBar from '#lib/preview/MenuBar.svelte';

  const view = $derived(live.view);
  let panel: HTMLElement | undefined = $state();

  onMount(() => {
    document.documentElement.classList.add('popover');
  });

  // The popover window is as tall as what it shows.
  $effect(() => {
    void view;
    if (!inTauri || !panel) return;
    void tick().then(() => getCurrentWindow().setSize(new LogicalSize(360, panel!.offsetHeight)));
  });

  // The popover has no toast, so a failed action shows as a line in it.
  let error = $state<string | null>(null);
  async function attempt(action: () => Promise<unknown>) {
    error = null;
    try {
      await action();
    } catch (e) {
      error = message(e);
    }
  }

  const pct = (bytes: number) => `${view ? (bytes / view.memory.total) * 100 : 0}%`;

  async function clear() {
    if (inTauri) await emitTo('main', 'open-clear');
    await live.open('main');
  }

  function keydown(e: KeyboardEvent) {
    if (isImeKey(e)) return;
    const k = combo(e);
    const run: Record<string, () => unknown> = {
      'mod+o': () => live.open('main'),
      'mod+,': () => live.open('settings'),
      'mod+q': () => live.quit(),
      escape: () => inTauri && getCurrentWindow().hide(),
    };
    if (run[k]) {
      e.preventDefault();
      void run[k]();
    }
  }
</script>

<svelte:window onkeydown={keydown} />
<svelte:head><title>Overhead</title></svelte:head>

{#snippet popover()}
  <div class="popover-panel" bind:this={panel}>
    {#if view}
      <div class="pop-hero">
        <div class="room-title">{heroTitle(view)}</div>
        <div class="pop-bar">
          {#each view.memory.sessions as bytes, i (i)}<span style:width={pct(bytes)} style:background={sessionColor(i)}></span>{/each}
          {#if view.memory.left_over}<span style:width={pct(view.memory.left_over)} style:background="var(--held)"></span>{/if}
          <span style:width={pct(view.memory.other)} style:background="var(--bar-other)"></span>
        </div>
      </div>
      {#if view.held.length || view.left_over.memory}
        <div class="pop-sep"></div>
        {#each view.held as h (h.id)}
          <div class="pop-row">
            <span class="pr1"><code>{h.command}</code>{#if h.session}{' · '}<span>{h.session.repo}</span>{/if}</span>
            <span class="pm">{waited(view.taken_at - h.since)}</span>
            <button class="btn small" aria-label="Run {h.command}{h.session ? ` in ${h.session.repo}` : ''} now" onclick={() => attempt(() => live.runNow(h.id))}>Run now</button>
          </div>
        {/each}
        {#if view.left_over.memory}
          <div class="pop-row">
            <span class="pr1">Leftover</span>
            <span class="pm">{gb(view.left_over.memory)}</span>
            <button class="btn small" aria-label="Clear left over" onclick={() => attempt(clear)}>Clear…</button>
          </div>
        {/if}
      {/if}
    {/if}
    <div class="pop-sep"></div>
    {#if error}<div class="pop-row pop-error" role="alert">{error}</div>{/if}
    <button class="menu-row" onclick={() => attempt(() => live.open('main'))}>Open Overhead<span class="k">⌘O</span></button>
    <button class="menu-row" onclick={() => attempt(() => live.open('timeline'))}>Timeline…</button>
    <button class="menu-row" onclick={() => attempt(() => live.open('settings'))}>Settings…<span class="k">⌘,</span></button>
    <button class="menu-row" onclick={() => attempt(() => live.quit())}>Quit Overhead<span class="k">⌘Q</span></button>
  </div>
{/snippet}

{#if import.meta.env.DEV && inPreview}
  <MenuBar label={view ? (view.full ? 'Full' : gb(view.memory.free)) : ''}>{@render popover()}</MenuBar>
{:else}
  {@render popover()}
{/if}

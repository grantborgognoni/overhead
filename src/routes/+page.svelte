<script lang="ts">
  import { onMount } from 'svelte';
  import { listen } from '@tauri-apps/api/event';
  import type { ClearSheet as Sheet, TargetKey } from '#lib/bindings.ts';
  import ClearSheet from '#lib/components/ClearSheet.svelte';
  import Hero from '#lib/components/Hero.svelte';
  import Icon from '#lib/components/Icon.svelte';
  import Sessions from '#lib/components/Sessions.svelte';
  import Window from '#lib/components/Window.svelte';
  import { categoryLabel, gb, message, repo, waited } from '#lib/format.ts';
  import { isImeKey } from '#lib/keys.ts';
  import { inTauri, live } from '#lib/live.svelte.ts';

  const view = $derived(live.view);
  const now = $derived(view?.taken_at ?? Date.now());
  let open = $state<string | null>(null);
  let sheet = $state<Sheet | null>(null);
  let toast = $state<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  const empty = $derived(
    view !== null && !view.sessions.length && !view.held.length && !view.paused.length && !view.left_over.memory,
  );

  function say(text: string) {
    toast = text;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast = null), 4000);
  }

  async function attempt(action: () => Promise<unknown>) {
    try {
      await action();
    } catch (e) {
      say(message(e));
    }
  }

  async function openClear() {
    await attempt(async () => (sheet = await live.clearSheet()));
  }

  async function clear(targets: TargetKey[], bytes: number) {
    sheet = null;
    await attempt(async () => {
      const done = await live.clear(targets, bytes);
      say(
        done.stopped === 0
          ? "Nothing was stopped."
          : `Cleared ${gb(done.freed)}.${done.failed ? ` ${done.failed} weren't stopped.` : ''}`,
      );
    });
  }

  if (import.meta.env.DEV) {
    void live.ready.then(() => live.preview?.prime({ session: (id) => (open = id), clear: () => void openClear(), toast: (text) => (toast = text) }));
  }

  onMount(() => {
    // The menu bar popover's Clear… opens the sheet here.
    const unlisten = inTauri ? listen('open-clear', () => void openClear()) : null;
    return () => void unlisten?.then((f) => f());
  });

  function keydown(e: KeyboardEvent) {
    if (sheet || isImeKey(e) || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const rows = [...document.querySelectorAll<HTMLElement>('.list button.row')];
      const at = rows.indexOf(document.activeElement as HTMLElement);
      const next = rows[e.key === 'ArrowDown' ? at + 1 : at < 0 ? rows.length - 1 : at - 1];
      if (next) {
        e.preventDefault();
        next.focus();
      }
    }
    if (e.key === 'Escape' && open) open = null;
  }
</script>

<svelte:window onkeydown={keydown} />

<Window title="Overhead" width={1080}>
  <!-- While the sheet is open, nothing behind it takes focus or clicks. -->
  <div class="behind" inert={sheet !== null}>
  <Hero {view} room={live.room} />
  {#if view?.paused.length}
    <div class="now" role="region" aria-label="Paused">
      <div class="now-head">Paused</div>
      {#each view.paused as p (p.id)}
        {@const what = `${categoryLabel[p.category]}${p.session ? ` in ${repo(p.session)}` : ''}`}
        <div class="now-row g">
          <div class="tile"><Icon name="pause" /></div>
          <div class="r1">{what} <span class="x">· {p.reason}</span></div>
          <div class="mem-c"><span class="num">{gb(p.memory)}</span></div>
          <div class="cpu-c"></div>
          <div class="act-c">
            <span class="btn-pair">
              <button class="btn small" aria-label="Resume the {what.toLowerCase()}" onclick={() => attempt(() => live.settle(p.id, false))}>Resume</button>
              <button class="btn small" aria-label="Stop the {what.toLowerCase()}" onclick={() => attempt(() => live.settle(p.id, true))}>Stop</button>
            </span>
          </div>
        </div>
      {/each}
    </div>
  {/if}
  <div class="list">
    {#if !view}
      <div class="sec g">
        <span style:grid-column="1 / 3">Sessions</span><span class="colname">Memory</span><span class="colname">CPU</span><span></span>
      </div>
      {#each [160, 210, 140] as w (w)}
        <div class="row g">
          <span class="dot" style:background="var(--skeleton)"></span>
          <div><div class="skel" style:width="{w}px" style:margin-bottom="7px"></div><div class="skel" style:width="{Math.round(w * 0.6)}px" style:height="8px"></div></div>
          <div class="mem-c"><div class="skel" style:width="96px"></div></div>
          <div class="cpu-c"><div class="skel" style:width="30px" style:margin-left="auto"></div></div>
          <span></span>
        </div>
      {/each}
    {:else if empty}
      <div class="empty-line">No Claude Code or Codex sessions running.</div>
    {:else}
      {#if view.held.length}
        <div class="sec g"><span style:grid-column="1 / 3">Waiting<span class="count">{view.held.length}</span></span></div>
        {#each view.held as h (h.id)}
          <div class="row g one">
            <div class="tile plain"><Icon name="clock" /></div>
            <div class="r1"><code>{h.command}</code>{#if h.session}{' '}<span class="x">· {h.session.repo}</span>{/if}</div>
            <div class="waited">{waited(now - h.since)}</div>
            <div class="act-c">
              <button class="btn small" aria-label="Run {h.command}{h.session ? ` in ${h.session.repo}` : ''} now" onclick={() => attempt(() => live.runNow(h.id))}>Run now</button>
            </div>
          </div>
        {/each}
      {/if}
      {#if view.left_over.memory}
        {@const lo = view.left_over}
        <div class="sec g">
          <span style:grid-column="1 / 3">Leftover</span><span></span><span></span>
          <span class="act-c"><button class="btn small" aria-label="Clear left over" onclick={openClear}>Clear…</button></span>
        </div>
        {#if lo.ended_sessions}
          <div class="row g one">
            <span class="lead-sq"></span>
            <div class="r1">{lo.ended_sessions} ended {lo.ended_sessions === 1 ? 'session' : 'sessions'}</div>
            <div class="mem-c"><span class="num">{gb(lo.ended_memory)}</span></div>
            <div class="cpu-c"></div><div></div>
          </div>
        {/if}
        {#each lo.idle as copies (copies.id)}
          <div class="row g one">
            <span class="lead-sq"></span>
            <div class="r1">Duplicate MCP servers <span class="x">· {copies.session.repo}, idle</span></div>
            <div class="mem-c"><span class="num">{gb(copies.memory)}</span></div>
            <div class="cpu-c"></div><div></div>
          </div>
        {/each}
      {/if}
      {#if view.sessions.length}
        <Sessions sessions={view.sessions} {now} bind:open />
      {/if}
    {/if}
  </div>
  </div>
  {#if sheet}
    <ClearSheet {sheet} {now} oncancel={() => (sheet = null)} onclear={clear} />
  {/if}
  {#if toast}<div class="hud" role="status">{toast}</div>{/if}
</Window>

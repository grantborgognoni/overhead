<script lang="ts">
  import { onMount } from 'svelte';
  import type { TimelineEvent, TimelineView } from '#lib/bindings.ts';
  import Window from '#lib/components/Window.svelte';
  import { categoryLabel, clock, gb, message, repo, sessionColor } from '#lib/format.ts';
  import { live } from '#lib/live.svelte.ts';

  let t = $state<TimelineView | null>(null);
  let failed = $state<string | null>(null);
  onMount(async () => {
    await live.ready;
    try {
      t = await live.timeline();
    } catch (e) {
      failed = message(e);
    }
  });

  const GB = 2 ** 30;
  const W = 704;
  const H = 200;
  const TOP = 10;

  // Named after the latest time memory ran out, when it did.
  const end = $derived(t?.events.findLast((e) => e.kind === 'full')?.at ?? null);
  const title = $derived(end === null ? 'Timeline' : `Timeline at ${clock(end)}`);

  const chart = $derived.by(() => {
    if (!t || t.times.length < 2) return null;
    const totalGb = t.total / GB;
    const step = Math.max(1, Math.round(totalGb / 4));
    const stacks = t.times.map((_, i) => t!.layers.reduce((n, l) => n + (l.values[i] ?? 0), 0) / GB);
    const maxY = Math.max(totalGb * 1.125, ...stacks);
    const n = t.times.length - 1;
    const x = (i: number) => (i / n) * W;
    const y = (v: number) => TOP + (1 - v / maxY) * (H - TOP);
    let base = t.times.map(() => 0);
    const paths = t.layers.map((layer, li) => {
      const top = layer.values.map((v, i) => base[i]! + v / GB);
      const line = top.map((v, i) => `${x(i)},${y(v)}`).join(' L');
      const back = base.map((_, i) => `${x(n - i)},${y(base[n - i]!)}`).join(' L');
      base = top;
      // A session keeps the color it has in the main window.
      const index = layer.session
        ? (live.view?.sessions.findIndex((s) => s.name.repo === layer.session!.repo && s.name.worktree === layer.session!.worktree) ?? -1)
        : -1;
      const color = layer.hot
        ? 'var(--red)'
        : layer.session
          ? sessionColor(index >= 0 ? index : t!.layers.length - li - 1)
          : 'var(--bar-other)';
      return { area: `M${line} L${back} Z`, line: `M${line}`, color, hot: layer.hot, label: layer.session ? repo(layer.session) : 'Other apps' };
    });
    const grid = Array.from({ length: Math.floor(totalGb / step) + 1 }, (_, i) => i * step);
    const first = t.times[0]!;
    const last = t.times[n]!;
    const ticks = Array.from({ length: 6 }, (_, i) => ({ at: (i / 5) * W, label: clock(first + ((last - first) * i) / 5) }));
    return { paths, grid, y, ticks, totalGb };
  });

  function text(e: TimelineEvent): { lead: string; command: string | null; tail: string } {
    switch (e.kind) {
      case 'started':
        return e.command
          ? { lead: `${repo(e.session)}: `, command: e.command, tail: ' started' }
          : { lead: `${repo(e.session)}: ${categoryLabel[e.category].toLowerCase()} started`, command: null, tail: '' };
      case 'paused':
        return { lead: `Paused ${repo(e.session)} `, command: e.command, tail: `: ${e.reason}.` };
      case 'full':
        return { lead: `Memory full. ${repo(e.session)} `, command: e.command ?? categoryLabel[e.category].toLowerCase(), tail: ` at ${gb(e.memory)}.` };
    }
  }
</script>

<Window {title} width={820}>
  {#if chart && t}
    <div class="tl-chart">
      <svg viewBox="-52 0 {W + 56} {H + 26}" role="img" aria-label="Memory by session">
        {#each chart.grid as v (v)}
          <line class="grid" x1="0" x2={W} y1={chart.y(v)} y2={chart.y(v)} />
          <text x="-8" y={chart.y(v) + 4} text-anchor="end" font-size="11" fill="var(--text-3)">{v} GB</text>
        {/each}
        {#each chart.paths as p, i (i)}
          {#if p.hot}
            <path d={p.area} fill={p.color} fill-opacity="0.22" />
            <path d={p.line} fill="none" stroke={p.color} stroke-width="2" />
          {:else}
            <path d={p.area} fill={p.color} />
          {/if}
        {/each}
        <line x1="0" x2={W} y1={chart.y(chart.totalGb)} y2={chart.y(chart.totalGb)} stroke="var(--text-2)" stroke-dasharray="3 4" />
        {#each chart.ticks as tick, i (i)}
          <text x={tick.at} y={H + 20} text-anchor={i === 0 ? 'start' : i === 5 ? 'end' : 'middle'} font-size="11" fill="var(--text-3)">{tick.label}</text>
        {/each}
      </svg>
    </div>
    <div class="tl-legend">
      {#each chart.paths.toReversed() as p, i (i)}<span class="k" style:--c={p.color}>{p.label}</span>{/each}
    </div>
    {#if t.events.length}
      <div class="events">
        {#each t.events as e, i (i)}
          {@const words = text(e)}
          <div class="ev" class:hot={e.kind === 'full'}>
            <span class="t">{clock(e.at, true)}</span>
            <span class="d">{words.lead}{#if words.command}<code>{words.command}</code>{/if}{words.tail}</span>
          </div>
        {/each}
      </div>
    {/if}
  {:else if t}
    <div class="empty-line">Nothing recorded yet.</div>
  {:else if failed}
    <div class="empty-line">Couldn't load the timeline: {failed}</div>
  {/if}
</Window>

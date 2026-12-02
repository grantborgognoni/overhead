<script lang="ts">
  import type { RoomNow, View } from '../bindings.ts';
  import { gb, heroTitle, sessionColor } from '../format.ts';

  let { view, room }: { view: View | null; room: RoomNow | null } = $props();

  const width = (bytes: number, total: number) => `${total ? (bytes / total) * 100 : 0}%`;
  const sessions = $derived(view?.memory.sessions.reduce((a, b) => a + b, 0) ?? 0);
</script>

<div class="hero">
  {#if view}
    {@const m = view.memory}
    {#if view.full}<span class="pip" aria-hidden="true"></span>{/if}
    <h1 class="room-title">{heroTitle(view)}</h1>
    <div class="mem">
      <div class="mem-bar" role="img" aria-label="Memory by session">
        {#each m.sessions as bytes, i (i)}
          <span style:width={width(bytes, m.total)} style:background={sessionColor(i)} title="{view.sessions[i]?.name.repo} {gb(bytes)}"></span>
        {/each}
        {#if m.left_over}<span class="held" style:width={width(m.left_over, m.total)}></span>{/if}
        <span class="other" style:width={width(m.other, m.total)}></span>
        <span class="free"></span>
      </div>
      <div class="mem-legend">
        {#if m.sessions.length}<span class="k sess">Sessions <b>{gb(sessions)}</b></span>{/if}
        {#if m.left_over}<span class="k" style:--c="var(--held)">Leftover <b>{gb(m.left_over)}</b></span>{/if}
        <span class="k" style:--c="var(--bar-other)">Other apps <b>{gb(m.other)}</b></span>
        <span class="k" style:--c="var(--bar-free)">Free <b>{gb(m.free)}</b></span>
      </div>
    </div>
  {:else if room}
    <h1 class="room-title">{gb(room.available)} free</h1>
    <div class="mem">
      <div class="mem-bar"><span class="used" style:width={width(room.total - room.available, room.total)}></span></div>
    </div>
  {/if}
</div>

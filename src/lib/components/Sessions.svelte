<script lang="ts">
  import type { SessionRow } from '../bindings.ts';
  import { categoryLabel, gb, percent, sessionColor, sessionLine } from '../format.ts';
  import Icon from './Icon.svelte';

  let { sessions, now, open = $bindable(null) }: { sessions: SessionRow[]; now: number; open?: string | null } = $props();

  const largest = $derived(Math.max(1, ...sessions.map((s) => s.memory)));
</script>

<div class="sec g">
  <span style:grid-column="1 / 3">Sessions<span class="count">{sessions.length}</span></span>
  <span class="colname">Memory</span>
  <span class="colname">CPU</span>
  <span></span>
</div>
{#each sessions as s, i (s.id)}
  {@const expanded = open === s.id}
  {#snippet row()}
    <button class="row g" aria-expanded={expanded} onclick={() => (open = expanded ? null : s.id)}>
      <span class="dot" style:background={sessionColor(i)}></span>
      <div>
        <div class="n1">{s.name.repo}{#if s.title ?? s.name.worktree}{' '}<span class="wt">{s.title ?? s.name.worktree}</span>{/if}</div>
        <div class="n2">{sessionLine(s, now)}</div>
      </div>
      <div class="mem-c">
        <span class="track"><span style:width="{(s.memory / largest) * 100}%" style:background={sessionColor(i)}></span></span>
        <span class="num">{gb(s.memory)}</span>
      </div>
      <div class="cpu-c">{percent(s.cpu_percent)}</div>
      <div class="act-c chev"><Icon name={expanded ? 'chevD' : 'chevR'} /></div>
    </button>
  {/snippet}
  {#if expanded}
    <div class="open-card">
      {@render row()}
      {#each s.groups as group (group.category)}
        <div class="proc g">
          <span></span>
          <div class="pn">
            <span class="cat">{categoryLabel[group.category]}</span>
            <span class="what">{group.names.join(', ')}{#if group.ports.length}{' '}<span class="x">port {group.ports.join(', ')}</span>{/if}</span>
          </div>
          <div class="mem-c"><span class="num">{gb(group.memory)}</span></div>
          <div class="cpu-c">{percent(group.cpu_percent)}</div>
          <div></div>
        </div>
      {/each}
    </div>
  {:else}
    {@render row()}
  {/if}
{/each}

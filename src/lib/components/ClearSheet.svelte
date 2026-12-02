<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import type { ClearSheet, TargetKey } from '../bindings.ts';
  import { ago, gb, itemLabel, span } from '../format.ts';
  import { groupCheck, groupMemory, initial, itemId, targets, toggleGroup, toggleItem, total } from '../selection.ts';
  import Check from './Check.svelte';

  let {
    sheet,
    now,
    oncancel,
    onclear,
  }: { sheet: ClearSheet; now: number; oncancel: () => void; onclear: (targets: TargetKey[], bytes: number) => void } = $props();

  // The sheet is fixed while it's open; picks start from it once.
  let picks = $state(untrack(() => initial(sheet)));
  const bytes = $derived(total(sheet, picks));
  let dialog: HTMLElement | undefined = $state();

  // Focus starts on the sheet itself, so no button is the default and Tab
  // moves through the sheet in order.
  onMount(() => dialog?.focus());

  function keydown(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      oncancel();
    }
    // Return never clears, even with Clear focused. Space or a click does.
    if (e.key === 'Enter' && e.target instanceof HTMLElement && e.target.dataset.clear !== undefined) e.preventDefault();
  }

  function when(g: ClearSheet['groups'][number]): string {
    if (!g.alive) return g.ended_at === null ? 'ended' : `ended ${ago(now - g.ended_at * 1000)}`;
    return g.idle_since === null ? '' : `idle ${span(now - g.idle_since)}`;
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" onclick={oncancel} onkeydown={keydown}></div>
<div class="sheet" role="dialog" aria-modal="true" aria-labelledby="clear-title" tabindex="-1" bind:this={dialog} onkeydown={keydown}>
  <div class="sheet-head"><h2 id="clear-title">Clear {gb(bytes)}</h2></div>
  <div class="sheet-body">
    {#each sheet.groups as g, gi (gi)}
      {@const check = groupCheck(sheet, picks, gi)}
      {@const mem = groupMemory(sheet, picks, gi)}
      {@const note = when(g)}
      <button class="grp" role="checkbox" aria-checked={check === 'mixed' ? 'mixed' : check === 'on'} onclick={() => (picks = toggleGroup(sheet, picks, gi))}>
        <Check state={check} />
        <div class="gl">
          {g.name.repo}{#if g.name.worktree}{' '}<span class="x">{g.name.worktree}</span>{/if}{#if note}{' '}<span class="x">· {note}</span>{/if}
        </div>
        <div class="gm" class:dim={!mem.picked}>{gb(mem.bytes)}</div>
      </button>
      {#each g.items as item, ii (ii)}
        {@const on = picks.has(itemId(gi, ii))}
        <button class="item" class:off={!on} role="checkbox" aria-checked={on} disabled={item.foreign} onclick={() => (picks = toggleItem(sheet, picks, gi, ii))}>
          <Check state={on ? 'on' : 'off'} />
          <div>
            {itemLabel(item)}{item.count > 1 ? ` × ${item.count}` : ''}{#if item.port !== null}<span class="i2">port {item.port}</span>{/if}{#if item.foreign}<span class="i2">· owned by another user</span>{/if}
          </div>
          <div class="m">{gb(item.memory)}</div>
        </button>
      {/each}
    {/each}
  </div>
  <div class="sheet-foot">
    <span class="spacer"></span>
    <button class="btn" onclick={oncancel}>Cancel</button>
    <button class="btn danger" data-clear disabled={bytes === 0} aria-label="Clear {gb(bytes)}" onclick={() => onclear(targets(sheet, picks), bytes)}>Clear</button>
  </div>
</div>

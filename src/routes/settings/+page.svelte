<script lang="ts">
  import { onMount } from 'svelte';
  import type { Change, SettingsView } from '#lib/bindings.ts';
  import Icon from '#lib/components/Icon.svelte';
  import Window from '#lib/components/Window.svelte';
  import { live } from '#lib/live.svelte.ts';

  let s = $state<SettingsView | null>(null);
  let error = $state<string | null>(null);

  onMount(async () => {
    await live.ready;
    s = await live.settings();
  });

  async function change(c: Change, select?: HTMLSelectElement) {
    try {
      s = await live.change(c);
      error = null;
    } catch (e) {
      error = (e as { message?: string }).message ?? String(e);
      // The menu shows what's saved, not the choice that failed.
      if (select && s) select.value = String(s.keep_free);
    }
  }

  // The hook can also be added or removed outside Overhead.
  $effect(() => {
    const holding = live.view?.holding;
    if (s && holding !== undefined && holding !== s.holding) void live.settings().then((v) => (s = v));
  });
</script>

{#snippet toggle(label: string, on: boolean, setting: 'holding' | 'pause_runaways' | 'open_at_login')}
  <div class="pref">
    <div id="pref-{setting}">{label}</div>
    <button class="toggle" class:on role="switch" aria-checked={on} aria-labelledby="pref-{setting}" onclick={() => change({ setting, value: !on })}></button>
  </div>
{/snippet}

<Window title="Settings" width={440} settings>
  <div class="prefs">
    {#if s}
      <div class="card">
        {@render toggle('Make heavy commands wait for memory', s.holding, 'holding')}
        <div class="pref">
          <label for="keep-free">Keep free</label>
          <span class="select">
            <select id="keep-free" value={s.keep_free} onchange={(e) => change({ setting: 'keep_free', value: Number(e.currentTarget.value) }, e.currentTarget)}>
              {#each s.keep_free_options as bytes (bytes)}<option value={bytes}>{bytes / 2 ** 30} GB</option>{/each}
            </select>
            <Icon name="updown" />
          </span>
        </div>
        {@render toggle('Pause runaways', s.pause_runaways, 'pause_runaways')}
        {@render toggle('Open at login', s.open_at_login, 'open_at_login')}
      </div>
      {#if error}<p class="pref-error" role="alert">{error}</p>{/if}
    {/if}
  </div>
</Window>

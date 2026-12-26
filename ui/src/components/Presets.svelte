<script lang="ts">
  import type { App } from '../lib/state.svelte';
  import type { Preset } from '../lib/types';

  let { app }: { app: App } = $props();

  const PRESETS: { value: Exclude<Preset, 'custom'>; name: string }[] = [
    { value: 'meshOnly', name: 'Mesh only' },
    { value: 'hidingSpots', name: 'Mesh + hiding spots' },
    { value: 'full', name: 'Full' },
  ];
  const MEANING: Record<Preset, string> = {
    meshOnly: 'Areas and the connections between them, without analysis. The quickest.',
    hidingSpots: 'Also finds places to hide and to snipe from.',
    full: 'Everything nav_generate does in the game, visibility included. The slowest.',
    custom: 'Some values under Advanced belong to no preset. Choosing a preset replaces them.',
  };
</script>

<div role="radiogroup" aria-labelledby="preset">
  <h3 id="preset">Preset</h3>
  <div class="choices">
    {#each PRESETS as { value, name } (value)}
      <label>
        <input type="radio" name="preset" checked={app.preset === value} onchange={() => app.setPreset(value)} />
        {name}
      </label>
    {/each}
    {#if app.preset === 'custom'}
      <label><input type="radio" name="preset" checked />Custom</label>
    {/if}
  </div>
  <p class="small muted">{MEANING[app.preset]}</p>
</div>

<style>
  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: 0 24px;
    margin: 4px 0 2px;
  }

  label {
    display: flex;
    align-items: center;
    gap: 7px;
    height: var(--control);
  }
</style>

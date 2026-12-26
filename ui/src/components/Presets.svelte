<script lang="ts">
  import type { App } from '../lib/state.svelte';
  import type { Preset } from '../lib/types';

  let { app }: { app: App } = $props();

  const PRESETS: { value: Exclude<Preset, 'custom'>; name: string }[] = [
    { value: 'gmod', name: 'Same as GMod' },
    { value: 'meshOnly', name: 'Mesh only' },
    { value: 'full', name: 'Full' },
  ];
  const MEANING: Record<Preset, string> = {
    gmod: "What GMod's nav_generate writes: the mesh, hiding spots and visibility.",
    meshOnly: 'Areas and connections only. The quickest. GMod will say the mesh needs nav_analyze.',
    full: 'Adds sniper spots and encounter spots, as GMod does with nav_quicksave 0. The slowest.',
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
  <p class="small muted meaning">{MEANING[app.preset]}</p>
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

  .meaning {
    text-wrap: pretty;
  }
</style>

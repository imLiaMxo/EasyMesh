<script lang="ts">
  import type { App } from '../lib/state.svelte';
  import type { SaveTo } from '../lib/types';
  import PathText from './PathText.svelte';

  let { app }: { app: App } = $props();

  const folder = $derived(typeof app.saveTo === 'object' ? app.saveTo.folder : null);
</script>

<div>
  <h3 id="save-to">Save to</h3>
  <div class="choice">
    <select
      aria-labelledby="save-to"
      value={folder === null ? app.saveTo : 'folder'}
      onchange={(e) => app.setSaveTo(e.currentTarget.value === 'folder' ? { folder: folder! } : (e.currentTarget.value as SaveTo))}
    >
      <option value="gameMaps">garrysmod/maps</option>
      <option value="besideMap">Next to the map</option>
      {#if folder !== null}<option value="folder">Chosen folder</option>{/if}
    </select>
    <button class="text" onclick={() => app.chooseSaveFolder()}>Choose folder…</button>
  </div>
  {#if app.savePath}
    <PathText text={app.savePath} />
  {:else}
    <p class="muted">{app.selected ? 'There is no path for this choice.' : 'The path is shown once a map is chosen.'}</p>
  {/if}
  <p class="small muted">A file that is already there is kept as a dated copy.</p>
</div>

<style>
  .choice {
    display: flex;
    gap: 4px;
    margin: 6px 0;
  }

  select {
    width: 180px;
  }
</style>

<script lang="ts">
  import type { App } from '../lib/state.svelte';
  import Details from './Details.svelte';

  let { app }: { app: App } = $props();
</script>

<div class="missing">
  <h2>Garry's Mod was not found.</h2>
  <p>Choose the GarrysMod folder inside your Steam library.</p>
  <button disabled={app.busy} onclick={() => app.changeGameFolder()}>Choose folder…</button>
  {#if app.session.lookedIn.length > 0}
    <div class="places">
      <Details line="Where I looked">
        <ul>
          {#each app.session.lookedIn as place, at (at)}<li>{#each place.split(/(?<=[\\/])/) as part, i (i)}{part}<wbr />{/each}</li>{/each}
        </ul>
      </Details>
    </div>
  {/if}
  <p class="muted note">You can still open a map file with Browse.</p>
</div>

<style>
  .missing {
    padding: 10px var(--indent);
  }

  button {
    margin: 12px 0;
  }

  ul {
    list-style: none;
    font-size: 12px;
    line-height: 18px;
  }

  li + li {
    margin-top: 4px;
  }

  .note {
    margin-top: 12px;
  }
</style>

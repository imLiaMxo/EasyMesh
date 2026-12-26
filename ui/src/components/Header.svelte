<script lang="ts">
  import type { App } from '../lib/state.svelte';
  import type { Theme } from '../lib/types';
  import PathText from './PathText.svelte';

  let { app }: { app: App } = $props();

  const THEMES: Record<Theme, string> = { system: 'System', light: 'Light', dark: 'Dark' };
</script>

<header>
  <h1>EasyMesh</h1>
  <div class="folder">
    {#if app.session.gameFolder}
      <span class="muted label">Game folder</span>
      <PathText text={app.session.gameFolder} />
    {:else if app.opened && !app.loading}
      <span class="muted">No game folder</span>
    {/if}
    {#if app.session.gameFolder}
      <button class="text" disabled={app.busy} onclick={() => app.changeGameFolder()}>Change</button>
    {/if}
  </div>
  <button class="text" disabled={app.starting} title="Switch between System, Light and Dark" onclick={() => app.cycleTheme()}>
    Theme: {THEMES[app.theme]}
  </button>
</header>

<style>
  header {
    display: flex;
    align-items: center;
    height: 44px;
    padding: 0 15px 0 var(--indent);
    border-bottom: 1px solid var(--rule);
  }

  h1 {
    flex: none;
    /* Up to where the right column's text starts. */
    width: 303px;
  }

  .folder {
    flex: 1;
    display: flex;
    align-items: center;
    min-width: 0;
    margin-right: 16px;
  }

  .label {
    flex: none;
    margin-right: 8px;
  }

  @media (max-width: 820px) {
    .label {
      display: none;
    }
  }

  .folder button {
    flex: none;
    margin-left: 4px;
  }
</style>

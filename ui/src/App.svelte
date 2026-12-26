<script lang="ts">
  import { tick } from 'svelte';
  import Advanced from './components/Advanced.svelte';
  import FirstRun from './components/FirstRun.svelte';
  import Header from './components/Header.svelte';
  import MapPicker from './components/MapPicker.svelte';
  import Presets from './components/Presets.svelte';
  import Result from './components/Result.svelte';
  import RunBar from './components/RunBar.svelte';
  import SaveTo from './components/SaveTo.svelte';
  import { fileSize } from './lib/format';
  import { isReloadKey, takesText } from './lib/page';
  import { STAGE_NAMES } from './lib/stages';
  import type { App } from './lib/state.svelte';

  let { app }: { app: App } = $props();

  let heading = $state<HTMLElement>();
  let work = $state<HTMLElement>();
  let runBar = $state<HTMLElement>();
  const showsResult = $derived(app.phase === 'done' || app.phase === 'error');

  $effect(() => {
    document.documentElement.dataset.theme = app.theme;
  });

  // The button that was pressed goes away when the phase changes. Whoever uses
  // the keyboard should not have to start again from the top of the window.
  $effect.pre(() => {
    void app.phase;
    if (!work?.contains(document.activeElement)) return;
    void tick().then(() => {
      if (document.activeElement !== document.body) return;
      if (showsResult) heading?.focus();
      else runBar?.querySelector<HTMLElement>('button:last-of-type')?.focus();
    });
  });

  function onkeydown(event: KeyboardEvent) {
    if (!isReloadKey(event)) return;
    event.preventDefault();
    void app.refresh();
  }

  function oncontextmenu(event: MouseEvent) {
    // It has Reload in it.
    if (!takesText(event.target)) event.preventDefault();
  }

  const spoken = $derived.by(() => {
    if (app.running) return app.progress ? STAGE_NAMES[app.progress.stage] : 'Starting';
    if (app.phase === 'done') return 'Done';
    return app.error?.message ?? (app.loadCancelled ? 'Loading was cancelled.' : app.notice);
  });
</script>

<svelte:window onpagehide={() => void app.flush()} {onkeydown} {oncontextmenu} />

<div class="window">
  <Header {app} />
  {#if app.trouble}
    <div class="trouble">
      <p role="alert">{app.trouble}</p>
      <button class="text" onclick={() => (app.trouble = '')}>Dismiss</button>
    </div>
  {/if}
  <main>
    <section class="maps" aria-label="Map">
      <MapPicker {app}>
        {#snippet instead()}
          <FirstRun {app} />
        {/snippet}
      </MapPicker>
    </section>

    <section class="work" bind:this={work} aria-label="Options and result">
      <header>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <h2 bind:this={heading} tabindex="-1">{app.selected?.name ?? 'No map selected'}</h2>
        {#if app.selected}
          <span class="muted from">{app.selected.group}{app.selected.size ? ` · ${fileSize(app.selected.size)}` : ''}</span>
        {/if}
      </header>

      {#if showsResult}
        <Result {app} />
      {:else}
        <div class="options">
          <fieldset disabled={app.running || app.starting}>
            <Presets {app} />
            <Advanced {app} />
            <SaveTo {app} />
          </fieldset>
        </div>
      {/if}

      <div bind:this={runBar}><RunBar {app} /></div>
    </section>
  </main>
  <div class="spoken" role="status">{spoken}</div>
</div>

<style>
  .window {
    display: flex;
    flex-direction: column;
    height: 100%;
  }

  .trouble {
    display: flex;
    align-items: baseline;
    gap: 16px;
    padding: 5px 15px 5px var(--indent);
    border-bottom: 1px solid var(--rule);
  }

  .trouble p {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    user-select: text;
  }

  main {
    flex: 1;
    display: grid;
    grid-template-columns: 300px minmax(0, 1fr);
    min-height: 0;
  }

  section {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  .maps {
    border-right: 1px solid var(--rule);
  }

  .work > header {
    display: flex;
    align-items: baseline;
    gap: 10px;
    height: 45px;
    padding: 14px var(--gutter) 0;
  }

  h2 {
    flex: none;
    max-width: 70%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 15px;
  }

  h2:focus {
    outline: none;
  }

  .from {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .options {
    flex: 1;
    min-height: 0;
    padding: 6px var(--gutter) 20px;
    overflow: auto;
    scrollbar-width: thin;
  }

  fieldset {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 18px;
  }
</style>

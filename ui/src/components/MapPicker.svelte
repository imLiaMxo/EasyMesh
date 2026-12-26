<script lang="ts">
  import { tick, untrack, type Snippet } from 'svelte';
  import { count } from '../lib/format';
  import { buildRows, filterMaps, nextMap, windowOf } from '../lib/maps';
  import type { App } from '../lib/state.svelte';
  import Details from './Details.svelte';

  /** `instead` takes the place of the list when there is no game folder. */
  let { app, instead }: { app: App; instead: Snippet } = $props();

  const ROW = 26;

  let filter = $state('');
  /** Where the arrow keys are. Enter selects it. */
  let active = $state<number | null>(null);
  let list = $state<HTMLElement>();
  let height = $state(0);
  let scrollTop = $state(0);

  const rows = $derived(buildRows(filterMaps(app.maps, filter)));
  const range = $derived(windowOf(rows.length, ROW, scrollTop, height));
  const mapCount = $derived(rows.filter((row) => row.kind === 'map').length);
  const missing = $derived(app.opened && !app.loading && app.session.gameFolder === null);
  const activeRow = $derived(rows.findIndex((row) => row.kind === 'map' && row.map.id === active));
  const activeDrawn = $derived(activeRow >= range.start && activeRow < range.end);
  const activeInSight = $derived(activeRow >= 0 && (activeRow + 1) * ROW > scrollTop && activeRow * ROW < scrollTop + height);

  // Whatever selects a map, the arrow keys go on from it and it is in sight. The
  // list goes away while maps are read or none match, and comes back at its top.
  $effect(() => {
    const id = app.selected?.id ?? null;
    const shown = list;
    untrack(() => {
      active = id;
      if (!shown) return;
      if (id !== null) reveal(id);
      scrollTop = shown.scrollTop;
    });
  });

  const topOf = (drawn: number) => `${(range.start + drawn) * ROW}px`;

  function reveal(id: number) {
    if (!list) return;
    const at = rows.findIndex((row) => row.kind === 'map' && row.map.id === id);
    if (at < 0) return;
    // The first map of a group brings its heading along.
    const top = (rows[at - 1]?.kind === 'group' ? at - 1 : at) * ROW;
    if (top < list.scrollTop) list.scrollTop = top;
    else if ((at + 1) * ROW > list.scrollTop + list.clientHeight) list.scrollTop = (at + 1) * ROW - list.clientHeight;
  }

  function move(step: number) {
    active = nextMap(rows, active, step);
    if (active !== null) reveal(active);
  }

  function choose() {
    const id = active !== null && rows.some((r) => r.kind === 'map' && r.map.id === active) ? active : nextMap(rows, null, 0);
    if (id !== null) void app.select(id);
  }

  function filtered() {
    active = null;
    if (list) list.scrollTop = 0;
    if (filter !== '' || !app.selected) return;
    // Back to the whole list, so back to the selected map in it.
    active = app.selected.id;
    void tick().then(() => active !== null && reveal(active));
  }

  function onSearchKey(event: KeyboardEvent) {
    if (event.key === 'Enter') choose();
    else if (event.key === 'ArrowDown') {
      list?.focus();
      move(active === null ? 0 : 1);
    } else if (event.key === 'Escape') {
      filter = '';
      filtered();
    } else return;
    event.preventDefault();
  }

  function onListKey(event: KeyboardEvent) {
    const page = Math.max(1, Math.floor(height / ROW) - 1);
    const steps: Record<string, number> = {
      ArrowDown: 1, ArrowUp: -1, PageDown: page, PageUp: -page, Home: -Infinity, End: Infinity,
    };
    const step = steps[event.key];
    if (step !== undefined) move(step);
    else if (event.key === 'Enter' || event.key === ' ') choose();
    else return;
    event.preventDefault();
  }
</script>

<div class="tools">
  <input
    type="search"
    placeholder="Search installed maps"
    aria-label="Search installed maps"
    spellcheck="false"
    disabled={app.running}
    bind:value={filter}
    oninput={filtered}
    onkeydown={onSearchKey}
  />
  <div class="buttons">
    <button class="text" disabled={app.busy} onclick={() => app.browse()}>Browse…</button>
    <button class="text" disabled={app.busy} onclick={() => app.refresh()}>Refresh</button>
  </div>
</div>

{#if missing}{@render instead()}{/if}

{#if app.loading}
  <p class="message muted">
    {#if app.opening}
      Reading {app.opening.name} · {count(Math.min(app.opening.index + 1, app.opening.total))} of {count(app.opening.total)}
    {:else}
      Looking for Garry's Mod
    {/if}
  </p>
  <div class="cancel">
    <button class="text" disabled={app.cancelling} onclick={() => app.cancel()}>{app.cancelling ? 'Cancelling' : 'Cancel'}</button>
  </div>
{:else if app.maps.length === 0}
  {#if !app.opened}
    <p class="message">{app.loadCancelled ? 'Loading was cancelled.' : 'The maps could not be read.'}</p>
    <p class="message second muted">Use Refresh to try again, or Browse to open a map file.</p>
  {:else if !missing}
    <p class="message">No maps were found.</p>
    <p class="message second muted">Maps in the game's folder, addons and workshop are listed here. Use Browse to open a map file.</p>
  {/if}
{:else if rows.length === 0}
  <p class="message muted">No map name contains “{filter.trim()}”.</p>
{:else}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    class={['list', { locked: app.running, unmarked: !activeInSight }]}
    role="listbox"
    aria-label="Maps"
    aria-disabled={app.running}
    aria-activedescendant={activeDrawn ? `map-${active}` : undefined}
    tabindex="0"
    bind:this={list}
    bind:clientHeight={height}
    onscroll={() => (scrollTop = list?.scrollTop ?? 0)}
    onkeydown={onListKey}
  >
    <div class="all" role="presentation" style:height="{rows.length * ROW}px">
      {#each rows.slice(range.start, range.end) as row, i (row.kind === 'map' ? row.map.id : row.title)}
        {#if row.kind === 'group'}
          <div class="group muted" role="presentation" style:top={topOf(i)} title={row.title}>{row.title}</div>
        {:else}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div
            class={['map', { active: row.map.id === active, selected: row.map.id === app.selected?.id }]}
            id="map-{row.map.id}"
            role="option"
            tabindex="-1"
            aria-setsize={mapCount}
            aria-posinset={row.place}
            aria-selected={row.map.id === app.selected?.id}
            style:top={topOf(i)}
            onclick={() => app.select(row.map.id)}
          >
            <span class="name" title={row.map.name}>{row.map.name}</span>
            {#if row.map.nav}<span class="nav">{row.map.nav}</span>{/if}
          </div>
        {/if}
      {/each}
    </div>
  </div>
{/if}

{#if app.warnings.length > 0 && !app.loading}
  <div class="warnings small">
    <Details line={app.warnings.length === 1 ? '1 warning' : `${app.warnings.length} warnings`}>
      {#each app.warnings as warning, i (i)}<p>{warning}</p>{/each}
    </Details>
  </div>
{/if}

<style>
  .tools {
    padding: 12px 12px 6px;
  }

  input {
    width: 100%;
  }

  .buttons {
    display: flex;
    margin-top: 4px;
  }

  .message {
    padding: 8px var(--indent) 0;
    overflow-wrap: anywhere;
  }

  .cancel {
    padding: 2px 12px;
  }

  .message.second {
    padding-top: 4px;
  }

  .list {
    flex: 1;
    min-height: 0;
    border-top: 1px solid var(--rule);
    overflow-y: auto;
    scrollbar-width: thin;
  }

  .list:focus-visible {
    outline: none;
  }

  /* The ring is around the row the keys are on, or the list while that is not in sight. */
  .list.unmarked:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .list.locked {
    opacity: 0.5;
  }

  .all {
    position: relative;
  }

  .group,
  .map {
    position: absolute;
    right: 0;
    left: 0;
    height: 26px;
    line-height: 26px;
    white-space: nowrap;
  }

  .group {
    padding: 3px var(--indent) 0;
    overflow: hidden;
    text-overflow: ellipsis;
    font-size: 12px;
    font-weight: 600;
  }

  .map {
    display: flex;
    gap: 12px;
    margin: 0 8px;
    padding: 0 13px;
    border-radius: 4px;
  }

  .list:not(.locked) .map:not(.selected):hover {
    background: var(--hover);
  }

  .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nav {
    font-size: 12px;
    color: var(--muted);
  }

  .list .map.selected {
    background: var(--accent-fill);
    color: #ffffff;
  }

  .selected .nav {
    color: inherit;
  }

  .list:focus-visible .map.active {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .list:focus-visible .map.active.selected {
    outline-color: #ffffff;
    outline-width: 1px;
    outline-offset: -3px;
  }

  .warnings {
    margin-top: auto;
    padding: 6px var(--indent);
    border-top: 1px solid var(--rule);
  }
</style>

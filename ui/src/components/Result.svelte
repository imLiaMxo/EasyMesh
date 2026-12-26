<script lang="ts">
  import { count, duration, fileNameOf } from '../lib/format';
  import type { App } from '../lib/state.svelte';
  import type { Summary } from '../lib/types';
  import Details from './Details.svelte';
  import PathText from './PathText.svelte';
  import Preview from './Preview.svelte';

  let { app }: { app: App } = $props();

  const summary = $derived(app.summary);
  const canUseAllGround = $derived(app.error?.kind === 'noSpawn' || app.error?.kind === 'spawnWithoutGround');

  function counts(summary: Summary) {
    const parts = [`Done in ${duration(summary.seconds)}`, count(summary.areas, 'area'), count(summary.connections, 'connection')];
    if (summary.ladders > 0) parts.push(count(summary.ladders, 'ladder'));
    if (summary.hidingSpots > 0) parts.push(count(summary.hidingSpots, 'hiding spot'));
    if (summary.visibility) parts.push('visibility computed');
    return parts;
  }

  /** `Solid props: 812 static, 22 dynamic`, naming only the kinds there are. */
  function solidProps([fixed, dynamic, loose]: Summary['props']) {
    const kinds = [[fixed, 'static'], [dynamic, 'dynamic'], [loose, 'loose']] as const;
    const parts = kinds.filter(([n]) => n > 0).map(([n, kind]) => `${count(n)} ${kind}`);
    return parts.length > 0 ? `Solid props: ${parts.join(', ')}` : 'No solid props';
  }

  function skipped(models: Summary['skipped']) {
    const total = count(models.reduce((sum, model) => sum + model.count, 0), 'prop');
    const reasons = new Set(models.map((model) => model.reason));
    return `${total} skipped${reasons.size === 1 ? `: ${models[0]!.reason}` : ''}`;
  }
</script>

{#if app.error}
  <div class="lines error">
    <p>{app.error.message}</p>
    {#if canUseAllGround}
      <button disabled={app.blocked !== null} onclick={() => app.generateFromAllGround()}>Generate from all walkable ground</button>
    {/if}
  </div>
{:else if summary}
  <div class="lines">
    <p>{#each counts(summary) as part, i (i)}{i > 0 ? ' · ' : ''}<span class="part">{part}</span>{/each}</p>
    <div class="saved">
      <span class="label">Saved to</span>
      <PathText text={summary.savedTo} />
      <button class="text" onclick={() => app.openFolder(summary.savedTo)}>Open folder</button>
    </div>
    <div class="rest">
      {#if summary.backup}<p>Previous file kept as {fileNameOf(summary.backup)}</p>{/if}
      {#if summary.startedFrom}<p>Started from {summary.startedFrom} (the map has no info_player_start)</p>{/if}
      {#if summary.seedAll}<p>Started from all walkable ground. This stays on under Advanced, Start from.</p>{/if}
      {#if summary.removedAreas > 0}<p>{count(summary.removedAreas, 'tiny area')} removed</p>{/if}
      <p>{solidProps(summary.props)}</p>
      {#if summary.skipped.length > 0}
        <Details line={skipped(summary.skipped)}>
          <table>
            <thead><tr><th>Model</th><th>Reason</th><th class="number">Count</th></tr></thead>
            <tbody>
              {#each summary.skipped as { model, reason, count: n }, i (i)}
                <tr><td>{model}</td><td>{reason}</td><td class="number">{count(n)}</td></tr>
              {/each}
            </tbody>
          </table>
        </Details>
      {/if}
      {#if summary.warnings.length === 1}
        <p>{summary.warnings[0]}</p>
      {:else if summary.warnings.length > 1}
        <Details line="{summary.warnings.length} warnings">
          {#each summary.warnings as warning, i (i)}<p>{warning}</p>{/each}
        </Details>
      {/if}
    </div>
  </div>
  <Preview areas={summary.preview} theme={app.theme} />
{/if}

<style>
  .lines {
    flex: none;
    max-height: 60%;
    padding: 0 var(--gutter) 12px;
    overflow: auto;
    scrollbar-width: thin;
    user-select: text;
  }

  .error {
    flex: 1;
    max-height: none;
  }

  .error button {
    margin-top: 12px;
  }

  /* A line ends between two of these, not within one. */
  .part {
    white-space: nowrap;
  }

  .saved {
    display: flex;
    align-items: center;
  }

  .label {
    flex: none;
    margin-right: 4px;
  }

  .saved button {
    flex: none;
    margin-left: 4px;
  }

  .rest {
    color: var(--muted);
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
    line-height: 18px;
  }

  th {
    font-weight: 600;
    text-align: left;
  }

  th,
  td {
    padding: 2px 12px 2px 0;
    border-bottom: 1px solid var(--rule);
    vertical-align: top;
  }

  .number {
    padding-right: 4px;
    text-align: right;
  }
</style>

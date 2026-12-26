<script lang="ts">
  import { duration } from '../lib/format';
  import { STAGE_NAMES, progressCount } from '../lib/stages';
  import type { App } from '../lib/state.svelte';

  let { app }: { app: App } = $props();

  let now = $state(performance.now());
  $effect(() => {
    if (!app.running) return;
    now = performance.now();
    const timer = setInterval(() => (now = performance.now()), 200);
    return () => clearInterval(timer);
  });

  // Generate and Cancel take each other's place, so the second click of a double
  // click could undo the first.
  const start = (event: MouseEvent) => event.detail < 2 && app.generate();
  const stop = (event: MouseEvent) => event.detail < 2 && app.cancel();

  const line = $derived.by(() => {
    const parts = app.progress ? [STAGE_NAMES[app.progress.stage], progressCount(app.progress)] : ['Starting'];
    return [...parts, duration((now - app.startedAt) / 1000)].filter(Boolean).join(' · ');
  });
  const share = $derived(app.progress?.total ? Math.min(1, app.progress.current / app.progress.total) : null);
</script>

<footer>
  {#if app.running}
    <div
      class={['progress', { unknown: share === null }]}
      role="progressbar"
      aria-label="Progress"
      aria-valuemin="0"
      aria-valuemax="100"
      aria-valuenow={share === null ? undefined : Math.round(share * 100)}
    >
      <div style:width={share === null ? null : `${share * 100}%`}></div>
    </div>
    <span class="line">{line}</span>
    <button disabled={app.cancelling} onclick={stop}>{app.cancelling ? 'Cancelling' : 'Cancel'}</button>
  {:else if app.phase === 'idle'}
    <span class="line muted">{app.blocked ?? app.notice}</span>
    <button class="primary" disabled={app.blocked !== null} onclick={start}>Generate</button>
  {:else}
    <button class="text back" onclick={() => app.backToOptions()}>Back to options</button>
    <span class="line muted">{app.blocked ?? ''}</span>
    <button disabled={app.blocked !== null} onclick={start}>Generate again</button>
  {/if}
</footer>

<style>
  footer {
    position: relative;
    display: flex;
    align-items: center;
    gap: 16px;
    height: 52px;
    padding: 0 var(--gutter);
    border-top: 1px solid var(--rule);
  }

  .line {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  button {
    min-width: 104px;
  }

  .back {
    min-width: 0;
    margin-left: -9px;
  }

  .progress {
    position: absolute;
    top: -1px;
    right: 0;
    left: 0;
    height: 2px;
    overflow: hidden;
    background: var(--rule);
  }

  .progress div {
    height: 100%;
    background: var(--accent);
  }

  .unknown div {
    width: 25%;
    animation: pass 1.6s linear infinite;
  }

  @keyframes pass {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(400%);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .unknown div {
      width: 100%;
      opacity: 0.5;
      animation: none;
    }
  }
</style>

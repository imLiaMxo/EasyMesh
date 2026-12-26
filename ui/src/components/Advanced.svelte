<script lang="ts">
  import { GROUPS } from '../lib/fields';
  import { defaultOf, isDefault, type OptionKey } from '../lib/options';
  import type { App } from '../lib/state.svelte';
  import NumberField from './NumberField.svelte';

  let { app }: { app: App } = $props();

  const cores = navigator.hardwareConcurrency || 8;
  /** The machine's threads, and the chosen number if it is from another machine. */
  const threadChoices = $derived(
    [...new Set([...Array.from({ length: cores }, (_, i) => i + 1), app.options.threads])].filter((n) => n > 0).sort((a, b) => a - b),
  );

  const changed = $derived((Object.keys(app.options) as OptionKey[]).filter((key) => !isDefault(app.options, key)).length);

  function defaultText(key: OptionKey) {
    const value = defaultOf(key);
    if (key === 'threads') return 'automatic';
    return typeof value === 'boolean' ? (value ? 'on' : 'off') : String(value);
  }
</script>

{#snippet mark(key: OptionKey)}
  {#if !isDefault(app.options, key)}<span class="mark small">Default: {defaultText(key)}</span>{/if}
{/snippet}

<details>
  <summary>
    <h3>Advanced</h3>
    {#if app.preset === 'custom'}
      <span class="small muted">{changed === 1 ? '1 value' : `${changed} values`} changed</span>
    {/if}
  </summary>

  <div class="groups">
    {#each GROUPS as group (group.title)}
      <section aria-label={group.title}>
        <h4>{group.title}</h4>
        {#if group.note}<p class="small muted note">{group.note}</p>{/if}
        {#each group.fields as field (field.key)}
          <div class="row">
            {#if field.kind === 'switch'}
              <label class={['switch', { changed: !isDefault(app.options, field.key) }]}>
                <input
                  type="checkbox"
                  checked={app.options[field.key]}
                  disabled={field.needsHidingSpots && !app.options.hidingSpots}
                  onchange={(e) => app.setOption(field.key, e.currentTarget.checked)}
                />
                {field.label}
              </label>
            {:else}
              <label class={['name', { changed: !isDefault(app.options, field.key) }]} for="option-{field.key}">{field.label}</label>
              {#if field.kind === 'number'}
                <NumberField
                  id="option-{field.key}"
                  value={app.options[field.key]}
                  invalid={field.key in app.problems}
                  onchange={(value) => app.setOption(field.key, value)}
                />
                <span class="small muted">{field.meaning}</span>
              {:else}
                <select
                  id="option-threads"
                  value={app.options.threads}
                  onchange={(e) => app.setOption('threads', Number(e.currentTarget.value))}
                >
                  <option value={0}>Automatic</option>
                  {#each threadChoices as n (n)}<option value={n}>{n}</option>{/each}
                </select>
              {/if}
            {/if}
            {@render mark(field.key)}
          </div>
          {#if app.problems[field.key]}
            <p class={['small problem', { 'under-number': field.kind === 'number' }]} id="problem-{field.key}">{app.problems[field.key]}</p>
          {/if}
        {/each}
      </section>
    {/each}
    <button disabled={changed === 0} onclick={() => app.resetOptions()}>Reset to defaults</button>
  </div>
</details>

<style>
  h3 {
    display: inline;
  }

  summary span {
    margin-left: 8px;
  }

  .groups {
    display: grid;
    gap: 18px;
    justify-items: start;
    padding: 12px 0 4px 14px;
  }

  section {
    width: 100%;
  }

  h4 {
    margin: 0 0 4px;
    padding-bottom: 4px;
    border-bottom: 1px solid var(--rule);
    font-weight: 600;
  }

  .note {
    margin: 6px 0 2px;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 32px;
  }

  .name {
    flex: none;
    width: 164px;
  }

  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: var(--control);
  }

  .mark {
    margin-left: auto;
    flex: none;
  }

  .changed {
    font-weight: 600;
  }

  .problem {
    padding-bottom: 6px;
  }

  .problem.under-number {
    padding-left: 172px;
  }
</style>

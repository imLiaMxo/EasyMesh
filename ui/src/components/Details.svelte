<script lang="ts">
  import type { Snippet } from 'svelte';

  /** One line that opens to say more. */
  let { line, children }: { line: string; children: Snippet } = $props();
</script>

<details>
  <summary>{line}</summary>
  <div class="more">{@render children()}</div>
</details>

<style>
  .more {
    max-height: 132px;
    margin: 4px 0 6px;
    padding-left: 14px;
    overflow: auto;
    scrollbar-width: thin;
    overflow-wrap: anywhere;
    user-select: text;
  }
</style>

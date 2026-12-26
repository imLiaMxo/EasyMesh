<script lang="ts">
  import { fitMiddle } from '../lib/format';

  /** A path that gives up its middle when there is no room for all of it. */
  let { text }: { text: string } = $props();

  let width = $state(0);
  let element = $state<HTMLElement>();
  const ruler = document.createElement('canvas').getContext('2d')!;

  const shown = $derived.by(() => {
    if (!element || width === 0) return text;
    ruler.font = getComputedStyle(element).font;
    return fitMiddle(text, width, (t) => ruler.measureText(t).width);
  });
</script>

<!-- The whole text is there unseen, so that the element asks for the room it wants. -->
<span class="path" title={text} bind:this={element} bind:clientWidth={width}>
  <span class="whole" aria-hidden="true">{text}</span>
  <span class="shown">{shown}</span>
</span>

<style>
  .path {
    position: relative;
    display: inline-block;
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
    white-space: nowrap;
    vertical-align: bottom;
  }

  .whole {
    visibility: hidden;
    /* Room for rounding, or a path that just fits would be cut. */
    padding-right: 1px;
  }

  .shown {
    position: absolute;
    left: 0;
    user-select: text;
  }
</style>

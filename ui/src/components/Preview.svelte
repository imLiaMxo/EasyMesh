<script lang="ts">
  import { COLOURS, CROUCH_COLOUR, STAIRS_COLOUR, draw } from '../lib/draw';
  import { count } from '../lib/format';
  import { CROUCH, STAIRS, fit, hitTest, pan, prepare, toWorld, zoomAt, type View } from '../lib/preview';
  import type { AreaRect, Theme } from '../lib/types';

  let { areas, theme }: { areas: AreaRect[]; theme: Theme } = $props();

  const MARGIN = 16;
  const KEY_PAN = 40;
  /** Pixels per unit. Close enough in that the smallest area fills a good part of the canvas. */
  const CLOSEST = 8;

  let canvas = $state<HTMLCanvasElement>();
  let width = $state(0);
  let height = $state(0);
  let view = $state.raw<View>({ scale: 1, x: 0, y: 0 });
  /** Until someone moves it, the view keeps fitting the canvas as that changes size. */
  let moved = $state(false);
  let pointer = $state.raw<[number, number] | null>(null);
  let dragging = $state(false);
  let systemDark = $state(0);
  /** Differs between monitors, so it changes when the window is moved to another. */
  let ratio = $state(window.devicePixelRatio || 1);

  /** Too narrow for the whole legend beside the readout. */
  const narrow = $derived(width < 540);

  const mesh = $derived(prepare(areas));
  const fitted = $derived(fit(mesh.bounds, width, height, MARGIN));
  const shownView = $derived(moved ? view : fitted);
  const hovered = $derived(pointer && !dragging ? hitTest(mesh, ...toWorld(shownView, ...pointer)) : null);

  const readout = $derived.by(() => {
    if (!hovered) return '';
    const size = `${count(hovered.x1 - hovered.x0)} × ${count(hovered.y1 - hovered.y0)} units`;
    const kind = hovered.flags & STAIRS ? ', stairs' : hovered.flags & CROUCH ? ', crouch' : '';
    return `${size}, height ${heightText(hovered.z)}${kind}`;
  });

  $effect(() => {
    const dark = matchMedia('(prefers-color-scheme: dark)');
    const changed = () => systemDark++;
    dark.addEventListener('change', changed);
    return () => dark.removeEventListener('change', changed);
  });

  $effect(() => {
    const same = matchMedia(`(resolution: ${ratio}dppx)`);
    const changed = () => (ratio = window.devicePixelRatio || 1);
    same.addEventListener('change', changed);
    return () => same.removeEventListener('change', changed);
  });

  // Several changes before the next frame make one drawing.
  $effect(() => {
    void theme;
    void systemDark;
    const [target, w, h] = [canvas, width, height];
    const [what, from] = [mesh, shownView];
    const area = hovered;
    const density = ratio;
    if (!target || w === 0 || h === 0) return;
    const frame = requestAnimationFrame(() => {
      const [pixelsX, pixelsY] = [Math.round(w * density), Math.round(h * density)];
      if (target.width !== pixelsX || target.height !== pixelsY) [target.width, target.height] = [pixelsX, pixelsY];
      draw(target, what, from, density, area);
    });
    return () => cancelAnimationFrame(frame);
  });

  const heightText = (z: number) => count(z).replace('-', '−').replace('−0', '0');

  function show(next: View) {
    view = next;
    moved = true;
  }

  const zoom = (x: number, y: number, factor: number) =>
    show(zoomAt(shownView, x, y, factor, Math.min(fitted.scale / 2, CLOSEST), CLOSEST));

  function onwheel(event: WheelEvent) {
    event.preventDefault();
    // Some mice report lines and not pixels.
    const distance = event.deltaY * (event.deltaMode === 1 ? 33 : 1);
    zoom(event.offsetX, event.offsetY, Math.exp(-distance * 0.002));
  }

  function onpointerdown(event: PointerEvent) {
    if (event.button !== 0) return;
    canvas?.setPointerCapture(event.pointerId);
    dragging = true;
  }

  function onpointermove(event: PointerEvent) {
    if (dragging && pointer) show(pan(shownView, event.offsetX - pointer[0], event.offsetY - pointer[1]));
    pointer = [event.offsetX, event.offsetY];
  }

  function onkeydown(event: KeyboardEvent) {
    const pans: Record<string, [number, number]> = {
      ArrowLeft: [KEY_PAN, 0], ArrowRight: [-KEY_PAN, 0], ArrowUp: [0, KEY_PAN], ArrowDown: [0, -KEY_PAN],
    };
    const by = pans[event.key];
    if (by) show(pan(shownView, ...by));
    else if (event.key === '+' || event.key === '=') zoom(width / 2, height / 2, 1.25);
    else if (event.key === '-') zoom(width / 2, height / 2, 0.8);
    else if (event.key === '0') moved = false;
    else return;
    event.preventDefault();
  }
</script>

<div class="view" bind:clientWidth={width} bind:clientHeight={height}>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_no_interactive_element_to_noninteractive_role -->
  <canvas
    bind:this={canvas}
    class={{ dragging }}
    role="img"
    aria-label="The mesh from above. Arrow keys move, plus and minus zoom, zero fits."
    title=""
    tabindex="0"
    {onwheel}
    {onpointerdown}
    {onpointermove}
    onpointerup={() => (dragging = false)}
    onpointercancel={() => (dragging = false)}
    onpointerleave={() => (pointer = null)}
    ondblclick={() => (moved = false)}
    {onkeydown}
  ></canvas>
</div>
<div class={['legend small muted', { narrow }]}>
  <span>{count(mesh.areas.length, 'area')}</span>
  {#if !narrow || !readout}{@render keys()}{/if}
  <span class="readout">{readout}</span>
</div>

{#snippet keys()}
  <span class="key">
    Height {heightText(mesh.low)}
    <svg width={narrow ? 48 : 72} height="8" viewBox="0 0 72 8" preserveAspectRatio="none" aria-hidden="true">
      {#each COLOURS as colour, i (i)}<rect x={i * 3} width="3" height="8" fill={colour} />{/each}
    </svg>
    {heightText(mesh.high)}
  </span>
  {#if mesh.hasStairs}<span class="key"><i style:background={STAIRS_COLOUR}></i>Stairs</span>{/if}
  {#if mesh.hasCrouch}<span class="key"><i style:background={CROUCH_COLOUR}></i>Crouch</span>{/if}
{/snippet}

<style>
  .view {
    flex: 1;
    min-height: 0;
    border-top: 1px solid var(--rule);
    background: var(--canvas);
    overflow: hidden;
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
    outline: none;
    touch-action: none;
  }

  canvas.dragging {
    cursor: grabbing;
  }

  .view:has(:focus-visible) {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .legend {
    flex: none;
    display: flex;
    align-items: center;
    gap: 16px;
    height: 30px;
    padding: 0 var(--gutter);
    border-top: 1px solid var(--rule);
    white-space: nowrap;
  }

  .narrow {
    gap: 12px;
  }

  .key {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  i {
    width: 8px;
    height: 8px;
  }

  .readout {
    margin-left: auto;
    color: var(--text);
  }
</style>

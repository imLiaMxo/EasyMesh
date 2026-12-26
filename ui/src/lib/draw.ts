// Draws the preview, straight into the canvas's pixels. Areas are upright
// rectangles, and filling tens of thousands of them like this takes less than
// half the time of a call to the canvas for each. Edges are on whole pixels, so
// areas that touch have no seam between them.

import { CROUCH, STAIRS, type PreparedMesh, type View } from './preview';
import type { AreaRect } from './types';

type Rgb = [number, number, number];

/** Low, middle and high ground: a dull blue that warms to sand. */
const RAMP: Rgb[] = [[62, 86, 112], [122, 147, 150], [221, 190, 132]];
const STAIRS_TINT: Rgb = [140, 98, 168];
const CROUCH_TINT: Rgb = [186, 92, 84];
const TINT = 0.75;
const LINE: Rgb = [16, 22, 28];
const LINE_STRENGTH = 0.38;

export const LEVELS = 24;

const mix = (a: Rgb, b: Rgb, t: number) => a.map((v, i) => Math.round(v + (b[i]! - v) * t)) as Rgb;
const css = ([r, g, b]: Rgb) => `rgb(${r} ${g} ${b})`;

function ramp(t: number): Rgb {
  const at = Math.min(0.9999, Math.max(0, t)) * (RAMP.length - 1);
  const i = Math.floor(at);
  return mix(RAMP[i]!, RAMP[i + 1]!, at - i);
}

const levelColours = Array.from({ length: LEVELS }, (_, i) => ramp(i / (LEVELS - 1)));
export const COLOURS = levelColours.map(css);

/** A colour as it lies in an ImageData, on machines that put the low byte first. */
const pixel = ([r, g, b]: Rgb) => ((255 << 24) | (b << 16) | (g << 8) | r) >>> 0;

/** The fill and the line for each level. A line is a darker shade of its own area. */
const paints = (colours: Rgb[]) => colours.map((c) => ({ fill: pixel(c), line: pixel(mix(c, LINE, LINE_STRENGTH)) }));
const GROUND = paints(levelColours);
const ON_STAIRS = paints(levelColours.map((c) => mix(c, STAIRS_TINT, TINT)));
const CROUCHED = paints(levelColours.map((c) => mix(c, CROUCH_TINT, TINT)));
export const STAIRS_COLOUR = css(STAIRS_TINT);
export const CROUCH_COLOUR = css(CROUCH_TINT);

/** An area gets a line around it once its short side is this many pixels. */
const LINE_FROM = 3;

/** Draws into `width` by `height` device pixels, `ratio` of them to a pixel of the view. */
export function paintMesh(pixels: Uint32Array, width: number, height: number, mesh: PreparedMesh, view: View, ratio: number) {
  const scale = view.scale * ratio;
  const span = mesh.high - mesh.low || 1;
  pixels.fill(0);

  const fill = (left: number, top: number, right: number, bottom: number, colour: number) => {
    const from = Math.max(0, left);
    const to = Math.min(width, right);
    if (from >= to) return;
    for (let y = Math.max(0, top); y < Math.min(height, bottom); y++) {
      pixels.fill(colour, y * width + from, y * width + to);
    }
  };

  for (const area of mesh.areas) {
    const left = Math.round((area.x0 - view.x) * scale);
    const top = Math.round((view.y - area.y1) * scale);
    if (left >= width || top >= height) continue;
    const right = Math.max(left + 1, Math.round((area.x1 - view.x) * scale));
    const bottom = Math.max(top + 1, Math.round((view.y - area.y0) * scale));
    if (right <= 0 || bottom <= 0) continue;

    const level = Math.round(((area.z - mesh.low) / span) * (LEVELS - 1));
    const colours = (area.flags & STAIRS ? ON_STAIRS : area.flags & CROUCH ? CROUCHED : GROUND)[level]!;
    // The line is along the top and left, inside the area. The neighbours close
    // the other sides, so none is drawn over and none is twice as thick.
    const edge = Math.min(right - left, bottom - top) >= LINE_FROM * ratio ? 1 : 0;
    if (edge) {
      fill(left, top, right, top + 1, colours.line);
      fill(left, top + 1, left + 1, bottom, colours.line);
    }
    fill(left + edge, top + edge, right, bottom, colours.fill);
  }
}

let image: ImageData | undefined;

export function draw(canvas: HTMLCanvasElement, mesh: PreparedMesh, view: View, ratio: number, hovered: AreaRect | null) {
  const { width, height } = canvas;
  const context = canvas.getContext('2d')!;
  if (image?.width !== width || image.height !== height) image = context.createImageData(width, height);
  paintMesh(new Uint32Array(image.data.buffer), width, height, mesh, view, ratio);
  context.putImageData(image, 0, 0);

  if (!hovered) return;
  const scale = view.scale * ratio;
  context.lineWidth = Math.max(1, Math.round(1.5 * ratio));
  context.strokeStyle = getComputedStyle(canvas).color;
  context.strokeRect(
    Math.round((hovered.x0 - view.x) * scale),
    Math.round((view.y - hovered.y1) * scale),
    (hovered.x1 - hovered.x0) * scale,
    (hovered.y1 - hovered.y0) * scale,
  );
}

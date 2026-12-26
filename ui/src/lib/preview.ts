// The arithmetic behind the preview. World x goes right, world y goes up.

import type { AreaRect } from './types';

/** Area flags in the file. */
export const CROUCH = 0x1;
export const STAIRS = 0x1000;

export interface Bounds { x0: number; y0: number; x1: number; y1: number }

/** Pixels per unit, and the world position at the canvas's top left. */
export interface View { scale: number; x: number; y: number }

export function fit(bounds: Bounds, width: number, height: number, margin: number): View {
  const w = Math.max(1, bounds.x1 - bounds.x0);
  const h = Math.max(1, bounds.y1 - bounds.y0);
  const roomX = Math.max(1, width - margin * 2);
  const roomY = Math.max(1, height - margin * 2);
  const scale = Math.min(roomX / w, roomY / h);
  return {
    scale,
    x: (bounds.x0 + bounds.x1) / 2 - width / scale / 2,
    y: (bounds.y0 + bounds.y1) / 2 + height / scale / 2,
  };
}

export const toScreen = (view: View, wx: number, wy: number): [number, number] => [
  (wx - view.x) * view.scale,
  (view.y - wy) * view.scale,
];

export const toWorld = (view: View, px: number, py: number): [number, number] => [
  view.x + px / view.scale,
  view.y - py / view.scale,
];

/** Zooms so that what is under the pointer stays there. */
export function zoomAt(view: View, px: number, py: number, factor: number, min: number, max: number): View {
  const scale = Math.min(max, Math.max(min, view.scale * factor));
  const [wx, wy] = toWorld(view, px, py);
  return { scale, x: wx - px / scale, y: wy + py / scale };
}

export const pan = (view: View, dx: number, dy: number): View => ({
  scale: view.scale,
  x: view.x - dx / view.scale,
  y: view.y + dy / view.scale,
});

export function boundsOf(areas: AreaRect[]): Bounds {
  if (areas.length === 0) return { x0: 0, y0: 0, x1: 0, y1: 0 };
  const bounds = { x0: Infinity, y0: Infinity, x1: -Infinity, y1: -Infinity };
  for (const area of areas) {
    bounds.x0 = Math.min(bounds.x0, area.x0);
    bounds.y0 = Math.min(bounds.y0, area.y0);
    bounds.x1 = Math.max(bounds.x1, area.x1);
    bounds.y1 = Math.max(bounds.y1, area.y1);
  }
  return bounds;
}

export interface PreparedMesh {
  /** From low to high, so that drawing them in order shows what is on top. */
  areas: AreaRect[];
  bounds: Bounds;
  low: number;
  high: number;
  hasStairs: boolean;
  hasCrouch: boolean;
}

export function prepare(rects: AreaRect[]): PreparedMesh {
  const areas = [...rects].sort((a, b) => a.z - b.z);
  return {
    areas,
    bounds: boundsOf(areas),
    low: areas[0]?.z ?? 0,
    high: areas[areas.length - 1]?.z ?? 0,
    hasStairs: areas.some((area) => area.flags & STAIRS),
    hasCrouch: areas.some((area) => area.flags & CROUCH),
  };
}

/** The highest area over a world position. */
export function hitTest(mesh: PreparedMesh, wx: number, wy: number): AreaRect | null {
  for (let i = mesh.areas.length - 1; i >= 0; i--) {
    const area = mesh.areas[i]!;
    if (wx >= area.x0 && wx <= area.x1 && wy >= area.y0 && wy <= area.y1) return area;
  }
  return null;
}

// Makes a mesh that looks like one from a real map, for the mock backend: a
// walled block of rooms and corridors around a yard of uneven ground, a raised
// walkway over part of it, and stairs between the levels.

import { CROUCH, STAIRS } from './preview';
import type { AreaRect } from './types';

const STEP = 25;
const COLUMNS = 240;
const ROWS = 168;

interface Cell { z: number; flags: number }
type Grid = (Cell | null)[];

/** Numbers from 0 to 1, the same ones for the same seed. */
function randomFrom(seed: number) {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** At least as many areas as asked for, as copies of the map side by side. */
export function mockMesh(atLeast = 0): AreaRect[] {
  const one = oneMap(7);
  const copies = Math.max(1, Math.ceil(atLeast / one.length));
  const across = Math.ceil(Math.sqrt(copies));
  return Array.from({ length: copies }, (_, i) => {
    const dx = (i % across) * COLUMNS * STEP;
    const dy = Math.floor(i / across) * ROWS * STEP;
    return one.map((area) => ({ ...area, x0: area.x0 + dx, x1: area.x1 + dx, y0: area.y0 + dy, y1: area.y1 + dy }));
  }).flat();
}

function oneMap(seed: number): AreaRect[] {
  const random = randomFrom(seed);
  const pick = (low: number, high: number) => low + Math.floor(random() * (high - low + 1));
  const ground: Grid = new Array(COLUMNS * ROWS).fill(null);
  const upper: Grid = new Array(COLUMNS * ROWS).fill(null);

  const fill = (grid: Grid, x: number, y: number, w: number, h: number, cell: Cell | null) => {
    for (let row = Math.max(0, y); row < Math.min(ROWS, y + h); row++) {
      for (let column = Math.max(0, x); column < Math.min(COLUMNS, x + w); column++) {
        grid[row * COLUMNS + column] = cell;
      }
    }
  };

  // Steps from one height to another, along x or y.
  const stairs = (grid: Grid, x: number, y: number, w: number, h: number, from: number, to: number, alongX: boolean) => {
    const steps = Math.floor((alongX ? w : h) / 2);
    for (let i = 0; i < steps; i++) {
      const z = from + ((to - from) * (i + 0.5)) / steps;
      const cell = { z: Math.round(z), flags: STAIRS };
      if (alongX) fill(grid, x + i * 2, y, 2, h, cell);
      else fill(grid, x, y + i * 2, w, 2, cell);
    }
  };

  // The yard: ground that rises to the north-east, in flat patches.
  const waves = Array.from({ length: 5 }, () => [random() * 0.09, random() * 0.09, random() * 6, 14 + random() * 14]);
  const yard = { x: 74, y: 44, w: 92, h: 74 };
  for (let y = yard.y; y < yard.y + yard.h; y++) {
    for (let x = yard.x; x < yard.x + yard.w; x++) {
      const bump = waves.reduce((sum, [fx, fy, phase, size]) => sum + Math.sin(x * fx! + y * fy! + phase!) * size!, 0);
      const z = Math.round((bump + (x - yard.x) * 0.5 - (y - yard.y) * 0.3) / 4) * 4;
      ground[y * COLUMNS + x] = { z: Math.max(-96, Math.min(72, z)), flags: 0 };
    }
  }

  // Corridors around it, then rooms along them, each a size that fits its place.
  const floor = (z: number): Cell => ({ z, flags: 0 });
  fill(ground, 62, 34, 116, 8, floor(0));
  fill(ground, 62, 120, 116, 8, floor(0));
  fill(ground, 62, 34, 8, 94, floor(0));
  fill(ground, 170, 34, 8, 94, floor(0));

  const furnish = (x: number, y: number, w: number, h: number) => {
    for (let i = Math.floor((w * h) / 40); i > 0; i--) {
      const cw = pick(1, 4);
      const ch = pick(1, 4);
      const cx = pick(x + 2, x + w - cw - 2);
      const cy = pick(y + 2, y + h - ch - 2);
      // A crate low enough to stand on, a table to crawl under, or a pillar.
      const kind = random();
      fill(ground, cx, cy, cw, ch, null);
      if (kind < 0.3 && cw > 1 && ch > 1) {
        const z = ground[(cy - 1) * COLUMNS + cx]?.z ?? 0;
        fill(ground, cx, cy, cw, ch, kind < 0.12 ? { z, flags: CROUCH } : floor(z + 40));
      }
    }
  };

  const heights = [0, 0, 0, -64, 64, 128];
  const rooms = (across: boolean, from: number, to: number, near: number, far: number, wall: number) => {
    let at = from;
    while (at < to - 12) {
      const size = Math.min(to - at, pick(16, 34));
      const depth = pick(Math.floor((far - near) * 0.6), far - near) - 6;
      const z = heights[pick(0, heights.length - 1)]!;
      const start = wall < near ? near + 6 : far - 6 - depth;
      const [x, y, w, h] = across ? [at, start, size - 2, depth] : [start, at, depth, size - 2];
      fill(ground, x, y, w, h, floor(z));
      furnish(x, y, w, h);
      // The doorway, with steps when the room is higher or lower.
      const door = at + pick(3, size - 9);
      const near0 = wall < near;
      const [dx, dy, dw, dh] = across ? [door, near0 ? near : far - 6, 5, 6] : [near0 ? near : far - 6, door, 6, 5];
      if (z === 0) fill(ground, dx, dy, dw, dh, floor(0));
      else stairs(ground, dx, dy, dw, dh, near0 ? 0 : z, near0 ? z : 0, !across);
      at += size;
    }
  };
  rooms(true, 40, 200, 128, 158, 120);
  rooms(true, 40, 200, 4, 34, 42);
  rooms(false, 36, 126, 178, 226, 170);
  rooms(false, 36, 126, 8, 62, 70);

  // Gates from the corridors into the yard, and things standing in it.
  for (const x of [92, 118, 146]) {
    fill(ground, x, 42, 6, 2, floor(0));
    fill(ground, x, 118, 6, 2, floor(0));
  }
  for (const y of [60, 94]) {
    fill(ground, 70, y, 4, 6, floor(0));
    fill(ground, 166, y, 4, 6, floor(0));
  }
  furnish(yard.x, yard.y, yard.w, yard.h);
  fill(ground, 100, 66, 22, 18, null);
  fill(ground, 102, 68, 18, 14, floor(8));
  fill(ground, 109, 82, 5, 2, floor(8));

  // The walkway above the yard, and the roof it leads to.
  fill(upper, 74, 88, 92, 4, floor(256));
  fill(upper, 130, 52, 4, 40, floor(256));
  fill(upper, 126, 46, 32, 16, floor(256));
  fill(upper, 134, 50, 3, 5, null);
  fill(upper, 148, 53, 4, 4, null);
  stairs(upper, 78, 92, 4, 24, 256, 0, false);

  return [...merge(ground), ...merge(upper)];
}

/** Covers the grid with rectangles, each of one height. */
function merge(grid: Grid): AreaRect[] {
  const areas: AreaRect[] = [];
  const used = new Uint8Array(grid.length);
  const LONGEST = 50;
  for (let y = 0; y < ROWS; y++) {
    for (let x = 0; x < COLUMNS; x++) {
      const cell = grid[y * COLUMNS + x];
      if (!cell || used[y * COLUMNS + x]) continue;
      const same = (cx: number, cy: number) => {
        const other = cx < COLUMNS && cy < ROWS ? grid[cy * COLUMNS + cx] : null;
        return !!other && !used[cy * COLUMNS + cx] && other.z === cell.z && other.flags === cell.flags;
      };
      let w = 1;
      while (w < LONGEST && same(x + w, y)) w++;
      let h = 1;
      const rowFits = (cy: number) => {
        for (let cx = x; cx < x + w; cx++) if (!same(cx, cy)) return false;
        return true;
      };
      while (h < LONGEST && rowFits(y + h)) h++;
      for (let cy = y; cy < y + h; cy++) used.fill(1, cy * COLUMNS + x, cy * COLUMNS + x + w);
      areas.push({
        x0: (x - COLUMNS / 2) * STEP,
        y0: (y - ROWS / 2) * STEP,
        x1: (x + w - COLUMNS / 2) * STEP,
        y1: (y + h - ROWS / 2) * STEP,
        z: cell.z,
        flags: cell.flags,
      });
    }
  }
  return areas;
}

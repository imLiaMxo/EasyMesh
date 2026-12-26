import { describe, expect, it } from 'vitest';
import { CROUCH, STAIRS, boundsOf, fit, hitTest, pan, prepare, toScreen, toWorld, zoomAt } from './preview';
import type { AreaRect } from './types';

const rect = (x0: number, y0: number, x1: number, y1: number, z = 0, flags = 0): AreaRect => ({ x0, y0, x1, y1, z, flags });

describe('fit', () => {
  const bounds = { x0: -1000, y0: -500, x1: 1000, y1: 500 };
  it('centres the bounds and leaves a margin', () => {
    const view = fit(bounds, 600, 400, 20);
    expect(view.scale).toBeCloseTo(560 / 2000);
    expect(toScreen(view, 0, 0)).toEqual([300, 200]);
  });
  it('puts north at the top', () => {
    const view = fit(bounds, 600, 400, 20);
    expect(toScreen(view, 0, 500)[1]).toBeLessThan(toScreen(view, 0, -500)[1]);
  });
  it('copes with bounds and canvases of no size', () => {
    expect(Number.isFinite(fit({ x0: 5, y0: 5, x1: 5, y1: 5 }, 600, 400, 20).scale)).toBe(true);
    expect(fit(bounds, 0, 0, 20).scale).toBeGreaterThan(0);
  });
});

it('converts to the screen and back', () => {
  const view = { scale: 0.37, x: -120, y: 900 };
  const [wx, wy] = toWorld(view, ...toScreen(view, 33, -44));
  expect(wx).toBeCloseTo(33);
  expect(wy).toBeCloseTo(-44);
});

it('zooms about the pointer, within limits', () => {
  const view = { scale: 0.5, x: 0, y: 0 };
  const before = toWorld(view, 210, 90);
  const zoomed = zoomAt(view, 210, 90, 2, 0.1, 4);
  expect(zoomed.scale).toBe(1);
  const after = toWorld(zoomed, 210, 90);
  expect(after[0]).toBeCloseTo(before[0]);
  expect(after[1]).toBeCloseTo(before[1]);
  expect(zoomAt(view, 0, 0, 1000, 0.1, 4).scale).toBe(4);
  expect(zoomAt(view, 0, 0, 0.0001, 0.1, 4).scale).toBe(0.1);
});

it('pans with the pointer', () => {
  const view = { scale: 0.5, x: 0, y: 0 };
  const [x, y] = toScreen(pan(view, 30, -12), 0, 0);
  expect([x, y]).toEqual([30, -12]);
});

describe('prepared areas', () => {
  const areas = [rect(0, 0, 100, 100, 200), rect(0, 0, 300, 300, 0), rect(400, 0, 500, 50, 100, STAIRS), rect(400, 60, 500, 90, 100, CROUCH)];
  const mesh = prepare(areas);

  it('knows its extent and heights', () => {
    expect(boundsOf(areas)).toEqual({ x0: 0, y0: 0, x1: 500, y1: 300 });
    expect([mesh.low, mesh.high]).toEqual([0, 200]);
    expect([mesh.hasStairs, mesh.hasCrouch]).toEqual([true, true]);
  });
  it('finds the highest area under a point', () => {
    expect(hitTest(mesh, 50, 50)?.z).toBe(200);
    expect(hitTest(mesh, 200, 200)?.z).toBe(0);
    expect(hitTest(mesh, 350, 200)).toBeNull();
  });
  it('is ordered from low to high', () => {
    const heights = mesh.areas.map((a) => a.z);
    expect(heights).toEqual([...heights].sort((a, b) => a - b));
  });
  it('accepts an empty mesh', () => {
    const empty = prepare([]);
    expect(empty.areas).toEqual([]);
    expect(hitTest(empty, 0, 0)).toBeNull();
  });
});

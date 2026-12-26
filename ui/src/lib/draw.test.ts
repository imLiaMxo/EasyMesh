import { expect, it } from 'vitest';
import { paintMesh } from './draw';
import { STAIRS, prepare } from './preview';

const rect = (x0: number, y0: number, x1: number, y1: number, z: number, flags = 0) => ({ x0, y0, x1, y1, z, flags });
const view = { scale: 1, x: 0, y: 20 };

function paint(areas: ReturnType<typeof rect>[], at = view) {
  const pixels = new Uint32Array(20 * 20).fill(7);
  paintMesh(pixels, 20, 20, prepare(areas), at, 1);
  return (x: number, y: number) => pixels[y * 20 + x]!;
}

it('clears what was there and fills whole pixels', () => {
  const at = paint([rect(0, 10, 2, 12, 0)]);
  expect(at(0, 8)).not.toBe(0);
  expect(at(1, 9)).toBe(at(0, 8));
  expect([at(2, 8), at(0, 7), at(0, 10), at(19, 19)]).toEqual([0, 0, 0, 0]);
});

it('puts higher ground on top, in another colour', () => {
  const at = paint([rect(0, 0, 10, 10, 100), rect(0, 0, 20, 20, 0)]);
  expect(at(5, 15)).not.toBe(at(15, 5));
});

it('lines areas that are big enough, on the inside', () => {
  const at = paint([rect(5, 5, 15, 15, 0)]);
  expect(at(5, 5)).toBe(at(14, 5));
  expect(at(5, 5)).not.toBe(at(6, 6));
  expect(at(14, 14)).toBe(at(6, 6));
  expect(at(15, 15)).toBe(0);
});

it('tints stairs', () => {
  const at = paint([rect(0, 0, 2, 2, 0), rect(10, 0, 12, 2, 0, STAIRS)]);
  expect(at(0, 19)).not.toBe(at(10, 19));
});

it('cuts off what reaches past the edges, and shows specks as one pixel', () => {
  const at = paint([rect(-500, -500, 500, 500, 0), rect(4, 4, 4.1, 4.1, 50)]);
  expect(at(0, 0)).toBe(at(19, 19));
  expect(at(4, 16)).not.toBe(at(0, 0));
  expect(paint([rect(-9, 5, -4, 8, 0), rect(30, 5, 35, 8, 0)])(0, 14)).toBe(0);
});

import { describe, expect, it } from 'vitest';
import { buildRows, filterMaps, nextMap, windowOf } from './maps';
import type { MapRow } from './types';

const map = (id: number, name: string, group: string): MapRow => ({ id, name, group, nav: '', size: null });
const maps = [
  map(1, 'gm_construct', "Garry's Mod"),
  map(2, 'gm_flatgrass', "Garry's Mod"),
  map(3, 'rp_Downtown_v4c_v2', 'Workshop: Downtown'),
  map(4, 'de_dust2', 'Counter-Strike: Source'),
];

describe('filterMaps', () => {
  it('matches part of the name in any case', () => {
    expect(filterMaps(maps, 'DOWN').map((m) => m.id)).toEqual([3]);
    expect(filterMaps(maps, 'gm_').map((m) => m.id)).toEqual([1, 2]);
  });
  it('ignores spaces around the text, and gives everything for none', () => {
    expect(filterMaps(maps, '  dust ').map((m) => m.id)).toEqual([4]);
    expect(filterMaps(maps, ' ')).toHaveLength(4);
  });
  it('does not match groups', () => expect(filterMaps(maps, 'counter')).toEqual([]));
});

describe('buildRows', () => {
  it('puts a heading before each group', () => {
    const rows = buildRows(maps);
    expect(rows.map((r) => (r.kind === 'group' ? r.title : r.map.id))).toEqual([
      "Garry's Mod", 1, 2, 'Workshop: Downtown', 3, 'Counter-Strike: Source', 4,
    ]);
  });
  it('brings a group together when its maps are apart', () => {
    const rows = buildRows([maps[0]!, maps[3]!, maps[1]!]);
    expect(rows.filter((r) => r.kind === 'group')).toHaveLength(2);
    expect(rows.map((r) => (r.kind === 'map' ? r.map.id : 0))).toEqual([0, 1, 2, 0, 4]);
  });
});

describe('nextMap', () => {
  const rows = buildRows(maps);
  it('skips headings and stops at the ends', () => {
    expect(nextMap(rows, null, 1)).toBe(1);
    expect(nextMap(rows, 2, 1)).toBe(3);
    expect(nextMap(rows, 3, -1)).toBe(2);
    expect(nextMap(rows, 1, -1)).toBe(1);
    expect(nextMap(rows, 4, 1)).toBe(4);
    expect(nextMap(rows, 1, Infinity)).toBe(4);
    expect(nextMap(rows, null, Infinity)).toBe(4);
    expect(nextMap(rows, null, -1)).toBe(1);
  });
  it('has nothing to give for no maps', () => expect(nextMap([], null, 1)).toBeNull());
});

describe('windowOf', () => {
  it('covers what is on screen and little more', () => {
    const { start, end } = windowOf(5000, 26, 26 * 1000, 520);
    expect(start).toBeLessThanOrEqual(1000);
    expect(end).toBeGreaterThanOrEqual(1020);
    expect(end - start).toBeLessThan(45);
  });
  it('stays inside the list', () => {
    expect(windowOf(3, 26, 0, 520)).toEqual({ start: 0, end: 3 });
    expect(windowOf(100, 26, 99999, 520).end).toBe(100);
  });
});

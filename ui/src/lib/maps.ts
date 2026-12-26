import type { MapRow } from './types';

export type ListRow = { kind: 'group'; title: string } | { kind: 'map'; map: MapRow; /** Its place among the maps, from 1. */ place: number };

export function filterMaps(maps: MapRow[], text: string): MapRow[] {
  const wanted = text.trim().toLowerCase();
  return wanted === '' ? maps : maps.filter((map) => map.name.toLowerCase().includes(wanted));
}

/** Groups in the order they first appear, each under a heading. */
export function buildRows(maps: MapRow[]): ListRow[] {
  const groups = new Map<string, MapRow[]>();
  for (const map of maps) {
    const group = groups.get(map.group);
    if (group) group.push(map);
    else groups.set(map.group, [map]);
  }
  let place = 0;
  return [...groups].flatMap(([title, members]): ListRow[] => [
    { kind: 'group', title },
    ...members.map((map): ListRow => ({ kind: 'map', map, place: ++place })),
  ]);
}

/** The map `step` places from the one with id `from`, or the nearest there is. */
export function nextMap(rows: ListRow[], from: number | null, step: number): number | null {
  const ids = rows.flatMap((row) => (row.kind === 'map' ? [row.map.id] : []));
  const at = from === null ? -1 : ids.indexOf(from);
  return ids[Math.max(0, Math.min(ids.length - 1, at + step))] ?? null;
}

/** Which rows to draw: those on screen, and a few either side. */
export function windowOf(total: number, rowHeight: number, scrollTop: number, height: number) {
  const spare = 8;
  const end = Math.min(total, Math.ceil((scrollTop + height) / rowHeight) + spare);
  const start = Math.max(0, Math.min(end, Math.floor(scrollTop / rowHeight) - spare));
  return { start, end };
}

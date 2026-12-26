// What the Advanced section shows, in order. Generation does not read the jump
// height, so that one is only in the settings file.

import type { NumberKey, SwitchKey } from './options';

export type Field =
  | { kind: 'number'; key: NumberKey; label: string; meaning: string }
  | { kind: 'switch'; key: SwitchKey; label: string; needsHidingSpots?: true }
  | { kind: 'threads'; key: 'threads'; label: string };

const number = (key: NumberKey, label: string, meaning = 'units'): Field => ({ kind: 'number', key, label, meaning });
const toggle = (key: SwitchKey, label: string): Field => ({ kind: 'switch', key, label });

export const GROUPS: { title: string; note?: string; fields: Field[] }[] = [
  {
    title: 'Start from',
    note: 'GMod starts from the map’s first info_player_start.',
    fields: [
      toggle('spawnFallback', 'Use other spawn points if there is none'),
      toggle('seedAllWalkable', 'Also start from all walkable ground, in reach of a spawn point or not'),
    ],
  },
  {
    title: 'GMod settings',
    fields: [
      number('slopeLimit', 'Slope limit', '0 to 1, lower allows steeper'),
      number('slopeTolerance', 'Slope tolerance', 'difference allowed in one area'),
      number('coplanarSlopeLimit', 'Coplanar slope limit', '0 to 1, higher keeps areas flatter'),
      number('coplanarSlopeLimitDisplacement', 'Coplanar limit on terrain', '0 to 1, for displacements'),
      number('areaMaxSize', 'Largest area', 'steps of 25 units a side'),
      number('maxViewDistance', 'View distance', 'units, used by visibility'),
      toggle('fenceTops', 'Make areas on top of fences and obstacles'),
      toggle('fixupJumpAreas', 'Fix up jump areas'),
      toggle('jumpConnections', 'Connect areas across jumps'),
    ],
  },
  {
    title: 'Player size',
    fields: [
      number('halfWidth', 'Half width'),
      number('height', 'Height'),
      number('crouchHeight', 'Height when crouched'),
      number('stepHeight', 'Step height'),
      number('jumpCrouchHeight', 'Crouch-jump height'),
      number('deathDrop', 'Deadly drop'),
    ],
  },
  {
    title: 'Solids',
    note: 'GMod ignores fixed dynamic props and loose props.',
    fields: [
      toggle('staticProps', 'Static props'),
      toggle('brushEntities', 'Brush entities, except doors and breakables'),
      toggle('dynamicProps', 'Fixed dynamic props'),
      toggle('looseProps', 'Loose physics props'),
    ],
  },
  {
    title: 'Analysis',
    note: 'Sniper and encounter spots are picked from the hiding spots.',
    fields: [
      toggle('hidingSpots', 'Hiding spots'),
      { ...toggle('sniperSpots', 'Sniper spots'), needsHidingSpots: true } as Field,
      { ...toggle('encounterSpots', 'Encounter spots'), needsHidingSpots: true } as Field,
      toggle('occupyTimes', 'Earliest occupy times'),
      toggle('visibility', 'Visibility between areas'),
    ],
  },
  {
    title: 'Fixes',
    note: 'GMod does neither of these.',
    fields: [toggle('cleanTinyAreas', 'Remove tiny areas that connect to nothing'), toggle('ladders', 'Find ladders')],
  },
  { title: 'Performance', fields: [{ kind: 'threads', key: 'threads', label: 'CPU threads' }] },
];

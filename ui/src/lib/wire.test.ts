import { expect, it } from 'vitest';
import { defaultOptions, roundOptions } from './options';
import type { JobError, Progress, SessionView, Settings, Summary } from './types';

// What the app library writes, as its own tests pin it. The types here make the
// compiler check the examples; `satisfies` refuses a field that is not known.

it('matches the library’s settings', () => {
  const settings = {
    gameFolder: 'D:\\Games\\GarrysMod',
    theme: 'system',
    options: {
      spawnFallback: true, seedAllWalkable: false, slopeLimit: 0.7, slopeTolerance: 0.1, areaMaxSize: 50, fenceTops: true,
      fixupJumpAreas: true, jumpConnections: true, coplanarSlopeLimit: 0.99, coplanarSlopeLimitDisplacement: 0.7,
      maxViewDistance: 6000.0, halfWidth: 16.0, height: 71.0, crouchHeight: 55.0, stepHeight: 18.0, jumpHeight: 41.8,
      jumpCrouchHeight: 64.0, deathDrop: 400.0, staticProps: true, brushEntities: true, dynamicProps: false,
      looseProps: false, hidingSpots: true, sniperSpots: false, encounterSpots: false,
      visibility: true, cleanTinyAreas: false, ladders: false, threads: 0,
    },
    saveTo: 'gameMaps',
  } satisfies Settings;
  expect(roundOptions(settings.options)).toEqual(defaultOptions());
});

it('matches the library’s other shapes', () => {
  const session = {
    gameFolder: 'D:\\GarrysMod', lookedIn: ['C:\\Steam'],
    maps: [{ id: 0, name: 'gm_a', group: "Garry's Mod", nav: 'has nav', size: 1234 }, { id: 1, name: 'gm_a', group: "Garry's Mod", nav: '', size: null }],
    warnings: ['Something was skipped.'], otherGames: ['Half-Life 2'],
  } satisfies SessionView;
  const progress = { stage: 'loadingProps', current: 3, total: 9, seconds: 0.5 } satisfies Progress;
  const summary = {
    areas: 1, connections: 2, ladders: 3, nodes: 225, hidingSpots: 4, visibility: true, removedAreas: 5, seconds: 1.5, savedTo: 'D:\\maps\\a.nav',
    backup: null, startedFrom: 'info_player_terrorist', seedAll: true, props: [6, 7, 8],
    skipped: [{ model: 'models/a.mdl', reason: 'model not found', count: 9 }], warnings: ['Something.'],
    preview: [{ x0: -1.0, y0: -2.5, x1: 3.0, y1: 4.0, z: 0.5, flags: 2 }], bounds: [-1.0, -2.5, 3.0, 4.0],
  } satisfies Summary;
  const error = { kind: 'noSpawn', message: 'The map has no spawn point to start from.' } satisfies JobError;
  expect([session, progress, summary, error]).toHaveLength(4);
});

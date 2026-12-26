// The rules for options, as the app library has them. The library has the last
// word when a job starts; this copy lets the window answer while someone types.

import type { Options, Preset } from './types';

const DEFAULTS: Readonly<Options> = {
  spawnFallback: true,
  seedAllWalkable: false,
  slopeLimit: 0.7,
  slopeTolerance: 0.1,
  areaMaxSize: 50,
  fenceTops: true,
  fixupJumpAreas: true,
  jumpConnections: true,
  coplanarSlopeLimit: 0.99,
  coplanarSlopeLimitDisplacement: 0.7,
  maxViewDistance: 6000,
  halfWidth: 16,
  height: 71,
  crouchHeight: 55,
  stepHeight: 18,
  jumpHeight: 41.8,
  jumpCrouchHeight: 64,
  deathDrop: 400,
  staticProps: true,
  brushEntities: true,
  dynamicProps: false,
  looseProps: false,
  hidingSpots: false,
  sniperSpots: false,
  encounterSpots: false,
  occupyTimes: false,
  visibility: false,
  cleanTinyAreas: false,
  ladders: false,
  threads: 0,
};

export type OptionKey = keyof Options;
export type NumberKey = { [K in OptionKey]: Options[K] extends number ? K : never }[OptionKey];
export type SwitchKey = Exclude<OptionKey, NumberKey>;
export type Problems = Partial<Record<OptionKey, string>>;

const KEYS = Object.keys(DEFAULTS) as OptionKey[];

export const defaultOptions = (): Options => ({ ...DEFAULTS });
export const defaultOf = <K extends OptionKey>(key: K): Options[K] => DEFAULTS[key];
export const isDefault = (options: Options, key: OptionKey) => Object.is(options[key], DEFAULTS[key]);

export function forPreset(preset: Exclude<Preset, 'custom'>): Options {
  const options = defaultOptions();
  if (preset !== 'meshOnly') options.hidingSpots = options.sniperSpots = true;
  if (preset === 'full') options.encounterSpots = options.occupyTimes = options.visibility = true;
  return options;
}

export function presetOf(options: Options): Preset {
  for (const preset of ['meshOnly', 'hidingSpots', 'full'] as const) {
    const wanted = forPreset(preset);
    if (KEYS.every((key) => options[key] === wanted[key])) return preset;
  }
  return 'custom';
}

type Rule = (value: number) => string | null;

const between = (low: number, high: number): Rule => (v) =>
  v >= low && v <= high ? null : `Must be ${low} to ${high}, not ${v}.`;
const wholeBetween = (low: number, high: number): Rule => (v) =>
  Number.isInteger(v) ? between(low, high)(v) : 'Must be a whole number.';
const aboveZeroTo = (high: number): Rule => (v) =>
  v > 0 && v <= high ? null : `Must be above 0 and at most ${high}, not ${v}.`;
const atLeastZero: Rule = (v) => (v >= 0 ? null : `Must be 0 or more, not ${v}.`);

/** The furthest from the middle that anything in a map can be. */
const MAX_COORD = 16384;

const RULES: Record<NumberKey, Rule> = {
  slopeLimit: aboveZeroTo(1),
  slopeTolerance: atLeastZero,
  areaMaxSize: wholeBetween(1, 200),
  coplanarSlopeLimit: aboveZeroTo(1),
  coplanarSlopeLimitDisplacement: aboveZeroTo(1),
  maxViewDistance: between(100, 100000),
  halfWidth: aboveZeroTo(MAX_COORD),
  height: aboveZeroTo(MAX_COORD),
  crouchHeight: aboveZeroTo(MAX_COORD),
  stepHeight: aboveZeroTo(MAX_COORD),
  jumpHeight: aboveZeroTo(MAX_COORD),
  jumpCrouchHeight: aboveZeroTo(MAX_COORD),
  deathDrop: aboveZeroTo(MAX_COORD),
  threads: wholeBetween(0, 256),
};

/** A sentence for each option that generation would refuse. */
export function validate(options: Options): Problems {
  const problems: Problems = {};
  for (const key of Object.keys(RULES) as NumberKey[]) {
    const value = options[key];
    const problem = Number.isFinite(value) ? RULES[key](value) : 'Enter a number.';
    if (problem) problems[key] = problem;
  }
  if (!options.hidingSpots) {
    if (options.sniperSpots) problems.sniperSpots = 'Sniper spots need hiding spots.';
    if (options.encounterSpots) problems.encounterSpots = 'Encounter spots need hiding spots.';
  }
  return problems;
}

/** The library keeps single-precision numbers, so 0.7 can arrive as 0.699999988. */
export function roundOptions(options: Options): Options {
  const rounded = { ...options };
  for (const key of Object.keys(RULES) as NumberKey[]) {
    rounded[key] = Number(options[key].toPrecision(7));
  }
  return rounded;
}

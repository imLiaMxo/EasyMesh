import { describe, expect, it } from 'vitest';
import { defaultOptions, forPreset, isDefault, presetOf, roundOptions, validate } from './options';
import fixture from './presets.fixture.json';
import type { Options } from './types';

describe('presets', () => {
  it('has the defaults of the table', () => expect(defaultOptions()).toEqual(fixture.defaults));

  it.each(fixture.cases)('$changes is $preset', ({ changes, preset }) => {
    expect(presetOf({ ...fixture.defaults, ...changes } as Options)).toBe(preset);
  });

  it('covers a change to every option', () => {
    const changed = new Set(fixture.cases.flatMap((c) => Object.keys(c.changes)));
    expect([...changed].sort()).toEqual(Object.keys(fixture.defaults).sort());
  });

  it('gives options that amount to the preset asked for', () => {
    for (const preset of ['gmod', 'meshOnly', 'full'] as const) {
      expect(presetOf(forPreset(preset))).toBe(preset);
    }
  });
});

describe('validate', () => {
  const problems = (changes: Partial<Options>) => validate({ ...defaultOptions(), ...changes });

  it('accepts the defaults and the presets', () => {
    expect(problems({})).toEqual({});
    expect(validate(forPreset('full'))).toEqual({});
  });

  it.each<[Partial<Options>, string]>([
    [{ slopeLimit: 0 }, 'Must be above 0 and at most 1, not 0.'],
    [{ slopeLimit: 2 }, 'Must be above 0 and at most 1, not 2.'],
    [{ slopeTolerance: -0.1 }, 'Must be 0 or more, not -0.1.'],
    [{ areaMaxSize: 201 }, 'Must be 1 to 200, not 201.'],
    [{ areaMaxSize: 1.5 }, 'Must be a whole number.'],
    [{ maxViewDistance: 50 }, 'Must be 100 to 100000, not 50.'],
    [{ stepHeight: 0 }, 'Must be above 0 and at most 16384, not 0.'],
    [{ threads: 257 }, 'Must be 0 to 256, not 257.'],
    [{ height: NaN }, 'Enter a number.'],
    [{ sniperSpots: true, hidingSpots: false }, 'Sniper spots need hiding spots.'],
    [{ encounterSpots: true, hidingSpots: false }, 'Encounter spots need hiding spots.'],
  ])('%j says %s', (changes, message) => {
    expect(problems(changes)).toEqual({ [Object.keys(changes)[0]!]: message });
  });
});

describe('single precision', () => {
  it('is rounded back to what a person typed', () => {
    const wire = { ...defaultOptions(), slopeLimit: Math.fround(0.7), jumpHeight: Math.fround(41.8) };
    expect(wire.slopeLimit).not.toBe(0.7);
    expect(roundOptions(wire)).toEqual(defaultOptions());
  });
});

it('knows which values are the defaults', () => {
  const options = { ...defaultOptions(), slopeLimit: 0.65 };
  expect(isDefault(options, 'slopeLimit')).toBe(false);
  expect(isDefault(options, 'height')).toBe(true);
});

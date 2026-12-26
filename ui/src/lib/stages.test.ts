import { expect, it } from 'vitest';
import { progressCount } from './stages';

it.each([
  [{ stage: 'sampling', current: 41_200, total: null }, '41,200 nodes'],
  [{ stage: 'loadingProps', current: 312, total: 846 }, '312 of 846 props'],
  [{ stage: 'creatingAreas', current: 2, total: 9 }, '2 of 9 steps'],
  [{ stage: 'readingMap', current: 0, total: null }, ''],
  [{ stage: 'sampling', current: 0, total: null }, ''],
] as const)('%j reads %s', (progress, text) => expect(progressCount({ ...progress, seconds: 0 })).toBe(text));

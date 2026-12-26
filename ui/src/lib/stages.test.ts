import { expect, it } from 'vitest';
import { progressCount } from './stages';

it.each([
  [{ stage: 'sampling', current: 41_200, total: null }, '41,200 nodes'],
  [{ stage: 'loadingProps', current: 312, total: 846 }, '312 of 846 props'],
  [{ stage: 'creatingAreas', current: 2, total: 9 }, '2 of 9 steps'],
  // Its steps are areas several times over, which would read as too many areas.
  [{ stage: 'analyzing', current: 412, total: 758 }, '54%'],
  [{ stage: 'analyzing', current: 757, total: 758 }, '99%'],
  [{ stage: 'analyzing', current: 758, total: 758 }, '100%'],
  [{ stage: 'analyzing', current: 0, total: 758 }, '0%'],
  [{ stage: 'analyzing', current: 0, total: 0 }, ''],
  [{ stage: 'analyzing', current: 0, total: null }, ''],
  [{ stage: 'readingMap', current: 0, total: null }, ''],
  [{ stage: 'sampling', current: 0, total: null }, ''],
] as const)('%j reads %s', (progress, text) => expect(progressCount({ ...progress, seconds: 0 })).toBe(text));

import { count } from './format';
import type { Progress, Stage } from './types';

export const STAGE_NAMES: Record<Stage, string> = {
  readingMap: 'Reading the map',
  loadingContent: 'Opening game files',
  loadingProps: 'Loading props',
  sampling: 'Sampling walkable space',
  creatingAreas: 'Creating areas',
  analyzing: 'Analysing',
  saving: 'Saving',
};

/** What a stage counts. Making areas goes in passes, not area by area. */
const COUNTED: Partial<Record<Stage, string>> = {
  loadingContent: 'source',
  loadingProps: 'prop',
  sampling: 'node',
  creatingAreas: 'step',
};

/** `41,200 nodes`, `312 of 846 props`, `54%`, or nothing where there is nothing to count. */
export function progressCount({ stage, current, total }: Progress): string {
  // It goes over the areas several times, so the total is no number of areas.
  if (stage === 'analyzing') return total ? `${Math.floor((current / total) * 100)}%` : '';
  const noun = COUNTED[stage];
  if (noun === undefined || (current === 0 && total === null)) return '';
  return total === null ? count(current, noun) : `${count(current)} of ${count(total, noun)}`;
}

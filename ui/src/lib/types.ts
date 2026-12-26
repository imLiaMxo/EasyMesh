// What crosses between the window and the app library. The library writes the
// same shapes with camelCase names.

export type Theme = 'system' | 'light' | 'dark';

export type Preset = 'gmod' | 'meshOnly' | 'full' | 'custom';

export type SaveTo = 'gameMaps' | 'besideMap' | { folder: string };

export interface Options {
  spawnFallback: boolean;
  seedAllWalkable: boolean;

  slopeLimit: number;
  slopeTolerance: number;
  areaMaxSize: number;
  fenceTops: boolean;
  fixupJumpAreas: boolean;
  jumpConnections: boolean;
  coplanarSlopeLimit: number;
  coplanarSlopeLimitDisplacement: number;
  maxViewDistance: number;

  halfWidth: number;
  height: number;
  crouchHeight: number;
  stepHeight: number;
  jumpHeight: number;
  jumpCrouchHeight: number;
  deathDrop: number;

  staticProps: boolean;
  brushEntities: boolean;
  dynamicProps: boolean;
  looseProps: boolean;

  hidingSpots: boolean;
  sniperSpots: boolean;
  encounterSpots: boolean;
  visibility: boolean;

  cleanTinyAreas: boolean;
  ladders: boolean;

  /** 0 is automatic. */
  threads: number;
}

export interface Settings {
  gameFolder: string | null;
  theme: Theme;
  options: Options;
  saveTo: SaveTo;
}

export interface MapRow {
  id: number;
  name: string;
  group: string;
  /** "", "has nav" or "has nav (in addon)". */
  nav: string;
  size: number | null;
}

export interface SessionView {
  gameFolder: string | null;
  lookedIn: string[];
  maps: MapRow[];
  warnings: string[];
  otherGames: string[];
}

export interface Loaded {
  settings: Settings;
  /** What was ignored in the settings file. */
  notes: string[];
  /** Null if the game's folders were never read. */
  session: SessionView | null;
  /** Why the game's folders could not be read the last time, if so. */
  error: JobError | null;
  /** The last job since the folders were read. There is one if the page was loaded again. */
  job: JobView | null;
}

/** How a job stands. */
export interface JobView {
  map: number;
  progress: Progress | null;
  finished: Finished | null;
}

/** One content source being opened. `index` counts from 0. */
export interface SessionProgress {
  name: string;
  index: number;
  total: number;
}

export type Stage =
  | 'readingMap'
  | 'loadingContent'
  | 'loadingProps'
  | 'sampling'
  | 'creatingAreas'
  | 'analyzing'
  | 'saving';

export interface Progress {
  stage: Stage;
  current: number;
  total: number | null;
  /** Since the job started. */
  seconds: number;
}

/** An area from above, in map units. `flags` are the area's flags in the file. */
export interface AreaRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  z: number;
  flags: number;
}

export interface SkippedModel {
  model: string;
  reason: string;
  count: number;
}

export interface Summary {
  areas: number;
  connections: number;
  ladders: number;
  nodes: number;
  hidingSpots: number;
  /** Whether it was computed which areas can see each other. */
  visibility: boolean;
  /** Tiny areas that `cleanTinyAreas` took out. Not part of `areas`. */
  removedAreas: number;
  seconds: number;
  savedTo: string;
  /** Path or name of the previous file's copy. */
  backup: string | null;
  /** The entity class, when it was not `info_player_start`. */
  startedFrom: string | null;
  /** Whether all walkable ground was used to start from as well. */
  seedAll: boolean;
  /** Static, fixed dynamic and loose props that were made solid. */
  props: [number, number, number];
  skipped: SkippedModel[];
  warnings: string[];
  preview: AreaRect[];
  /** Least x, least y, greatest x, greatest y. */
  bounds: [number, number, number, number];
}

export type JobErrorKind = 'noSpawn' | 'spawnWithoutGround' | 'noAreas' | 'cancelled' | 'failed';

export interface JobError {
  kind: JobErrorKind;
  message: string;
}

export type Finished = { ok: Summary } | { error: JobError };

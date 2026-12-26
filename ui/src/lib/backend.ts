import type {
  Finished,
  Loaded,
  MapRow,
  Options,
  Progress,
  SaveTo,
  SessionProgress,
  SessionView,
  Settings,
} from './types';

export interface BackendEvents {
  progress: Progress;
  finished: Finished;
  sessionProgress: SessionProgress;
}

/** Everything the window asks of the rest of the app. Failures reject. */
export interface Backend {
  /** Gives the settings even if the maps could not be read. */
  load(): Promise<Loaded>;
  setGameFolder(path: string | null): Promise<SessionView>;
  refresh(): Promise<SessionView>;

  /** Each opens a dialog, and gives null if it was closed without a choice. */
  pickGameFolder(): Promise<string | null>;
  pickMapFile(): Promise<string | null>;
  pickFolder(): Promise<string | null>;

  addMapFile(path: string): Promise<MapRow>;
  saveSettings(settings: Settings): Promise<void>;
  savePath(map: number, saveTo: SaveTo): Promise<string | null>;

  /** Settles once the job has started. Its end is a `finished` event. */
  generate(map: number, options: Options, saveTo: SaveTo): Promise<void>;
  cancel(): Promise<void>;

  /** Opens the folder that holds the file. */
  openFolder(path: string): Promise<void>;

  on<K extends keyof BackendEvents>(event: K, listener: (payload: BackendEvents[K]) => void): Promise<void>;
}

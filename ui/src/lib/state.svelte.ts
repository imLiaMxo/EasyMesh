import type { Backend } from './backend';
import { defaultOptions, forPreset, presetOf, roundOptions, validate, type Problems } from './options';
import type {
  Finished,
  JobError,
  JobView,
  MapRow,
  Options,
  Preset,
  Progress,
  SaveTo,
  SessionProgress,
  SessionView,
  Settings,
  Summary,
  Theme,
} from './types';

export type Phase = 'idle' | 'running' | 'done' | 'error';

const EMPTY: SessionView = { gameFolder: null, lookedIn: [], maps: [], warnings: [], otherGames: [] };
const SAVE_DELAY = 300;

/** Failures arrive as a sentence, or with one in `message`. */
function messageOf(failure: unknown): string {
  if (typeof failure === 'string') return failure;
  const message = (failure as { message?: unknown } | null)?.message;
  return typeof message === 'string' ? message : 'Something failed without saying why.';
}

const wasCancelled = (failure: unknown) => (failure as { kind?: unknown } | null)?.kind === 'cancelled';

/** Everything the window shows, and everything it can be asked to do. */
export class App {
  /** True while the game's folders are being read. */
  loading = $state(true);
  opening = $state<SessionProgress | null>(null);
  /** False until the game's folders have been read once. */
  opened = $state(false);
  /** True if there is nothing to show because the first reading was cancelled. */
  loadCancelled = $state(false);
  session = $state.raw<SessionView>(EMPTY);

  theme = $state<Theme>('system');
  options = $state.raw<Options>(defaultOptions());
  saveTo = $state.raw<SaveTo>('gameMaps');

  selected = $state.raw<MapRow | null>(null);
  savePath = $state<string | null>(null);

  phase = $state<Phase>('idle');
  cancelling = $state(false);
  progress = $state.raw<Progress | null>(null);
  /** When the job started, on the clock of `performance.now()`. */
  startedAt = $state(0);
  summary = $state.raw<Summary | null>(null);
  error = $state.raw<JobError | null>(null);
  /** What went wrong with the last thing that was asked for. */
  trouble = $state('');
  /** A sentence beside the Generate button about the last run. */
  notice = $state('');

  private notes = $state.raw<string[]>([]);
  private settingsLoaded = $state(false);

  readonly preset: Preset = $derived(presetOf(this.options));
  readonly problems: Problems = $derived(validate(this.options));
  readonly maps: MapRow[] = $derived(this.session.maps);
  readonly running: boolean = $derived(this.phase === 'running');
  /** True while a job runs or folders are read. Only one of them happens at a time. */
  readonly busy: boolean = $derived(this.running || this.loading);
  /** True while the settings are on their way. Changing them now would be for nothing. */
  readonly starting: boolean = $derived(this.loading && !this.settingsLoaded);
  readonly warnings: string[] = $derived([...this.notes, ...this.session.warnings]);
  /** Why nothing can be generated now, or null. */
  readonly blocked: string | null = $derived.by(() => {
    if (this.loading) return 'Reading the game’s folders.';
    if (!this.selected) return 'Choose a map first.';
    if (Object.keys(this.problems).length > 0) return 'A value under Advanced is not valid.';
    if (this.savePath === null) return 'Choose a folder to save to.';
    return null;
  });

  private settingsFolder: string | null = null;
  /** Files opened with Browse, by the id they were given. */
  private openedFiles = new Map<number, string>();
  /** What is saved in place of options that are not valid. */
  private validOptions = defaultOptions();
  private listening: Promise<unknown> | undefined;
  private saveTimer: ReturnType<typeof setTimeout> | undefined;
  private pathRequest = 0;
  /** The end of a job that was heard of before the job itself. */
  private early: Finished | null = null;

  constructor(private readonly backend: Backend) {}

  /** Also finds the way back to what runs already, if the page was loaded again. */
  async load() {
    this.early = null;
    await this.reading(async () => {
      await (this.listening ??= this.listen());
      const { settings, notes, session, error, job } = await this.backend.load();
      this.settingsFolder = settings.gameFolder;
      this.theme = settings.theme;
      this.options = this.validOptions = roundOptions(settings.options);
      this.saveTo = settings.saveTo;
      this.notes = notes;
      this.settingsLoaded = true;
      if (session) await this.replaceSession(session);
      if (job) await this.follow(job);
      else if (error) throw error;
    });
  }

  /** Shows a job that this page did not start. */
  private async follow({ map, progress, finished }: JobView) {
    this.selected = this.maps.find((m) => m.id === map) ?? null;
    this.phase = 'running';
    this.startedAt = performance.now();
    if (progress) this.onProgress(progress);
    const end = finished ?? this.early;
    if (end) this.onFinished(end);
    await this.updateSavePath();
  }

  private listen() {
    return Promise.all([
      this.backend.on('progress', (progress) => this.onProgress(progress)),
      this.backend.on('finished', (finished) => this.onFinished(finished)),
      this.backend.on('sessionProgress', (progress) => (this.opening = progress)),
    ]);
  }

  // Maps

  async select(id: number) {
    if (this.running) return;
    const map = this.maps.find((m) => m.id === id);
    if (!map) return;
    this.trouble = '';
    if (map.id !== this.selected?.id) this.backToOptions();
    this.selected = map;
    await this.updateSavePath();
  }

  async browse() {
    if (this.busy) return;
    await this.trying(async () => {
      const path = await this.backend.pickMapFile();
      if (path && !this.busy) await this.openFile(path);
    });
  }

  async refresh() {
    if (this.busy) return;
    if (!this.settingsLoaded) return this.load();
    await this.reading(async () => this.replaceSession(await this.backend.refresh()));
  }

  async changeGameFolder() {
    if (this.busy) return;
    await this.trying(async () => {
      const path = await this.backend.pickGameFolder();
      // Something may have started while the dialog was open.
      if (!path || this.busy) return;
      const previous = this.session.gameFolder;
      await this.reading(async () => {
        const chosen = await this.backend.setGameFolder(path);
        if (chosen.gameFolder !== null) {
          this.settingsFolder = chosen.gameFolder;
          this.saveSoon();
          await this.replaceSession(chosen);
          return;
        }
        await this.replaceSession(previous === null ? chosen : await this.backend.setGameFolder(previous));
        this.trouble = `${path} is not a Garry's Mod folder.`;
      });
    });
  }

  // Options

  setPreset(preset: Exclude<Preset, 'custom'>) {
    this.changeOptions(forPreset(preset));
  }

  setOption<K extends keyof Options>(key: K, value: Options[K]) {
    const options = { ...this.options, [key]: value };
    // Both are picked from the hiding spots.
    if (!options.hidingSpots) options.sniperSpots = options.encounterSpots = false;
    this.changeOptions(options);
  }

  resetOptions() {
    this.changeOptions(defaultOptions());
  }

  cycleTheme() {
    this.theme = this.theme === 'system' ? 'light' : this.theme === 'light' ? 'dark' : 'system';
    this.saveSoon();
  }

  async setSaveTo(saveTo: SaveTo) {
    this.trouble = '';
    this.saveTo = saveTo;
    this.saveSoon();
    await this.updateSavePath();
  }

  async chooseSaveFolder() {
    await this.trying(async () => {
      const folder = await this.backend.pickFolder();
      if (folder && !this.running) await this.setSaveTo({ folder });
    });
  }

  // Jobs

  async generate() {
    if (this.running || this.blocked !== null || !this.selected) return;
    this.phase = 'running';
    this.cancelling = false;
    this.progress = null;
    this.startedAt = performance.now();
    this.summary = null;
    this.error = null;
    this.notice = '';
    try {
      await this.backend.generate(this.selected.id, this.options, this.saveTo);
    } catch (failure) {
      this.onFinished({ error: { kind: 'failed', message: messageOf(failure) } });
    }
  }

  async generateFromAllGround() {
    if (this.blocked !== null) return;
    this.setOption('seedAllWalkable', true);
    await this.generate();
  }

  /** Stops the job, or the reading of the folders. Either says itself when it has stopped. */
  async cancel() {
    if (!this.busy || this.cancelling) return;
    this.cancelling = true;
    try {
      await this.backend.cancel();
    } catch (failure) {
      this.cancelling = false;
      this.trouble = messageOf(failure);
    }
  }

  backToOptions() {
    if (this.running) return;
    this.phase = 'idle';
    this.summary = null;
    this.error = null;
    this.notice = '';
  }

  async openFolder(path: string) {
    await this.trying(() => this.backend.openFolder(path));
  }

  /** Saves the settings now if they are waiting to be saved. */
  async flush() {
    if (this.saveTimer === undefined) return;
    clearTimeout(this.saveTimer);
    this.saveTimer = undefined;
    const settings: Settings = {
      gameFolder: this.settingsFolder,
      theme: this.theme,
      options: this.validOptions,
      saveTo: this.saveTo,
    };
    try {
      await this.backend.saveSettings(settings);
    } catch (failure) {
      this.trouble = `The settings could not be saved: ${messageOf(failure)}`;
    }
  }

  private onProgress(progress: Progress) {
    if (!this.running) return;
    this.progress = progress;
    this.startedAt = performance.now() - progress.seconds * 1000;
  }

  private onFinished(finished: Finished) {
    if (!this.running) {
      if (this.loading) this.early = finished;
      return;
    }
    this.cancelling = false;
    this.progress = null;
    if ('ok' in finished) {
      this.summary = finished.ok;
      this.phase = 'done';
    } else if (finished.error.kind === 'cancelled') {
      this.phase = 'idle';
      this.notice = 'Cancelled. Nothing was saved.';
    } else {
      this.error = finished.error;
      this.phase = 'error';
    }
  }

  private changeOptions(options: Options) {
    if (this.running) return;
    this.options = options;
    if (Object.keys(this.problems).length === 0) this.validOptions = options;
    this.notice = '';
    this.saveSoon();
  }

  private saveSoon() {
    // Before they are loaded, what is on screen is the defaults and not the person's own.
    if (!this.settingsLoaded) return;
    clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => void this.flush(), SAVE_DELAY);
  }

  private async updateSavePath() {
    const request = ++this.pathRequest;
    let path: string | null = null;
    let trouble = '';
    try {
      if (this.selected) path = await this.backend.savePath(this.selected.id, this.saveTo);
    } catch (failure) {
      trouble = messageOf(failure);
    }
    // A later choice may have been answered first.
    if (request !== this.pathRequest) return;
    this.savePath = path;
    if (trouble) this.trouble = trouble;
  }

  private async openFile(path: string) {
    const map = await this.backend.addMapFile(path);
    this.openedFiles.set(map.id, path);
    this.session = { ...this.session, maps: [map, ...this.maps.filter((m) => m.id !== map.id)] };
    await this.select(map.id);
  }

  /** Takes a new list of maps, whose ids may differ, and finds the selected one in it. */
  private async replaceSession(session: SessionView) {
    const was = this.selected;
    const file = was ? this.openedFiles.get(was.id) : undefined;
    this.openedFiles.clear();
    this.session = session;
    this.opened = true;
    this.selected = null;
    const same = was && session.maps.find((m) => m.name === was.name && m.group === was.group);
    if (same) {
      this.selected = same;
      if (file !== undefined) this.openedFiles.set(same.id, file);
      await this.updateSavePath();
    } else {
      this.savePath = null;
      this.backToOptions();
      if (file !== undefined) await this.openFile(file);
    }
  }

  private async reading(work: () => Promise<void>) {
    this.loading = true;
    this.loadCancelled = false;
    this.cancelling = false;
    this.opening = null;
    await this.trying(async () => {
      try {
        await work();
      } catch (failure) {
        if (!wasCancelled(failure)) throw failure;
        this.loadCancelled = !this.opened;
      }
    });
    this.loading = false;
    this.cancelling = false;
    this.opening = null;
  }

  private async trying(work: () => Promise<void>) {
    this.trouble = '';
    try {
      await work();
    } catch (failure) {
      this.trouble = messageOf(failure);
    }
  }
}

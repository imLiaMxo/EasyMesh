import type { Backend } from './backend';
import { defaultOptions, forPreset, presetOf, roundOptions, validate, type Problems } from './options';
import type {
  Finished,
  JobError,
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

const messageOf = (failure: unknown) =>
  typeof failure === 'string' ? failure : failure instanceof Error ? failure.message : 'Something failed without saying why.';

/** Everything the window shows, and everything it can be asked to do. */
export class App {
  /** True while the game's folders are being read. */
  loading = $state(true);
  opening = $state<SessionProgress | null>(null);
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
  /** A sentence beside the Generate button about the last run. */
  notice = $state('');

  private notes = $state.raw<string[]>([]);
  private trouble = $state.raw<string[]>([]);

  readonly preset: Preset = $derived(presetOf(this.options));
  readonly problems: Problems = $derived(validate(this.options));
  readonly maps: MapRow[] = $derived(this.session.maps);
  readonly running: boolean = $derived(this.phase === 'running');
  readonly warnings: string[] = $derived([...this.trouble, ...this.notes, ...this.session.warnings]);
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
  private opened = new Map<number, string>();
  private saveTimer: ReturnType<typeof setTimeout> | undefined;
  private pathRequest = 0;

  constructor(private readonly backend: Backend) {}

  async load() {
    await this.reading(async () => {
      await Promise.all([
        this.backend.on('progress', (progress) => this.onProgress(progress)),
        this.backend.on('finished', (finished) => this.onFinished(finished)),
        this.backend.on('sessionProgress', (progress) => (this.opening = progress)),
      ]);
      const { settings, session, notes } = await this.backend.load();
      this.settingsFolder = settings.gameFolder;
      this.theme = settings.theme;
      this.options = roundOptions(settings.options);
      this.saveTo = settings.saveTo;
      this.notes = notes;
      this.session = session;
    });
  }

  // Maps

  async select(id: number) {
    if (this.running) return;
    const map = this.maps.find((m) => m.id === id);
    if (!map) return;
    if (map.id !== this.selected?.id) this.backToOptions();
    this.selected = map;
    await this.updateSavePath();
  }

  async browse() {
    if (this.running) return;
    await this.trying(async () => {
      const path = await this.backend.pickMapFile();
      if (path) await this.openFile(path);
    });
  }

  async refresh() {
    if (this.running) return;
    await this.reading(async () => this.replaceSession(await this.backend.refresh()));
  }

  async changeGameFolder() {
    if (this.running) return;
    await this.trying(async () => {
      const path = await this.backend.pickGameFolder();
      if (!path) return;
      const previous = this.session.gameFolder;
      await this.reading(async () => {
        const chosen = await this.backend.setGameFolder(path);
        if (chosen.gameFolder !== null) {
          this.settingsFolder = chosen.gameFolder;
          this.saveSoon();
          await this.replaceSession(chosen);
          return;
        }
        this.trouble = [`${path} is not a Garry's Mod folder.`];
        await this.replaceSession(previous === null ? chosen : await this.backend.setGameFolder(previous));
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
    this.saveTo = saveTo;
    this.saveSoon();
    await this.updateSavePath();
  }

  async chooseSaveFolder() {
    await this.trying(async () => {
      const folder = await this.backend.pickFolder();
      if (folder) await this.setSaveTo({ folder });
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
    this.setOption('seedAllWalkable', true);
    await this.generate();
  }

  async cancel() {
    if (!this.running || this.cancelling) return;
    this.cancelling = true;
    try {
      await this.backend.cancel();
    } catch {
      this.cancelling = false;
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
    if (Object.keys(this.problems).length > 0) return;
    const settings: Settings = {
      gameFolder: this.settingsFolder,
      theme: this.theme,
      options: this.options,
      saveTo: this.saveTo,
    };
    try {
      await this.backend.saveSettings(settings);
    } catch (failure) {
      this.trouble = [`The settings could not be saved: ${messageOf(failure)}`];
    }
  }

  private onProgress(progress: Progress) {
    if (!this.running) return;
    this.progress = progress;
    this.startedAt = performance.now() - progress.seconds * 1000;
  }

  private onFinished(finished: Finished) {
    if (!this.running) return;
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
    this.notice = '';
    this.saveSoon();
  }

  private saveSoon() {
    clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => void this.flush(), SAVE_DELAY);
  }

  private async updateSavePath() {
    const request = ++this.pathRequest;
    const path = this.selected ? await this.backend.savePath(this.selected.id, this.saveTo).catch(() => null) : null;
    // A later choice may have been answered first.
    if (request === this.pathRequest) this.savePath = path;
  }

  private async openFile(path: string) {
    const map = await this.backend.addMapFile(path);
    this.opened.set(map.id, path);
    this.session = { ...this.session, maps: [map, ...this.maps.filter((m) => m.id !== map.id)] };
    await this.select(map.id);
  }

  /** Takes a new list of maps, whose ids may differ, and finds the selected one in it. */
  private async replaceSession(session: SessionView) {
    const was = this.selected;
    const file = was ? this.opened.get(was.id) : undefined;
    this.opened.clear();
    this.session = session;
    this.selected = null;
    const same = was && session.maps.find((m) => m.name === was.name && m.group === was.group);
    if (same) {
      this.selected = same;
      if (file !== undefined) this.opened.set(same.id, file);
      await this.updateSavePath();
    } else {
      this.savePath = null;
      this.backToOptions();
      if (file !== undefined) await this.openFile(file);
    }
  }

  private async reading(work: () => Promise<void>) {
    this.loading = true;
    this.opening = null;
    await this.trying(work);
    this.loading = false;
    this.opening = null;
  }

  private async trying(work: () => Promise<void>) {
    this.trouble = [];
    try {
      await work();
    } catch (failure) {
      this.trouble = [messageOf(failure)];
    }
  }
}

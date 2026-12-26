import { beforeEach, describe, expect, it } from 'vitest';
import type { Backend, BackendEvents } from './backend';
import { defaultOptions } from './options';
import { App } from './state.svelte';
import type { Loaded, MapRow, Options, SaveTo, SessionView, Settings, Summary } from './types';

const map = (id: number, name: string, group = "Garry's Mod"): MapRow => ({ id, name, group, nav: '', size: 1 });
const session = (over: Partial<SessionView> = {}): SessionView => ({
  gameFolder: 'D:\\GarrysMod', lookedIn: [], maps: [map(1, 'gm_construct'), map(2, 'gm_flatgrass')], warnings: [], otherGames: [], ...over,
});
const summary: Summary = {
  areas: 1, connections: 0, ladders: 0, nodes: 4, hidingSpots: 0, visibility: false, removedAreas: 0, seconds: 1, savedTo: 'D:\\x.nav', backup: null, startedFrom: null, seedAll: false,
  props: [0, 0, 0], skipped: [], warnings: [], preview: [], bounds: [0, 0, 1, 1],
};

/** Answers at once, and lets the test send the events. */
class FakeBackend implements Backend {
  loaded: Loaded = {
    settings: { gameFolder: null, theme: 'system', options: defaultOptions(), saveTo: 'gameMaps' },
    session: session(), notes: [], error: null, job: null,
  };
  generated: { map: number; options: Options; saveTo: SaveTo }[] = [];
  saved: Settings[] = [];
  cancels = 0;
  refuse: string | null = null;
  picked: string | null = null;
  next: SessionView = session();
  folders: (string | null)[] = [];
  private listeners: Partial<Record<keyof BackendEvents, (p: never) => void>> = {};

  send<K extends keyof BackendEvents>(event: K, payload: BackendEvents[K]) {
    (this.listeners[event] as ((p: BackendEvents[K]) => void) | undefined)?.(payload);
  }
  async on<K extends keyof BackendEvents>(event: K, listener: (p: BackendEvents[K]) => void) {
    this.listeners[event] = listener as (p: never) => void;
  }
  async load() { return this.loaded; }
  async setGameFolder(path: string | null) { this.folders.push(path); return this.next; }
  async refresh() { return this.next; }
  async pickGameFolder() { return this.picked; }
  async pickMapFile() { return this.picked; }
  async pickFolder() { return this.picked; }
  async addMapFile(path: string) { return map(99, path.split('\\').pop()!.replace('.bsp', ''), 'Opened files'); }
  async saveSettings(settings: Settings) { this.saved.push(settings); }
  async savePath(id: number, saveTo: SaveTo) { return `${typeof saveTo === 'string' ? saveTo : saveTo.folder}\\${id}.nav`; }
  async generate(id: number, options: Options, saveTo: SaveTo) {
    if (this.refuse) throw this.refuse;
    this.generated.push({ map: id, options, saveTo });
  }
  async cancel() { this.cancels++; }
  async openFolder() {}
}

let backend: FakeBackend;
let app: App;
beforeEach(async () => {
  backend = new FakeBackend();
  app = new App(backend);
  await app.load();
});

describe('starting', () => {
  it('has the session and is idle', () => {
    expect(app.loading).toBe(false);
    expect(app.maps).toHaveLength(2);
    expect(app.phase).toBe('idle');
  });
  it('says why it could not start', async () => {
    backend.load = async () => { throw 'The settings folder could not be read.'; };
    app = new App(backend);
    await app.load();
    expect(app.loading).toBe(false);
    expect(app.trouble).toBe('The settings folder could not be read.');
    expect(app.warnings).toEqual([]);
    expect(app.opened).toBe(false);
  });
  it('shows notes about settings with the warnings', async () => {
    backend.loaded = { ...backend.loaded, notes: ['a'], session: session({ warnings: ['b'] }) };
    app = new App(backend);
    await app.load();
    expect(app.warnings).toEqual(['a', 'b']);
  });
});

describe('whether it can generate', () => {
  it('needs a map', async () => {
    expect(app.blocked).toBe('Choose a map first.');
    await app.select(1);
    expect(app.blocked).toBeNull();
    expect(app.savePath).toBe('gameMaps\\1.nav');
  });
  it('needs valid values', async () => {
    await app.select(1);
    app.setOption('slopeLimit', 7);
    expect(app.problems.slopeLimit).toBeDefined();
    expect(app.blocked).toBe('A value under Advanced is not valid.');
    await app.generate();
    expect(backend.generated).toEqual([]);
  });
});

describe('a job', () => {
  beforeEach(() => app.select(2));

  it('runs, reports and finishes', async () => {
    await app.generate();
    expect(app.phase).toBe('running');
    expect(backend.generated).toMatchObject([{ map: 2, saveTo: 'gameMaps' }]);
    backend.send('progress', { stage: 'sampling', current: 10, total: null, seconds: 7 });
    expect(app.progress?.stage).toBe('sampling');
    backend.send('finished', { ok: summary });
    expect(app.phase).toBe('done');
    expect(app.summary?.areas).toBe(1);
    app.backToOptions();
    expect(app.phase).toBe('idle');
  });
  it('refuses a second one while it runs', async () => {
    await app.generate();
    await app.generate();
    expect(backend.generated).toHaveLength(1);
  });
  it('can finish before the call that started it returns', async () => {
    backend.generate = async () => backend.send('finished', { ok: summary });
    await app.generate();
    expect(app.phase).toBe('done');
  });
  it('keeps to one map while it runs', async () => {
    await app.generate();
    await app.select(1);
    expect(app.selected?.id).toBe(2);
  });
  it('shows an error', async () => {
    await app.generate();
    backend.send('finished', { error: { kind: 'failed', message: 'The folder cannot be written to.' } });
    expect(app.phase).toBe('error');
    expect(app.error?.message).toBe('The folder cannot be written to.');
  });
  it('shows a refusal to start', async () => {
    backend.refuse = 'A map is already being generated.';
    await app.generate();
    expect(app.phase).toBe('error');
    expect(app.error).toEqual({ kind: 'failed', message: 'A map is already being generated.' });
  });
  it('can be cancelled', async () => {
    await app.generate();
    await app.cancel();
    expect(app.cancelling).toBe(true);
    await app.cancel();
    expect(backend.cancels).toBe(1);
    expect(app.phase).toBe('running');
    backend.send('finished', { error: { kind: 'cancelled', message: '' } });
    expect(app.phase).toBe('idle');
    expect(app.cancelling).toBe(false);
    expect(app.notice).toBe('Cancelled. Nothing was saved.');
  });
  it('has nothing to cancel when idle', async () => {
    await app.cancel();
    expect(backend.cancels).toBe(0);
  });
  it('runs again from all walkable ground', async () => {
    await app.generate();
    backend.send('finished', { error: { kind: 'noSpawn', message: 'x' } });
    await app.generateFromAllGround();
    expect(app.options.seedAllWalkable).toBe(true);
    expect(backend.generated[1]?.options.seedAllWalkable).toBe(true);
    expect(app.phase).toBe('running');
  });
  it('gives way to the options when another map is chosen', async () => {
    await app.generate();
    backend.send('finished', { ok: summary });
    await app.select(1);
    expect(app.phase).toBe('idle');
  });
  it('ignores a stray event', () => {
    backend.send('finished', { ok: summary });
    backend.send('progress', { stage: 'saving', current: 0, total: null, seconds: 0 });
    expect(app.phase).toBe('idle');
  });
});

describe('options', () => {
  it('follow the preset, and give Custom after a change', () => {
    expect(app.preset).toBe('gmod');
    app.setPreset('meshOnly');
    expect(app.options.visibility).toBe(false);
    app.setPreset('full');
    expect(app.options.encounterSpots).toBe(true);
    app.setOption('deathDrop', 200);
    expect(app.preset).toBe('custom');
    app.resetOptions();
    expect(app.preset).toBe('gmod');
  });
  it('turn off what needs hiding spots along with them', () => {
    app.setPreset('full');
    app.setOption('hidingSpots', false);
    expect([app.options.sniperSpots, app.options.encounterSpots]).toEqual([false, false]);
    expect(app.problems).toEqual({});
  });
  it('are saved', async () => {
    app.setOption('height', 72);
    await app.flush();
    expect(backend.saved.at(-1)?.options.height).toBe(72);
  });
  it('cycle the theme and remember it', async () => {
    const seen = [1, 2, 3].map(() => { app.cycleTheme(); return app.theme; });
    expect(seen).toEqual(['light', 'dark', 'system']);
    await app.flush();
    expect(backend.saved).not.toHaveLength(0);
  });
});

describe('folders and files', () => {
  it('opens a map file and selects it', async () => {
    backend.picked = 'C:\\maps\\my_map.bsp';
    await app.browse();
    expect(app.selected?.name).toBe('my_map');
    expect(app.maps[0]?.id).toBe(99);
  });
  it('keeps the selection over a refresh that gives new numbers', async () => {
    await app.select(2);
    backend.next = session({ maps: [map(7, 'gm_flatgrass'), map(8, 'zz')] });
    await app.refresh();
    expect(app.selected?.id).toBe(7);
  });
  it('opens a chosen file again if a refresh drops it', async () => {
    backend.picked = 'C:\\maps\\my_map.bsp';
    await app.browse();
    await app.refresh();
    expect(app.selected?.name).toBe('my_map');
  });
  it('goes back to the working folder when the chosen one is no good', async () => {
    backend.picked = 'C:\\Windows';
    backend.setGameFolder = async (path) => { backend.folders.push(path); return path === 'C:\\Windows' ? session({ gameFolder: null, maps: [] }) : session(); };
    await app.changeGameFolder();
    expect(backend.folders).toEqual(['C:\\Windows', 'D:\\GarrysMod']);
    expect(app.maps).toHaveLength(2);
    expect(app.trouble).toBe("C:\\Windows is not a Garry's Mod folder.");
  });
  it('saves to a chosen folder', async () => {
    await app.select(1);
    backend.picked = 'E:\\navs';
    await app.chooseSaveFolder();
    expect(app.saveTo).toEqual({ folder: 'E:\\navs' });
    expect(app.savePath).toBe('E:\\navs\\1.nav');
  });
});

describe('before the settings are known', () => {
  /** Lets the test decide when loading ends. */
  function slowly() {
    let end!: (loaded: Loaded) => void;
    let fail!: (why: unknown) => void;
    backend.load = () => new Promise((done, failed) => { end = done; fail = failed; });
    app = new App(backend);
    const loading = app.load();
    return { loading, end: () => end(backend.loaded), fail: (why: unknown) => fail(why) };
  }
  const touchEverything = async () => {
    app.cycleTheme();
    app.setPreset('full');
    await app.setSaveTo('besideMap');
    await app.flush();
  };

  it('saves nothing while they load', async () => {
    const { loading, end } = slowly();
    await Promise.resolve();
    expect(app.starting).toBe(true);
    await touchEverything();
    end();
    await loading;
    await app.flush();
    expect(backend.saved).toEqual([]);
    expect([app.starting, app.preset, app.theme]).toEqual([false, 'gmod', 'system']);
  });
  it('saves nothing after they could not be loaded', async () => {
    const { loading, fail } = slowly();
    await Promise.resolve();
    await Promise.resolve();
    fail('No.');
    await loading;
    await touchEverything();
    expect(backend.saved).toEqual([]);
  });
  it('loads them when a refresh is asked for after that', async () => {
    const load = backend.load;
    backend.load = async () => { throw 'No.'; };
    app = new App(backend);
    await app.load();
    backend.load = load;
    backend.loaded.settings.theme = 'dark';
    await app.refresh();
    expect([app.theme, app.opened, app.trouble]).toEqual(['dark', true, '']);
    app.cycleTheme();
    await app.flush();
    expect(backend.saved).toHaveLength(1);
  });
});

describe('a page that is loaded again while a job runs', () => {
  const progress = { stage: 'sampling', current: 10, total: null, seconds: 7 } as const;
  const again = async (job: Loaded['job']) => {
    backend.loaded = { ...backend.loaded, job };
    app = new App(backend);
    await app.load();
  };

  it('shows the job, and can cancel it', async () => {
    await again({ map: 2, progress, finished: null });
    expect([app.phase, app.selected?.name, app.progress, app.savePath]).toEqual(['running', 'gm_flatgrass', progress, 'gameMaps\\2.nav']);
    expect([app.loading, app.trouble]).toEqual([false, '']);
    expect(performance.now() - app.startedAt).toBeGreaterThanOrEqual(7000);
    await app.cancel();
    expect(backend.cancels).toBe(1);
    backend.send('finished', { error: { kind: 'cancelled', message: '' } });
    expect([app.phase, app.notice]).toEqual(['idle', 'Cancelled. Nothing was saved.']);
  });
  it('shows a job of which nothing was heard yet', async () => {
    await again({ map: 1, progress: null, finished: null });
    expect([app.phase, app.progress]).toEqual(['running', null]);
    backend.send('finished', { ok: summary });
    expect(app.phase).toBe('done');
  });
  it('shows the end that came while it was away', async () => {
    await again({ map: 2, progress, finished: { ok: summary } });
    expect([app.phase, app.selected?.id, app.summary]).toEqual(['done', 2, summary]);
    // The event may be on its way still.
    backend.send('finished', { ok: { ...summary, areas: 9 } });
    expect(app.summary?.areas).toBe(1);
  });
  it('does not miss an end that comes before the answer', async () => {
    backend.load = async () => {
      const loaded = { ...backend.loaded, job: { map: 2, progress, finished: null } };
      backend.send('progress', progress);
      backend.send('finished', { ok: summary });
      return loaded;
    };
    app = new App(backend);
    await app.load();
    expect([app.phase, app.summary?.areas]).toEqual(['done', 1]);
  });
});

describe('settings with maps that could not be read', () => {
  it.each([
    [{ kind: 'cancelled', message: 'Cancelled.' }, '', true],
    [{ kind: 'failed', message: 'No.' }, 'No.', false],
  ] as const)('are used and saved: %j', async (error, trouble, loadCancelled) => {
    backend.loaded = { ...backend.loaded, session: null, error, notes: ['a'] };
    backend.loaded.settings = { ...backend.loaded.settings, theme: 'dark', saveTo: 'besideMap' };
    app = new App(backend);
    await app.load();
    expect([app.theme, app.saveTo, app.warnings, app.starting, app.opened]).toEqual(['dark', 'besideMap', ['a'], false, false]);
    expect([app.trouble, app.loadCancelled]).toEqual([trouble, loadCancelled]);
    app.setOption('height', 72);
    await app.flush();
    expect(backend.saved.at(-1)).toMatchObject({ theme: 'dark', saveTo: 'besideMap', options: { height: 72 } });
    await app.refresh();
    expect([app.maps.length, app.opened, app.options.height]).toEqual([2, true, 72]);
  });
});

describe('cancelling while the maps are read', () => {
  const cancelled = { kind: 'cancelled', message: 'Cancelled.' };

  it('says so when there was nothing before', async () => {
    let fail!: (why: unknown) => void;
    backend.load = () => new Promise((_, failed) => { fail = failed; });
    app = new App(backend);
    const loading = app.load();
    await app.cancel();
    await app.cancel();
    expect(backend.cancels).toBe(1);
    expect(app.cancelling).toBe(true);
    fail(cancelled);
    await loading;
    expect([app.loading, app.cancelling, app.opened, app.trouble]).toEqual([false, false, false, '']);
    expect(app.loadCancelled).toBe(true);
  });
  it('keeps the maps there were', async () => {
    await app.select(2);
    for (const again of [() => app.refresh(), () => app.changeGameFolder()]) {
      backend.picked = 'E:\\Other';
      backend.refresh = backend.setGameFolder = async () => { throw cancelled; };
      await again();
      expect(app.maps).toHaveLength(2);
      expect(app.selected?.id).toBe(2);
      expect([app.trouble, app.loadCancelled]).toEqual(['', false]);
    }
  });
});

describe('what goes wrong is said', () => {
  it('when a file cannot be opened', async () => {
    backend.picked = 'C:\\notes.bsp';
    backend.addMapFile = async () => { throw { kind: 'failed', message: 'That is not a map.' }; };
    await app.browse();
    expect(app.trouble).toBe('That is not a map.');
    await app.select(1);
    expect(app.trouble).toBe('');
  });
  it('when there is no telling where to save', async () => {
    backend.savePath = async () => { throw 'The drive is gone.'; };
    await app.select(1);
    expect(app.trouble).toBe('The drive is gone.');
    expect(app.savePath).toBeNull();
  });
  it('when a folder cannot be opened', async () => {
    backend.openFolder = async () => { throw { kind: 'failed', message: 'The folder D:\\x is not there any more.' }; };
    await app.openFolder('D:\\x\\a.nav');
    expect(app.trouble).toBe('The folder D:\\x is not there any more.');
  });
  it('when cancelling fails', async () => {
    await app.select(1);
    await app.generate();
    backend.cancel = async () => { throw 'No answer.'; };
    await app.cancel();
    expect([app.trouble, app.cancelling]).toEqual(['No answer.', false]);
  });
});

it('saves the rest beside an option that is not valid, with the last good options', async () => {
  app.setOption('height', 72);
  app.setOption('height', NaN);
  app.cycleTheme();
  await app.flush();
  expect(backend.saved).toHaveLength(1);
  expect(backend.saved[0]).toMatchObject({ theme: 'light', options: { height: 72 } });
});

describe('a job that starts while a dialog is open', () => {
  it.each(['browse', 'changeGameFolder', 'chooseSaveFolder'] as const)('makes %s do nothing', async (action) => {
    await app.select(1);
    const pick = async () => { await app.generate(); return 'E:\\x.bsp'; };
    backend.pickMapFile = backend.pickGameFolder = backend.pickFolder = pick;
    await app[action]();
    expect(app.selected?.id).toBe(1);
    expect(backend.folders).toEqual([]);
    expect(app.saveTo).toBe('gameMaps');
  });
});

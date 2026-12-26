// Stands in for the rest of the app in a browser, for tests and screenshots.
// `?state=` picks what it starts with, `?theme=` the theme, and `?areas=` the least
// number of areas in the preview.

import type { Backend, BackendEvents } from './backend';
import { mockMaps } from './mock-maps';
import { mockMesh } from './mock-mesh';
import { defaultOptions } from './options';
import { boundsOf } from './preview';
import type { App } from './state.svelte';
import type { AreaRect, JobError, Loaded, MapRow, Options, Progress, SaveTo, SessionView, Stage, Summary, Theme } from './types';

const STATES = ['notfound', 'empty', 'error-nospawn', 'many', 'running', 'done', 'loading', 'failed', 'badfile', 'nofolder'] as const;
type State = (typeof STATES)[number] | null;

const GAME_FOLDER = 'D:\\SteamLibrary\\steamapps\\common\\GarrysMod';
const LOOKED_IN = [
  'C:\\Program Files (x86)\\Steam',
  'C:\\Program Files (x86)\\Steam\\steamapps\\common\\GarrysMod',
  'D:\\SteamLibrary\\steamapps\\common\\GarrysMod',
];

const SOURCES = ['garrysmod', 'darkrp-city-pack', 'ttt-classics', 'gm_bigcity', 'Rockford (roleplay map)'];

/** What a job goes through: stage, highest count, how many there are, and for how many ticks. */
const STEPS: [Stage, number, number | null, number][] = [
  ['readingMap', 0, null, 3],
  ['loadingContent', 312, 312, 5],
  ['loadingProps', 846, 846, 6],
  ['sampling', 58_214, null, 24],
  ['creatingAreas', 9, 9, 9],
  ['analyzing', 10_236, 10_236, 12],
  ['saving', 0, null, 2],
];
const TICK = 60;
const HELD: Progress = { stage: 'sampling', current: 41_200, total: null, seconds: 7 };

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

export class MockBackend implements Backend {
  private readonly state: State;
  private readonly theme: Theme;
  private readonly areas: number;
  private readonly listeners: { [K in keyof BackendEvents]: ((payload: BackendEvents[K]) => void)[] } = {
    progress: [],
    finished: [],
    sessionProgress: [],
  };
  private session: SessionView;
  private running = false;
  private cancelled = false;
  private stayed = false;
  /** Skips the wait, so that a page can open on the end of a job. */
  private hurry = false;

  constructor(query: string) {
    const params = new URLSearchParams(query);
    this.state = STATES.find((state) => state === params.get('state')) ?? null;
    const theme = params.get('theme');
    this.theme = theme === 'light' || theme === 'dark' ? theme : 'system';
    this.areas = Number(params.get('areas') ?? 0);
    this.session = this.found();
    if (this.state === 'notfound') {
      this.session = { gameFolder: null, lookedIn: LOOKED_IN, maps: [], warnings: [], otherGames: [] };
    }
    if (this.state === 'empty') this.session = { ...this.found(), maps: [], warnings: [] };
  }

  /** Brings the window to the state that was asked for. */
  async play(app: App) {
    if (!this.state || !['running', 'done', 'error-nospawn', 'nofolder'].includes(this.state)) return;
    const map = app.maps.find((m) => m.name === 'rp_downtown_v4c_v2');
    if (!map) return;
    this.hurry = true;
    await app.select(map.id);
    await app.generate();
  }

  async load(): Promise<Loaded> {
    const settings = { gameFolder: null, theme: this.theme, options: defaultOptions(), saveTo: 'gameMaps' as const };
    const loaded = { settings, notes: [], job: null };
    try {
      if (this.state === 'failed') throw { kind: 'failed', message: 'The Steam folder could not be read. Access is denied.' };
      await this.openSources(this.state === null ? 4 : 0);
    } catch (error) {
      return { ...loaded, session: null, error: error as JobError };
    }
    return { ...loaded, session: this.session, error: null };
  }

  async setGameFolder() {
    await this.openSources(2);
    return (this.session = this.found());
  }
  async refresh() {
    await this.openSources(2);
    return this.session;
  }

  /** Reports sources as they are opened. The first time in the loading state, it stays at the twelfth. */
  private async openSources(count: number) {
    this.cancelled = false;
    const stay = this.state === 'loading' && !this.stayed;
    this.stayed = true;
    const total = stay ? 340 : count;
    for (let index = 0; index < total && !this.cancelled; index++) {
      this.send('sessionProgress', { name: SOURCES[index % SOURCES.length]!, index, total });
      while (stay && index === 11 && !this.cancelled) await wait(TICK);
      await wait(stay ? 10 : 40);
    }
    if (this.cancelled) throw { kind: 'cancelled', message: 'Cancelled.' };
  }

  async pickGameFolder() {
    return GAME_FOLDER;
  }
  async pickMapFile() {
    return `C:\\Users\\Sam\\Downloads\\${this.state === 'badfile' ? 'notes' : 'gm_boreas'}.bsp`;
  }
  async pickFolder() {
    return 'E:\\Server\\garrysmod\\maps';
  }

  async addMapFile(path: string): Promise<MapRow> {
    if (this.state === 'badfile') throw `${path} is not a Source map.`;
    const name = path.slice(path.lastIndexOf('\\') + 1).replace(/\.bsp$/i, '');
    const known = this.session.maps.find((map) => map.name === name);
    if (known) return known;
    const map = { id: 100_000, name, group: 'Opened files', nav: '', size: 61_341_696 };
    this.session = { ...this.session, maps: [map, ...this.session.maps] };
    return map;
  }
  async saveSettings() {}
  async savePath(id: number, saveTo: SaveTo) {
    const name = this.session.maps.find((map) => map.id === id)?.name;
    if (name === undefined) return null;
    if (typeof saveTo === 'object') return `${saveTo.folder}\\${name}.nav`;
    const beside = 'C:\\Users\\Sam\\Downloads';
    const folder = saveTo === 'besideMap' || !this.session.gameFolder ? beside : `${this.session.gameFolder}\\garrysmod\\maps`;
    return `${folder}\\${name}.nav`;
  }

  async generate(id: number, options: Options, saveTo: SaveTo) {
    if (this.running) throw 'A map is already being generated.';
    this.running = true;
    this.cancelled = false;
    void this.run(id, options, saveTo);
  }
  async cancel() {
    this.cancelled = true;
  }
  async openFolder(path: string) {
    if (this.state === 'nofolder') throw { kind: 'failed', message: `The folder ${path.slice(0, path.lastIndexOf('\\'))} is not there any more.` };
  }

  async on<K extends keyof BackendEvents>(event: K, listener: (payload: BackendEvents[K]) => void) {
    this.listeners[event].push(listener);
  }

  private send<K extends keyof BackendEvents>(event: K, payload: BackendEvents[K]) {
    for (const listener of this.listeners[event]) listener(payload);
  }

  private async run(id: number, options: Options, saveTo: SaveTo) {
    const hurry = this.hurry;
    this.hurry = false;
    const started = performance.now();
    const analysis = options.hidingSpots || options.visibility;
    if (hurry && this.state === 'running') {
      this.send('progress', HELD);
      while (!this.cancelled) await wait(TICK);
    }
    for (const [stage, highest, total, ticks] of STEPS) {
      if (hurry || (stage === 'analyzing' && !analysis)) continue;
      for (let tick = 0; tick < ticks && !this.cancelled; tick++) {
        const current = Math.round((highest * (tick + 1)) / ticks);
        this.send('progress', { stage, current, total, seconds: (performance.now() - started) / 1000 });
        await wait(TICK);
      }
    }
    const path = (await this.savePath(id, saveTo)) ?? '';
    this.running = false;
    if (this.cancelled) {
      this.send('finished', { error: { kind: 'cancelled', message: 'Cancelled.' } });
    } else if (this.state === 'error-nospawn' && !options.seedAllWalkable) {
      const message = 'The map has no spawn point to start from.';
      this.send('finished', { error: { kind: 'noSpawn', message } });
    } else {
      this.send('finished', { ok: summarise(path, options, mockMesh(this.areas), hurry ? 38.4 : (performance.now() - started) / 1000) });
    }
  }

  private found(): SessionView {
    return {
      gameFolder: GAME_FOLDER,
      lookedIn: [],
      maps: mockMaps(this.state === 'many' ? 5000 : 300),
      warnings: [
        'D:\\SteamLibrary\\steamapps\\workshop\\content\\4000\\2917346582\\harbor.gma could not be opened: the file is cut short.',
      ],
      otherGames: ['Counter-Strike: Source', 'Half-Life 2'],
    };
  }
}

function summarise(savedTo: string, options: Options, preview: AreaRect[], seconds: number): Summary {
  const { x0, y0, x1, y1 } = boundsOf(preview);
  return {
    areas: preview.length,
    connections: Math.round(preview.length * 2.89),
    ladders: options.ladders ? 14 : 0,
    nodes: 58_214,
    hidingSpots: options.hidingSpots ? 1_286 : 0,
    visibility: options.visibility,
    removedAreas: options.cleanTinyAreas ? 37 : 0,
    seconds,
    savedTo,
    backup: `${savedTo}.2026-12-25_1430.bak`,
    startedFrom: options.seedAllWalkable ? null : 'info_player_terrorist',
    seedAll: options.seedAllWalkable,
    props: [812, options.dynamicProps ? 22 : 0, options.looseProps ? 64 : 0],
    skipped: [
      { model: 'models/props_downtown/awning_corner01.mdl', reason: 'model not found', count: 6 },
      { model: 'models/props_downtown/metal_window03.mdl', reason: 'model not found', count: 4 },
      { model: 'models/props_urban/fire_escape_wide_upper.mdl', reason: 'model not found', count: 2 },
    ],
    warnings: [],
    preview,
    bounds: [x0, y0, x1, y1],
  };
}

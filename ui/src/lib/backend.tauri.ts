import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Backend, BackendEvents } from './backend';

const EVENT_NAMES: Record<keyof BackendEvents, string> = {
  progress: 'progress',
  finished: 'finished',
  sessionProgress: 'session_progress',
};

export const tauriBackend: Backend = {
  load: () => invoke('load'),
  setGameFolder: (path) => invoke('set_game_folder', { path }),
  refresh: () => invoke('refresh'),
  pickGameFolder: () => invoke('pick_game_folder'),
  pickMapFile: () => invoke('pick_map_file'),
  pickFolder: () => invoke('pick_folder'),
  addMapFile: (path) => invoke('add_map_file', { path }),
  saveSettings: (settings) => invoke('save_settings', { settings }),
  savePath: (map, saveTo) => invoke('save_path', { map, saveTo }),
  generate: (map, options, saveTo) => invoke('generate', { map, options, saveTo }),
  cancel: () => invoke('cancel'),
  openFolder: (path) => invoke('open_folder', { path }),
  async on(event, listener) {
    await listen<Parameters<typeof listener>[0]>(EVENT_NAMES[event], (e) => listener(e.payload));
  },
};

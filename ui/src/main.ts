import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { App as Store } from './lib/state.svelte';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

async function start() {
  if (window.__TAURI_INTERNALS__) {
    const { tauriBackend } = await import('./lib/backend.tauri');
    show(new Store(tauriBackend));
    return;
  }
  const { MockBackend } = await import('./lib/backend.mock');
  const mock = new MockBackend(location.search);
  const app = new Store(mock);
  await show(app);
  await mock.play(app);
}

function show(app: Store) {
  mount(App, { target: document.getElementById('app')!, props: { app } });
  return app.load();
}

void start();

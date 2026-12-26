// The parts of the WebDriver protocol that the test uses, and the app under it.
import { spawn } from 'node:child_process';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { existsSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
import { appPid, hasEnded, killTree, onWindows } from './desktop.mjs';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const PORT = Number(process.env.E2E_PORT ?? 4444);
const SERVER = `http://127.0.0.1:${PORT}`;
/** Where WebView2 can be watched and worked. */
const DEBUGGER = `127.0.0.1:${PORT + 1}`;
/** Longer than any answer takes, so that a driver that hangs is an error. */
const TIMEOUT = 120_000;

async function call(method, path, body) {
  const response = await fetch(`${SERVER}${path}`, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(TIMEOUT),
  });
  const text = await response.text();
  let value;
  try {
    ({ value } = JSON.parse(text));
  } catch {
    throw new Error(`${method} ${path}: ${response.status} ${text}`);
  }
  if (!response.ok) throw new Error(`${method} ${path}: ${value?.error}: ${value?.message}`);
  return value;
}

/** Asks again until the answer is truthy, and gives it. */
export async function until(what, ask, seconds = 20) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    try {
      const answer = await ask();
      if (answer) return answer;
      last = undefined;
    } catch (error) {
      last = error;
    }
    await sleep(50);
  }
  throw new Error(`waited ${seconds} s for: ${what}${last ? ` (${last.message})` : ''}`);
}

/** Starts what drives the web view. */
export async function startDriver(env, log) {
  const installed = join(homedir(), '.cargo/bin/tauri-driver');
  const linux = existsSync(installed) ? installed : 'tauri-driver';
  const [program, ...args] = onWindows
    ? [process.env.E2E_NATIVE_DRIVER ?? 'msedgedriver.exe', `--port=${PORT}`, `--log-path=${log}`]
    : [linux, '--port', String(PORT), '--native-port', String(PORT + 1)];
  // Its own process group, so that the native driver under it ends with it.
  const driver = spawn(program, args, {
    // tauri-driver gives its environment to the app.
    env: { ...process.env, ...env },
    stdio: ['ignore', 'inherit', 'inherit'],
    detached: !onWindows,
  });
  const stop = () => killTree(driver.pid);
  try {
    await until('the driver', () => call('GET', '/status'));
  } catch (error) {
    stop();
    throw error;
  }
  return stop;
}

/** The app in its window. */
export class Window {
  static async open(application, env) {
    if (onWindows) return Window.attach(application, env);
    const { sessionId } = await call('POST', '/session', {
      capabilities: { alwaysMatch: { 'tauri:options': { application } } },
    });
    return new Window(sessionId, appPid());
  }

  /**
   * Starts the app and connects to it. The driver could start it, as on Linux, but
   * then tells WebView2 how to be reached in the environment only, which WebView2
   * does not heed in an app that runs as administrator, as all do on GitHub.
   */
  static async attach(application, env) {
    const app = spawn(application, [], {
      env: { ...process.env, ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT + 1}` },
      stdio: 'ignore',
    });
    try {
      await until('the page of the app', async () => {
        const targets = await (await fetch(`http://${DEBUGGER}/json/list`, { signal: AbortSignal.timeout(5000) })).json();
        return targets.some((target) => target.type === 'page' && target.url.includes('tauri.localhost'));
      }, 60);
      const { sessionId } = await call('POST', '/session', {
        capabilities: { alwaysMatch: { browserName: 'webview2', 'ms:edgeOptions': { debuggerAddress: DEBUGGER } } },
      });
      return new Window(sessionId, app.pid);
    } catch (error) {
      error.message += app.exitCode === null ? '; the app runs' : `; the app ended with ${app.exitCode}`;
      error.pid = app.pid;
      throw error;
    }
  }

  constructor(id, pid) {
    this.id = id;
    this.pid = pid;
  }

  async run(script, ...args) {
    return call('POST', `/session/${this.id}/execute/sync`, { script, args });
  }

  async find(xpath) {
    const found = await call('POST', `/session/${this.id}/element`, { using: 'xpath', value: xpath });
    return found[ELEMENT];
  }

  async click(xpath) {
    await until(`something to click: ${xpath}`, async () => {
      const element = await this.find(xpath);
      if (!(await call('GET', `/session/${this.id}/element/${element}/enabled`))) return false;
      await call('POST', `/session/${this.id}/element/${element}/click`, {});
      return true;
    });
  }

  /** Presses keys in a field. `Ctrl+` before a key holds that down; other text is typed. */
  async keys(xpath, ...keys) {
    const element = await this.find(xpath);
    for (const key of keys) {
      // As WebDriver writes Control, and that all keys are let go.
      const text = key.startsWith('Ctrl+') ? `\uE009${key.slice(5)}\uE000` : key;
      await call('POST', `/session/${this.id}/element/${element}/value`, { text });
    }
  }

  press(name) {
    return this.click(`//button[normalize-space()=${JSON.stringify(name)}]`);
  }

  /** What can be read in the window. Long paths are shown without their middle, so these come whole at the end. */
  text() {
    return this.run(`return [document.body.innerText, ...[...document.querySelectorAll('.path')].map((e) => e.title)].join('\\n')`);
  }

  sees(text, seconds) {
    return until(
      `the text ${text}`,
      async () => {
        const all = await this.text();
        return text instanceof RegExp ? all.match(text) : all.includes(text);
      },
      seconds,
    );
  }

  /** Calls a command of the shell as the interface does. Gives { ok } or { error }. */
  async invoke(command, args = {}) {
    return call('POST', `/session/${this.id}/execute/async`, {
      script: `const done = arguments[2];
        window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1])
          .then((ok) => done({ ok }), (error) => done({ error }));`,
      args: [command, args],
    });
  }

  /** Loads the page again, as F5 in a browser would. The app goes on. */
  async reload() {
    await call('POST', `/session/${this.id}/refresh`, {});
  }

  async screenshot() {
    return Buffer.from(await call('GET', `/session/${this.id}/screenshot`), 'base64');
  }

  /** Stops the app at once. */
  async end() {
    // Its number may belong to another process by the second time.
    if (this.isOver) return;
    this.isOver = true;
    await call('DELETE', `/session/${this.id}`).catch(() => {});
    if (onWindows && !hasEnded(this.pid)) {
      killTree(this.pid);
      await until('the app to be gone', () => hasEnded(this.pid));
    }
  }
}

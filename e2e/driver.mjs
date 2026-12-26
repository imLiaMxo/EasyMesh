// The parts of the WebDriver protocol that the test uses, and the app under it.
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { existsSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const PORT = Number(process.env.E2E_PORT ?? 4444);
const SERVER = `http://127.0.0.1:${PORT}`;

async function call(method, path, body) {
  const response = await fetch(`${SERVER}${path}`, {
    method,
    headers: { 'content-type': 'application/json' },
    body: body && JSON.stringify(body),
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

/** Starts tauri-driver. The app gets its environment from it. */
export async function startDriver(env) {
  const installed = join(homedir(), '.cargo/bin/tauri-driver');
  const args = ['--port', String(PORT), '--native-port', String(PORT + 1)];
  // Its own process group, so that the native driver under it ends with it.
  const driver = spawn(existsSync(installed) ? installed : 'tauri-driver', args, {
    env: { ...process.env, ...env },
    stdio: ['ignore', 'inherit', 'inherit'],
    detached: true,
  });
  await until('tauri-driver', () => call('GET', '/status'));
  return () => {
    try {
      process.kill(-driver.pid);
    } catch {
      // It has ended by itself.
    }
  };
}

/** The app in its window. */
export class Window {
  static async open(application) {
    const { sessionId } = await call('POST', '/session', {
      capabilities: { alwaysMatch: { 'tauri:options': { application } } },
    });
    return new Window(sessionId);
  }

  constructor(id) {
    this.id = id;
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

  async screenshot() {
    return Buffer.from(await call('GET', `/session/${this.id}/screenshot`), 'base64');
  }

  /** Stops the app at once. */
  end() {
    return call('DELETE', `/session/${this.id}`).catch(() => {});
  }
}

/** See x11.py. */
export function startX11() {
  const child = spawn('python3', [fileURLToPath(new URL('x11.py', import.meta.url))], {
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const answers = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  return {
    async tell(...command) {
      child.stdin.write(`${command.join('\t')}\n`);
      const { value } = await answers.next();
      if (value !== 'ok') throw new Error(`x11.py ${command[0]}: ${value}`);
    },
    stop: () => child.kill(),
  };
}

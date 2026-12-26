// What differs between Linux and Windows around the app's window.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

export const onWindows = process.platform === 'win32';

const output = { stdio: ['ignore', 'pipe', 'ignore'], encoding: 'utf8' };

/** The process of the app that was started last. */
export function appPid() {
  if (!onWindows) return Number(execFileSync('pgrep', ['-n', '-x', 'easymesh'], output));
  const list = execFileSync('tasklist', ['/FI', 'IMAGENAME eq easymesh.exe', '/FO', 'CSV', '/NH'], output);
  const pids = [...list.matchAll(/^"easymesh\.exe","(\d+)"/gim)].map((m) => Number(m[1]));
  if (pids.length !== 1) throw new Error(`the app runs ${pids.length} times`);
  return pids[0];
}

export function hasEnded(pid) {
  if (!onWindows) return !existsSync(`/proc/${pid}`) || readFileSync(`/proc/${pid}/stat`, 'utf8').includes(') Z ');
  try {
    process.kill(pid, 0);
    return false;
  } catch {
    return true;
  }
}

/** Ends a process that `spawn` started with `detached: !onWindows`, and all under it. */
export function killTree(pid) {
  try {
    if (onWindows) execFileSync('taskkill', ['/T', '/F', '/PID', String(pid)], { stdio: 'ignore' });
    else process.kill(-pid);
  } catch {
    // It has ended by itself.
  }
}

/** Starts what works windows and native dialogs. See x11.py and windows.ps1. */
export function startDesktop() {
  const script = fileURLToPath(new URL(onWindows ? 'windows.ps1' : 'x11.py', import.meta.url));
  const [program, ...args] = onWindows
    ? ['powershell.exe', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', script]
    : ['python3', script];
  const child = spawn(program, args, { stdio: ['pipe', 'pipe', 'inherit'] });
  const answers = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const tell = async (...command) => {
    child.stdin.write(`${command.join('\t')}\n`);
    const { value } = await answers.next();
    if (value !== 'ok') throw new Error(`${command[0]}: ${value}`);
  };
  return {
    tell,
    /** Writes a picture of the whole screen. */
    async screen(file) {
      if (onWindows) await tell('screen', file);
      else execFileSync('import', ['-window', 'root', file]);
    },
    stop: () => child.kill(),
  };
}

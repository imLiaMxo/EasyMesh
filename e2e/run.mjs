// Drives the real window of the app, on Linux and Windows. See README.md.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import {
  appendFileSync, chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { hasEnded, killTree, onWindows, startDesktop, webViewCommands } from './desktop.mjs';
import { Window, startDriver, until } from './driver.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = join(root, 'e2e/out');
// On Windows this is the app that is given to people.
const profile = onWindows ? 'release' : 'debug';
const exe = onWindows ? '.exe' : '';
const app = resolve(process.env.E2E_APP ?? join(root, `src-tauri/target/${profile}/easymesh${exe}`));
const cli = join(root, `target/${profile}/easymesh-cli${exe}`);
const realMap = join(root, '.reference/maps/dm_lockdown.bsp');
const TITLE = 'EasyMesh';
const IDENTIFIER = 'io.github.imliamxo.easymesh';

// Far from UTC, to see that the names of backups have the local time. The app gets it
// too. On Windows it is a setting of the machine, which the workflow makes.
if (!onWindows) process.env.TZ = 'Asia/Kolkata';

const quiet = { cwd: root, stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' };
const cargo = (...args) => execFileSync('cargo', [...args], { ...quiet, stdio: ['ignore', 'pipe', 'pipe'] });

if (!onWindows && !process.env.DISPLAY) throw new Error('There is no display. Run this with xvfb-run (see README.md).');

if (!process.argv.includes('--no-build')) {
  console.log('building');
  // npm is a script on Windows, which only a shell starts.
  execFileSync('npm --prefix ui run build', { ...quiet, shell: true });
  const how = onWindows ? ['--release'] : [];
  // Without this feature the app would look for the development server.
  cargo('build', ...how, '--manifest-path', 'src-tauri/Cargo.toml', '--features', 'tauri/custom-protocol');
  cargo('build', ...how, '-p', 'easymesh-cli');
  cargo('build', ...how, '-p', 'easymesh-core', '--example', 'write_fake_steam');
}

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const say = (line) => {
  console.log(line);
  appendFileSync(join(out, 'log.txt'), `${line}\n`);
};

// Windows itself says where the settings go, whatever APPDATA is. So there the
// real folders are used, but only if they are not there yet.
const ownFolders = onWindows ? [join(process.env.APPDATA, IDENTIFIER), join(process.env.LOCALAPPDATA, IDENTIFIER)] : [];
for (const folder of ownFolders) {
  if (existsSync(folder)) throw new Error(`EasyMesh has been used here. Move ${folder} away first.`);
}

const map = (name) => `//*[@role="option"][span[@class][normalize-space()="${name}"] or normalize-space()="${name}"]`;
const themeButton = '//button[starts-with(normalize-space(), "Theme:")]';
const preset = (name) => `//label[normalize-space()="${name}"]`;
const info = (nav) => execFileSync(cli, ['info', nav], quiet);

/**
 * What makes the command-line tool do the same as a preset of the app, or null if it
 * cannot. Without presets it makes the mesh only.
 */
function cliPreset(start) {
  const help = execFileSync(cli, ['generate', '-h'], quiet);
  const names = help.match(/--preset [^[]*(?:\[default[^[]*)?\[possible values: ([^\]]*)\]/)?.[1].split(', ');
  if (!names) return start === 'mesh' ? [] : null;
  const name = names.find((n) => n.startsWith(start)) ?? assert.fail(`no preset ${start} in ${names}`);
  return ['--preset', name];
}
const listOf = (folder) => readdirSync(folder).sort();

/** Writes down what there is to see when something went wrong. */
async function tellFailure(name, error) {
  say(`\n${error.stack}\n`);
  if (window) {
    say(`The window shows:\n${await window.text().catch((e) => e.message)}\n`);
    await window.screenshot().then((png) => writeFileSync(join(out, `${name}.png`), png)).catch(() => {});
  }
  // The other picture will do if this fails.
  await desktop?.screen(join(out, `${name}-screen.png`)).catch(() => {});
  if (error.pid) {
    say(`The web view of the app:\n${webViewCommands()}`);
    killTree(error.pid);
  }
}

// For CI, where a run takes long: says all that is wrong, not only what is first.
const keepGoing = process.argv.includes('--keep-going');
let passed = 0;
let failed = 0;
async function step(what, work) {
  const started = Date.now();
  try {
    await work();
  } catch (error) {
    // Without a window there is nothing to go on with.
    if (!keepGoing || !window) throw error;
    failed += 1;
    say(`FAILED  ${what}`);
    await tellFailure(`failure-${failed}`, error);
    return;
  }
  passed += 1;
  say(`ok ${passed}  ${what} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
}

/** Collects what the content security policy stops. */
const watchPolicy = (window) =>
  window.run(`window.stopped = [];
    document.addEventListener('securitypolicyviolation', (e) => window.stopped.push(e.violatedDirective + ' ' + e.blockedURI));`);

let temp;
let desktop;
let stopDriver;
let window;

try {
  temp = realpathSync.native(mkdtempSync(join(tmpdir(), 'easymesh-e2e-')));
  const steam = join(temp, 'steam');
  const game = join(steam, 'steamapps/common/GarrysMod');
  const maps = join(game, 'garrysmod/maps');
  const elsewhere = join(temp, 'elsewhere');
  const config = onWindows ? process.env.APPDATA : join(temp, 'config');
  const settingsFile = join(config, IDENTIFIER, 'settings.json');
  const opened = join(temp, 'opened.txt');

  execFileSync(join(root, `target/${profile}/examples/write_fake_steam${exe}`), [steam]);
  mkdirSync(elsewhere);
  const chosen = join(temp, 'chosen');
  mkdirSync(chosen);
  copyFileSync(join(maps, 'flat_room.bsp'), join(elsewhere, 'other_room.bsp'));
  const hasRealMap = existsSync(realMap);
  if (hasRealMap) copyFileSync(realMap, join(maps, 'dm_lockdown.bsp'));

  const env = { EASYMESH_STEAM_ROOTS: steam };
  if (!onWindows) {
    // What the app would open a folder with.
    const bin = join(temp, 'bin');
    mkdirSync(bin);
    writeFileSync(join(bin, 'xdg-open'), `#!/bin/sh\necho "$1" >> "${opened}"\n`);
    chmodSync(join(bin, 'xdg-open'), 0o755);
    Object.assign(env, {
      XDG_CONFIG_HOME: config,
      XDG_DATA_HOME: join(temp, 'data'),
      XDG_CACHE_HOME: join(temp, 'cache'),
      PATH: `${bin}:${process.env.PATH}`,
      // The file manager of whoever runs this is left alone.
      GSETTINGS_BACKEND: 'memory',
      DBUS_SESSION_BUS_ADDRESS: 'disabled:',
    });
  }

  const savedSettings = () => JSON.parse(readFileSync(settingsFile, 'utf8'));

  desktop = startDesktop();
  stopDriver = await startDriver(env, join(out, 'driver.log'));
  await step('the header shows the game folder and the list its maps', async () => {
    window = await Window.open(app, env);
    await window.sees('flat_room');
    await watchPolicy(window);
    const text = await window.text();
    assert.ok(text.includes(game), text);
    assert.ok(text.includes("Garry's Mod"));
    for (const name of ['flat_room', 'no_spawn']) assert.ok(text.includes(name), text);
    assert.equal(await window.run('return document.title'), TITLE);
    const [width, height] = await window.run('return [innerWidth, innerHeight]');
    assert.deepEqual([width, height], [900, 640]);
    assert.equal(await window.run(`return document.querySelector('input[name="preset"]:checked').parentElement.innerText.trim()`), 'Same as GMod');
  });

  await step('the styles are in force', async () => {
    const [font, background] = await window.run(`const style = getComputedStyle(document.documentElement);
      return [style.fontFamily, style.backgroundColor]`);
    assert.match(font, /Segoe UI/);
    assert.notEqual(background, 'rgba(0, 0, 0, 0)');
  });

  await step('text in the search field can be typed, replaced and pasted', async () => {
    const field = '//input[@type="search"]';
    const holds = () => window.run('return document.querySelector("input[type=search]").value');
    const names = () => window.run('return [...document.querySelectorAll("[role=option] .name")].map((e) => e.textContent)');
    await window.keys(field, 'flat');
    assert.equal(await holds(), 'flat');
    await until('the list to be searched', async () => String(await names()) === 'flat_room');
    await window.keys(field, 'Ctrl+a', 'spawn');
    assert.equal(await holds(), 'spawn');
    await until('the list to be searched again', async () => String(await names()) === 'no_spawn');
    // Cut, then paste twice.
    await window.keys(field, 'Ctrl+a', 'Ctrl+x');
    assert.equal(await holds(), '');
    await window.keys(field, 'Ctrl+v', 'Ctrl+v');
    assert.equal(await holds(), 'spawnspawn');
    await window.keys(field, 'Ctrl+a', '\uE003');
    assert.equal(await holds(), '');
    await window.sees('flat_room');
  });

  // What the command-line tool makes of the same map.
  const expected = join(temp, 'expected.nav');
  const cliMakes = (name, options) =>
    execFileSync(cli, ['generate', join(maps, `${name}.bsp`), '-o', expected, '--game', game, ...options], { ...quiet, stdio: 'pipe' });
  cliMakes('flat_room', cliPreset('mesh'));
  const areas = info(expected).match(/^areas (\d+)$/m)[1];
  const nav = join(maps, 'flat_room.nav');

  /** The path after "Saved to" is that of a file. What is seen of it may lack the middle. */
  const seesSavedPath = async (file) => {
    const [whole, shown] = await window.run(`const path = document.querySelector('.saved .path');
      return [path.title, path.querySelector('.shown').textContent]`);
    assert.equal(whole, file);
    assert.equal(realpathSync.native(whole), whole);
    const [start, end = start] = shown.split('…');
    assert.ok(shown.length > 1 && whole.startsWith(start) && whole.endsWith(end), shown);
  };

  await step(`flat_room gives the same mesh as the command-line tool (areas: ${areas})`, async () => {
    await window.click(map('flat_room'));
    await window.sees(nav);
    await window.click(preset('Mesh only'));
    await window.press('Generate');
    await window.sees('Saved to');
    const text = await window.text();
    assert.match(text, new RegExp(`Done in .* · ${areas} areas? · 0 connections$`, 'm'));
    await seesSavedPath(nav);
    assert.deepEqual(readFileSync(nav), readFileSync(expected));
    assert.match(info(nav), new RegExp(`^areas ${areas}$`, 'm'));
  });

  await step('generating again keeps the previous file', async () => {
    await window.press('Generate again');
    const [, name] = await window.sees(/Previous file kept as (\S+)/);
    const [, date, hour, minute] = name.match(/^flat_room\.nav\.(\d{4}-\d{2}-\d{2})_(\d{2})(\d{2})\.bak$/) ?? assert.fail(name);
    const minutesOff = Math.abs(Date.now() - new Date(`${date}T${hour}:${minute}:00`)) / 60000;
    assert.ok(minutesOff < 3, `${name} at ${new Date()}`);
    await seesSavedPath(nav);
    assert.ok(listOf(maps).includes(name), `${name} in ${listOf(maps)}`);
    writeFileSync(join(out, 'result.png'), await window.screenshot());
  });

  await step('Open folder opens the folder of the file', async () => {
    await window.press('Open folder');
    if (onWindows) {
      // Explorer may show a folder that it did not have open without selecting the
      // file. The button promises the folder only, so this is told but not required.
      const first = await desktop.tell('explorer', maps, nav);
      await window.press('Open folder');
      const second = await desktop.tell('explorer', maps, nav);
      say(`      the file is ${first}, and after a second click ${second}`);
      await desktop.tell('close-explorer', maps);
    } else {
      await until('the file manager', () => existsSync(opened));
      assert.equal(readFileSync(opened, 'utf8').trim(), maps);
    }
    assert.equal(await window.run('return document.querySelector("[role=alert]")?.textContent ?? ""'), '');
  });

  await step('the default preset also finds hiding spots and computes visibility', async () => {
    await window.press('Back to options');
    await window.click(preset('Same as GMod'));
    await window.press('Generate');
    await window.sees(/Done in .* · 0 connections · [1-9]\d* hiding spots? · visibility computed/);
    const saved = await until('the preset to be saved', () => savedSettings().options.visibility && savedSettings().options);
    assert.deepEqual([saved.hidingSpots, saved.sniperSpots, saved.encounterSpots], [true, false, false]);
  });

  await step('a map without a start point offers all walkable ground', async () => {
    await window.click(map('no_spawn'));
    await window.press('Generate');
    await window.sees('The map has no spawn point to start from.');
    assert.ok(!existsSync(join(maps, 'no_spawn.nav')));
    await window.press('Generate from all walkable ground');
    await window.sees('Saved to');
    await window.sees('Started from all walkable ground. This stays on under Advanced, Start from.');
    assert.ok(existsSync(join(maps, 'no_spawn.nav')));
    await until('the option to be saved', () => savedSettings().options.seedAllWalkable === true);
    await window.press('Back to options');
    await window.click(preset('Same as GMod'));
    await until('the preset to be saved', () => savedSettings().options.seedAllWalkable === false);
  });

  await step('Browse opens a native dialog, and the file is added', async () => {
    await window.press('Browse…');
    await desktop.tell('wait', 'Choose a map');
    // A `/` first lets a path be typed.
    await desktop.tell('type', 'Choose a map', join(elsewhere, 'other_room.bsp'));
    await window.sees('Opened files');
    await window.press('Generate');
    await window.sees('Saved to');
    assert.ok((await window.text()).includes('other_room.nav'));
    await window.press('Back to options');
  });

  await step('the folder dialogs work, and a folder without the game is refused with a line', async () => {
    await window.press('Choose folder…');
    await desktop.tell('type', 'Choose where to save nav meshes', chosen);
    await window.sees(join(chosen, 'other_room.nav'));
    await until('the folder to be saved', () => savedSettings().saveTo.folder === chosen);
    await window.press('Generate');
    await window.sees('Saved to');
    rmSync(chosen, { recursive: true });
    await window.press('Open folder');
    await window.sees(`The folder ${chosen} is not there any more.`);
    await window.press('Back to options');
    await window.press('Change');
    await desktop.tell('type', 'Choose the GarrysMod folder', elsewhere);
    await window.sees(`${elsewhere} is not a Garry's Mod folder.`);
    await window.press('Dismiss');
    await window.sees(game);
    await window.press('Change');
    await desktop.tell('type', 'Choose the GarrysMod folder', game);
    await until('the game folder to be saved', () => savedSettings().gameFolder === game);
    // Back to how it was.
    await window.run(`const select = document.querySelector('select[aria-labelledby="save-to"]');
      select.value = 'gameMaps';
      select.dispatchEvent(new Event('change', { bubbles: true }));`);
    await until('the choice to be saved', () => savedSettings().saveTo === 'gameMaps');
  });

  await step('a folder without the game is refused, and one with it is taken', async () => {
    const refused = await window.invoke('set_game_folder', { path: elsewhere });
    assert.deepEqual(refused, { error: { kind: 'failed', message: `${elsewhere} is not a Garry's Mod folder.` } });
    const taken = await window.invoke('set_game_folder', { path: join(game, 'garrysmod') });
    assert.equal(taken.ok.gameFolder, game);
    assert.equal(savedSettings().gameFolder, join(game, 'garrysmod'));
    const detected = await window.invoke('set_game_folder', { path: null });
    assert.equal(detected.ok.gameFolder, game);
    assert.equal(savedSettings().gameFolder, null);
    // The list was replaced behind the window's back.
    await window.press('Refresh');
    await window.sees('flat_room');
  });

  await step('commands that cannot be done say why', async () => {
    const { ok: view } = await window.invoke('refresh');
    const id = view.maps.find((row) => row.name === 'no_spawn').id;
    const unknown = await window.invoke('save_path', { map: 9999, saveTo: 'gameMaps' });
    assert.equal(unknown.ok, null);
    const folder = await window.invoke('save_path', { map: id, saveTo: { folder: elsewhere } });
    assert.equal(folder.ok, join(elsewhere, 'no_spawn.nav'));
    const beside = await window.invoke('save_path', { map: id, saveTo: 'besideMap' });
    assert.equal(beside.ok, join(maps, 'no_spawn.nav'));
    for (const [name, why] of [
      ['none.bsp', 'is not there, or is not a file.'],
      ['notes.txt', 'is not a map. The names of map files end in .bsp.'],
    ]) {
      if (name === 'notes.txt') writeFileSync(join(temp, name), '');
      const { error } = await window.invoke('add_map_file', { path: join(temp, name) });
      assert.equal(error.message, `${join(temp, name)} ${why}`);
    }
    for (const path of [elsewhere, join(maps, 'flat_room.bsp')]) {
      const other = await window.invoke('open_folder', { path });
      assert.equal(other.error.message, 'Only the folder of the last mesh that was saved can be opened.');
    }
  });

  /**
   * Clicks Cancel from within the page as soon as this is shown there, as it may not
   * be for long. With options, a job is started just before, which must be refused.
   */
  const cancelAt = (pattern, options = null) =>
    window.run(`delete window.cancelled;
      const timer = setInterval(async () => {
        const seen = document.body.innerText.match(new RegExp(arguments[0]));
        const cancel = [...document.querySelectorAll('button')].find((b) => b.innerText.trim() === 'Cancel');
        if (!seen || !cancel) return;
        clearInterval(timer);
        const refusal = arguments[1] && await window.__TAURI_INTERNALS__
          .invoke('generate', { map: 0, options: arguments[1], saveTo: 'gameMaps' })
          .then(() => 'It was started.', (error) => error.message);
        cancel.click();
        window.cancelled = { at: seen[0], refusal };
      }, 5)`, pattern.source, options);
  const cancelled = async () => {
    const { at, refusal } = await until('the click on Cancel', () => window.run('return window.cancelled'));
    say(`      cancelled at: ${at}`);
    return refusal;
  };
  const working = /(?:Sampling|Creating|Analysing) .*/;

  /** Loads the page again, as if one of the keys for that got through to the web view. */
  const reload = async () => {
    // What was stopped is forgotten with the page.
    assert.deepEqual(await window.run('return window.stopped ?? []'), []);
    await window.reload();
    await watchPolicy(window);
  };
  const alert = () => window.run('return document.querySelector("[role=alert]")?.textContent ?? ""');
  const chosenMap = () => window.run('return document.querySelector("h2").textContent');

  if (hasRealMap) {
    await step('a job can be cancelled, and leaves nothing', async () => {
      const before = listOf(maps);
      await window.click(map('dm_lockdown'));
      await window.click(preset('Full'));
      await cancelAt(working, savedSettings().options);
      await window.press('Generate');
      assert.match(await cancelled(), /^A mesh is being generated\./);
      const started = Date.now();
      await window.sees('Cancelled. Nothing was saved.');
      assert.ok(Date.now() - started < 5000);
      assert.deepEqual(listOf(maps), before);
    });

    await step('a page that is loaded again during a job shows it, and can cancel it', async () => {
      const before = listOf(maps);
      // The least size makes many more areas, so that the job cannot end meanwhile.
      await window.run(`const size = document.getElementById('option-areaMaxSize');
        size.value = '1';
        size.dispatchEvent(new Event('input', { bubbles: true }));`);
      await until('the size to be saved', () => savedSettings().options.areaMaxSize === 1);
      await window.press('Generate');
      await window.sees(working, 60);
      await reload();
      const [progress] = await window.sees(working);
      say(`      after loading the page again: ${progress}`);
      assert.equal(await chosenMap(), 'dm_lockdown');
      assert.equal(await alert(), '');
      assert.match((await window.invoke('refresh')).error.message, /^A mesh is being generated\./);
      writeFileSync(join(out, 'reloaded.png'), await window.screenshot());
      const started = Date.now();
      await window.press('Cancel');
      await window.sees('Cancelled. Nothing was saved.');
      say(`      cancelled after ${Date.now() - started} ms`);
      assert.deepEqual(listOf(maps), before);
      await window.click(preset('Full'));
      await until('the preset to be saved', () => savedSettings().options.areaMaxSize === 50);
    });

    await step('dm_lockdown with the Full preset finishes and is drawn', async () => {
      await window.press('Generate');
      await window.sees('Saved to', 900);
      const colours = await until('the preview', async () => {
        const n = await window.run(`const canvas = document.querySelector('canvas');
          const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
          return new Set(new Uint32Array(data.buffer)).size`);
        return n > 10 && n;
      });
      const line = (await window.text()).match(/Done in .*/)[0];
      say(`      ${line}; the preview has ${colours} colours`);
      assert.match(info(join(maps, 'dm_lockdown.nav')), /^areas [1-9]\d+$/m);
      writeFileSync(join(out, 'dm_lockdown.png'), await window.screenshot());
      await desktop.screen(join(out, 'dm_lockdown-screen.png'));
      const same = cliPreset('full');
      if (same) {
        cliMakes('dm_lockdown', same);
        assert.deepEqual(readFileSync(join(maps, 'dm_lockdown.nav')), readFileSync(expected));
      } else say('      not compared: the command-line tool has no analysis');
    });

    await step('without analysis it is the mesh of the command-line tool, also if the page is loaded again on the way', async () => {
      await window.press('Back to options');
      await window.click(preset('Mesh only'));
      await until('the preset to be saved', () => savedSettings().options.hidingSpots === false);
      await window.press('Generate');
      await window.sees(/Reading the map|Opening|Loading|Saved to|Sampling|Creating/);
      await reload();
      // Either the job goes on in the new page, or it ended in between.
      await window.sees('Saved to', 60);
      assert.equal(await chosenMap(), 'dm_lockdown');
      assert.equal(await alert(), '');
      assert.doesNotMatch(await window.text(), /hiding spots|visibility/);
      cliMakes('dm_lockdown', cliPreset('mesh'));
      assert.deepEqual(readFileSync(join(maps, 'dm_lockdown.nav')), readFileSync(expected));
      // The slowest, for closing the window during a job.
      await window.press('Back to options');
      await window.click(preset('Full'));
      await until('the preset to be saved', () => savedSettings().options.encounterSpots === true);
    });
  } else {
    say('skipped: dm_lockdown (run scripts/fetch-reference.sh)');
  }

  await step('the content security policy stopped nothing', async () => {
    if (onWindows) {
      // Had the policy stopped the first call, while the page was loading, all later
      // ones would quietly take another way.
      await window.run('performance.clearResourceTimings()');
      await window.invoke('save_path', { map: 0, saveTo: 'gameMaps' });
      const calls = await window.run(`return performance.getEntriesByType('resource').map((e) => e.name)`);
      assert.deepEqual(calls, ['http://ipc.localhost/save_path']);
    }
    assert.deepEqual(await window.run('return window.stopped'), []);
  });

  await step('the theme is kept over a restart', async () => {
    const names = [];
    // The window is told too, for its title bar. The web view asks it for the theme.
    const isDark = () => window.run('return matchMedia("(prefers-color-scheme: dark)").matches');
    const ofSystem = await isDark();
    for (const dark of [false, true, ofSystem]) {
      await window.click(themeButton);
      names.push(await window.run('return document.documentElement.dataset.theme'));
      await until(`the window to be ${dark ? 'dark' : 'light'}`, async () => (await isDark()) === dark);
    }
    assert.deepEqual(names, ['light', 'dark', 'system']);
    await window.click(themeButton);
    await until('the theme to be saved', () => savedSettings().theme === 'light');
    await window.end();
    window = await Window.open(app, env);
    await window.sees('Theme: Light');
    await window.sees('flat_room');
  });

  await step('a change made just before the window is closed is kept', async () => {
    assert.equal(savedSettings().theme, 'light');
    const { pid } = window;
    // Clicks in the page, as that takes no time. The settings are saved 300 ms later.
    await window.run(`document.evaluate(arguments[0], document, null, 9).singleNodeValue.click()`, themeButton);
    assert.equal(savedSettings().theme, 'light');
    await desktop.tell('close', TITLE);
    await until('the app to end', () => hasEnded(pid));
    assert.equal(savedSettings().theme, 'dark');
    await window.end();
  });

  if (hasRealMap) {
    await step('closing the window during a job stops it, and leaves nothing', async () => {
      await window.end();
      window = await Window.open(app, env);
      const before = listOf(maps);
      const { pid } = window;
      await window.click(map('dm_lockdown'));
      await window.press('Generate');
      await window.sees(working, 60);
      const started = Date.now();
      await desktop.tell('close', TITLE);
      await until('the app to end', () => hasEnded(pid));
      assert.ok(Date.now() - started < 5000);
      assert.deepEqual(listOf(maps), before);
      await window.end();
    });
  }

  const addons = join(steam, 'steamapps/workshop/content/4000');
  for (let id = 1; id <= 20000; id += 1) {
    const folder = join(addons, String(id));
    mkdirSync(folder, { recursive: true });
    copyFileSync(join(steam, 'addon.gma'), join(folder, 'addon.gma'));
  }

  await step('a page that is loaded again while the folders are read waits for them', async () => {
    await window.end();
    window = await Window.open(app, env);
    await window.sees(/Reading .* of 20,\d+/);
    await reload();
    await window.sees('flat_room', 60);
    assert.equal(await alert(), '');
    await window.sees('Theme: Dark');
  });

  await step('the first reading can be cancelled, and Browse and Refresh work after it', async () => {
    await window.end();
    window = await Window.open(app, env);
    await cancelAt(/Reading .* of 20,\d+/);
    await cancelled();
    await window.sees('Loading was cancelled.');
    // The settings are there all the same.
    await window.sees('Theme: Dark');
    writeFileSync(join(out, 'cancelled.png'), await window.screenshot());
    await window.press('Browse…');
    await desktop.tell('type', 'Choose a map', join(elsewhere, 'other_room.bsp'));
    await window.sees('other_room.nav');
    await window.press('Refresh');
    await window.sees('flat_room', 60);
    await window.sees('Theme: Dark');
  });

  await step('a later reading can be cancelled, and the maps stay', async () => {
    // Not in the list while it is cancelled, but in the one of a finished reading.
    copyFileSync(join(maps, 'flat_room.bsp'), join(maps, 'added_later.bsp'));
    await cancelAt(/Reading .* of 20,\d+/);
    await window.press('Refresh');
    await cancelled();
    await window.sees('flat_room');
    const text = await window.text();
    assert.ok(!text.includes('added_later') && !text.includes('Loading was cancelled.'), text);
    await window.press('Refresh');
    await window.sees('added_later', 60);
    await window.click(map('flat_room'));
    await window.press('Generate');
    await window.sees('Saved to');
  });

  if (failed > 0) throw new Error(`${failed} steps failed, ${passed} passed`);
  say(`\n${passed} steps passed. Screenshots are in ${out}`);
} catch (error) {
  await tellFailure('failure', error);
  throw error;
} finally {
  await window?.end();
  stopDriver?.();
  desktop?.stop();
  for (const folder of [temp, ...ownFolders].filter(Boolean)) {
    try {
      rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    } catch (error) {
      say(`${folder} could not be removed: ${error.message}`);
    }
  }
}

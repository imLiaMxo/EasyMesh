// Drives the real window of the app, on Linux. See README.md.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import {
  chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { Window, startDriver, startX11, until } from './driver.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const out = join(root, 'e2e/out');
const app = join(root, 'src-tauri/target/debug/easymesh');
const cli = join(root, 'target/debug/easymesh-cli');
const realMap = join(root, '.reference/maps/dm_lockdown.bsp');
const TITLE = 'EasyMesh';

const quiet = { cwd: root, stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' };
const cargo = (...args) => execFileSync('cargo', [...args], { ...quiet, stdio: ['ignore', 'pipe', 'pipe'] });

if (!process.env.DISPLAY) throw new Error('There is no display. Run this with xvfb-run (see README.md).');

if (!process.argv.includes('--no-build')) {
  console.log('building');
  execFileSync('npm', ['--prefix', 'ui', 'run', 'build'], quiet);
  // Without this feature the app would look for the development server.
  cargo('build', '--manifest-path', 'src-tauri/Cargo.toml', '--features', 'tauri/custom-protocol');
  cargo('build', '-p', 'easymesh-cli');
  cargo('build', '-p', 'easymesh-core', '--example', 'write_fake_steam');
}

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const temp = realpathSync(mkdtempSync(join(tmpdir(), 'easymesh-e2e-')));
const steam = join(temp, 'steam');
const game = join(steam, 'steamapps/common/GarrysMod');
const maps = join(game, 'garrysmod/maps');
const elsewhere = join(temp, 'elsewhere');
const config = join(temp, 'config');
const settingsFile = join(config, 'io.github.imliamxo.easymesh/settings.json');
const opened = join(temp, 'opened.txt');

execFileSync(join(root, 'target/debug/examples/write_fake_steam'), [steam]);
mkdirSync(elsewhere);
const chosen = join(temp, 'chosen');
mkdirSync(chosen);
copyFileSync(join(maps, 'flat_room.bsp'), join(elsewhere, 'other_room.bsp'));
const hasRealMap = existsSync(realMap);
if (hasRealMap) copyFileSync(realMap, join(maps, 'dm_lockdown.bsp'));

// What the app would open a folder with.
const bin = join(temp, 'bin');
mkdirSync(bin);
writeFileSync(join(bin, 'xdg-open'), `#!/bin/sh\necho "$1" >> "${opened}"\n`);
chmodSync(join(bin, 'xdg-open'), 0o755);

const env = {
  EASYMESH_STEAM_ROOTS: steam,
  XDG_CONFIG_HOME: config,
  XDG_DATA_HOME: join(temp, 'data'),
  XDG_CACHE_HOME: join(temp, 'cache'),
  PATH: `${bin}:${process.env.PATH}`,
  // The file manager of whoever runs this is left alone.
  GSETTINGS_BACKEND: 'memory',
  DBUS_SESSION_BUS_ADDRESS: 'disabled:',
};

const savedSettings = () => JSON.parse(readFileSync(settingsFile, 'utf8'));
const map = (name) => `//*[@role="option"][span[@class][normalize-space()="${name}"] or normalize-space()="${name}"]`;
const themeButton = '//button[starts-with(normalize-space(), "Theme:")]';
const info = (nav) => execFileSync(cli, ['info', nav], quiet);
const listOf = (folder) => readdirSync(folder).sort();

const appPid = () => Number(execFileSync('pgrep', ['-n', '-x', 'easymesh'], quiet));
const hasEnded = (pid) => !existsSync(`/proc/${pid}`) || readFileSync(`/proc/${pid}/stat`, 'utf8').includes(') Z ');

let passed = 0;
async function step(what, work) {
  const started = Date.now();
  await work();
  passed += 1;
  console.log(`ok ${passed}  ${what} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
}

/** Collects what the content security policy stops. */
const watchPolicy = (window) =>
  window.run(`window.stopped = [];
    document.addEventListener('securitypolicyviolation', (e) => window.stopped.push(e.violatedDirective + ' ' + e.blockedURI));`);

const x11 = startX11();
const stopDriver = await startDriver(env);
let window;

try {
  await step('the header shows the game folder and the list its maps', async () => {
    window = await Window.open(app);
    await window.sees('flat_room');
    await watchPolicy(window);
    const text = await window.text();
    assert.ok(text.includes(game), text);
    assert.ok(text.includes("Garry's Mod"));
    for (const name of ['flat_room', 'no_spawn']) assert.ok(text.includes(name), text);
    assert.equal(await window.run('return document.title'), TITLE);
    const [width, height] = await window.run('return [innerWidth, innerHeight]');
    assert.deepEqual([width, height], [900, 640]);
  });

  await step('the styles are in force', async () => {
    const [font, background] = await window.run(`const style = getComputedStyle(document.documentElement);
      return [style.fontFamily, style.backgroundColor]`);
    assert.match(font, /Segoe UI/);
    assert.notEqual(background, 'rgba(0, 0, 0, 0)');
  });

  // What the command-line tool makes of the same map.
  const expected = join(temp, 'expected.nav');
  execFileSync(cli, ['generate', join(maps, 'flat_room.bsp'), '-o', expected, '--game', game], { ...quiet, stdio: 'pipe' });
  const areas = info(expected).match(/^areas (\d+)$/m)[1];
  const nav = join(maps, 'flat_room.nav');

  await step(`flat_room gives the same mesh as the command-line tool (areas: ${areas})`, async () => {
    await window.click(map('flat_room'));
    await window.sees(nav);
    await window.press('Generate');
    await window.sees('Saved to');
    const text = await window.text();
    assert.match(text, new RegExp(`Done in .* · ${areas} areas? · 0 connections · 0 ladders`));
    assert.ok(text.includes(nav), text);
    assert.deepEqual(readFileSync(nav), readFileSync(expected));
    assert.match(info(nav), new RegExp(`^areas ${areas}$`, 'm'));
  });

  await step('generating again keeps the previous file', async () => {
    await window.press('Generate again');
    const [, name] = await window.sees(/Previous file kept as (\S+)/);
    assert.match(name, /flat_room.*\d{4}-\d{2}-\d{2}_\d{4}/);
    assert.ok(listOf(maps).includes(name), `${name} in ${listOf(maps)}`);
    writeFileSync(join(out, 'result.png'), await window.screenshot());
  });

  await step('Open folder opens the folder of the file', async () => {
    await window.press('Open folder');
    await until('the file manager', () => existsSync(opened));
    assert.equal(readFileSync(opened, 'utf8').trim(), maps);
    assert.equal(await window.run('return document.querySelector("[role=alert]")?.textContent ?? ""'), '');
  });

  await step('a map without a start point offers all walkable ground', async () => {
    await window.click(map('no_spawn'));
    await window.press('Generate');
    await window.sees('The map has no spawn point to start from.');
    assert.ok(!existsSync(join(maps, 'no_spawn.nav')));
    await window.press('Generate from all walkable ground');
    await window.sees('Saved to');
    assert.ok(existsSync(join(maps, 'no_spawn.nav')));
    await until('the option to be saved', () => savedSettings().options.seedAllWalkable === true);
    await window.press('Back to options');
    await window.click('//label[normalize-space()="Mesh only"]');
    await until('the preset to be saved', () => savedSettings().options.seedAllWalkable === false);
  });

  await step('Browse opens a native dialog, and the file is added', async () => {
    await window.press('Browse…');
    await x11.tell('wait', 'Choose a map');
    // A `/` first lets a path be typed.
    await x11.tell('type', 'Choose a map', join(elsewhere, 'other_room.bsp'));
    await window.sees('Opened files');
    await window.press('Generate');
    await window.sees('Saved to');
    assert.ok((await window.text()).includes('other_room.nav'));
    await window.press('Back to options');
  });

  await step('the folder dialogs work, and a folder without the game is refused with a line', async () => {
    await window.press('Choose folder…');
    await x11.tell('type', 'Choose where to save nav meshes', chosen);
    await window.sees(join(chosen, 'other_room.nav'));
    await until('the folder to be saved', () => savedSettings().saveTo.folder === chosen);
    await window.press('Change');
    await x11.tell('type', 'Choose the GarrysMod folder', elsewhere);
    await window.sees(`${elsewhere} is not a Garry's Mod folder.`);
    await window.press('Dismiss');
    await window.sees(game);
    await window.press('Change');
    await x11.tell('type', 'Choose the GarrysMod folder', game);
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
    const missing = await window.invoke('open_folder', { path: join(temp, 'nowhere/a.nav') });
    assert.equal(missing.error.message, `The folder ${join(temp, 'nowhere')} is not there any more.`);
  });

  if (hasRealMap) {
    await step('a job can be cancelled, and leaves nothing', async () => {
      const before = listOf(maps);
      await window.click(map('dm_lockdown'));
      await window.click('//label[normalize-space()="Full"]');
      await window.press('Generate');
      await window.sees(/Sampling/i, 60);
      const second = await window.invoke('generate', { map: 0, options: savedSettings().options, saveTo: 'gameMaps' });
      assert.match(second.error.message, /^A mesh is being generated\./);
      const started = Date.now();
      await window.press('Cancel');
      await window.sees('Cancelled. Nothing was saved.');
      assert.ok(Date.now() - started < 5000);
      assert.deepEqual(listOf(maps), before);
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
      console.log(`      ${line}; the preview has ${colours} colours`);
      assert.match(info(join(maps, 'dm_lockdown.nav')), /^areas [1-9]\d+$/m);
      writeFileSync(join(out, 'dm_lockdown.png'), await window.screenshot());
      execFileSync('import', ['-window', 'root', join(out, 'dm_lockdown-screen.png')]);
    });
  } else {
    console.log('skipped: dm_lockdown (run scripts/fetch-reference.sh)');
  }

  await step('the content security policy stopped nothing', async () => {
    assert.deepEqual(await window.run('return window.stopped'), []);
  });

  await step('the theme is kept over a restart', async () => {
    const names = [];
    for (let i = 0; i < 3; i += 1) {
      await window.click(themeButton);
      names.push(await window.run('return document.documentElement.dataset.theme'));
    }
    assert.deepEqual(names, ['light', 'dark', 'system']);
    await window.click(themeButton);
    await until('the theme to be saved', () => savedSettings().theme === 'light');
    await window.end();
    window = await Window.open(app);
    await window.sees('Theme: Light');
    await window.sees('flat_room');
  });

  await step('a change made just before the window is closed is kept', async () => {
    assert.equal(savedSettings().theme, 'light');
    const pid = appPid();
    // Clicks in the page, as that takes no time. The settings are saved 300 ms later.
    await window.run(`document.evaluate(arguments[0], document, null, 9).singleNodeValue.click()`, themeButton);
    assert.equal(savedSettings().theme, 'light');
    await x11.tell('close', TITLE);
    await until('the app to end', () => hasEnded(pid));
    assert.equal(savedSettings().theme, 'dark');
    await window.end();
  });

  if (hasRealMap) {
    await step('closing the window during a job stops it, and leaves nothing', async () => {
      window = await Window.open(app);
      const before = listOf(maps);
      const pid = appPid();
      await window.click(map('dm_lockdown'));
      await window.press('Generate');
      await window.sees(/Sampling/i, 60);
      const started = Date.now();
      await x11.tell('close', TITLE);
      await until('the app to end', () => hasEnded(pid));
      assert.ok(Date.now() - started < 5000);
      assert.deepEqual(listOf(maps), before);
      await window.end();
    });
  }

  // Clicks Cancel from within the page as soon as it names a source, as the reading is quick.
  const cancelReading = () =>
    window.run(`delete window.cancelledAt;
      const timer = setInterval(() => {
      const reading = document.body.innerText.match(/Reading .* of 20,\\d+/);
      const cancel = [...document.querySelectorAll('button')].find((b) => b.innerText.trim() === 'Cancel');
      if (!reading || !cancel) return;
      clearInterval(timer);
      window.cancelledAt = reading[0];
      cancel.click();
    }, 5)`);
  const cancelledAt = () => until('the click on Cancel', () => window.run('return window.cancelledAt'));

  const addons = join(steam, 'steamapps/workshop/content/4000');
  for (let id = 1; id <= 20000; id += 1) {
    const folder = join(addons, String(id));
    mkdirSync(folder, { recursive: true });
    copyFileSync(join(steam, 'addon.gma'), join(folder, 'addon.gma'));
  }

  await step('the first reading can be cancelled, and Browse and Refresh work after it', async () => {
    window = await Window.open(app);
    await cancelReading();
    console.log(`      cancelled at: ${await cancelledAt()}`);
    await window.sees('Loading was cancelled.');
    writeFileSync(join(out, 'cancelled.png'), await window.screenshot());
    await window.press('Browse…');
    await x11.tell('type', 'Choose a map', join(elsewhere, 'other_room.bsp'));
    await window.sees('other_room.nav');
    await window.press('Refresh');
    await window.sees('flat_room', 60);
    await window.sees('Theme: Dark');
  });

  await step('a later reading can be cancelled, and the maps stay', async () => {
    // Not in the list while it is cancelled, but in the one of a finished reading.
    copyFileSync(join(maps, 'flat_room.bsp'), join(maps, 'added_later.bsp'));
    await cancelReading();
    await window.press('Refresh');
    console.log(`      cancelled at: ${await cancelledAt()}`);
    await window.sees('flat_room');
    const text = await window.text();
    assert.ok(!text.includes('added_later') && !text.includes('Loading was cancelled.'), text);
    await window.press('Refresh');
    await window.sees('added_later', 60);
    await window.click(map('flat_room'));
    await window.press('Generate');
    await window.sees('Saved to');
  });

  console.log(`\n${passed} steps passed. Screenshots are in ${out}`);
} catch (error) {
  if (window) {
    console.error(`\nThe window shows:\n${await window.text().catch((e) => e.message)}\n`);
    await window.screenshot().then((png) => writeFileSync(join(out, 'failure.png'), png)).catch(() => {});
    try {
      execFileSync('import', ['-window', 'root', join(out, 'failure-screen.png')]);
    } catch {
      // The other picture will do.
    }
  }
  throw error;
} finally {
  await window?.end();
  stopDriver();
  x11.stop();
  rmSync(temp, { recursive: true, force: true });
}

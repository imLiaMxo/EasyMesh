import { expect, test, type Page } from '@playwright/test';

const THEMES = ['light', 'dark'] as const;

const problems: string[] = [];

test.beforeEach(({ page }) => {
  problems.length = 0;
  page.on('pageerror', (error) => problems.push(error.message));
  page.on('console', (message) => message.type() === 'error' && problems.push(message.text()));
});

test.afterEach(() => expect(problems).toEqual([]));

async function open(page: Page, query = '') {
  await page.goto(`/${query}`);
  await expect(page.getByText('Looking for')).toHaveCount(0);
  await expect(page.getByText(/^Reading /)).toHaveCount(0);
}

/** Takes the picture in both themes. The page is told to change as Windows would tell it. */
async function shoot(page: Page, name: string) {
  for (const theme of THEMES) {
    await page.emulateMedia({ colorScheme: theme });
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    await page.screenshot({ path: `test-results/screens/${name}-${theme}.png` });
  }
}

/** How many different colours the preview holds, looking at one pixel in every few. */
const coloursInPreview = (page: Page) =>
  page.locator('canvas').evaluate((canvas: HTMLCanvasElement) => {
    const { data } = canvas.getContext('2d')!.getImageData(0, 0, canvas.width, canvas.height);
    const seen = new Set<number>();
    for (let i = 0; i < data.length; i += 4 * 7) seen.add((data[i]! << 16) | (data[i + 1]! << 8) | data[i + 2]!);
    return seen.size;
  });

const list = (page: Page) => page.getByRole('listbox', { name: 'Maps' });
const option = (page: Page, name: string) => page.getByRole('option', { name });
const generate = (page: Page) => page.getByRole('button', { name: 'Generate', exact: true });

test('idle, with nothing chosen and then with a map', async ({ page }) => {
  await open(page);
  await expect(page.getByText('No map selected')).toBeVisible();
  await expect(page.getByText('Choose a map first.')).toBeVisible();
  await expect(generate(page)).toBeDisabled();
  const presets = page.getByRole('radiogroup', { name: 'Preset' });
  await expect(presets.getByRole('radio')).toHaveCount(3);
  await expect(presets.locator('label')).toHaveText(['Same as GMod', 'Mesh only', 'Full']);
  await expect(page.getByRole('radio', { name: 'Same as GMod' })).toBeChecked();
  await shoot(page, 'nothing-chosen');

  await option(page, 'gm_construct').click();
  await expect(page.getByRole('heading', { name: 'gm_construct' })).toBeVisible();
  await expect(page.getByTitle('garrysmod\\maps\\gm_construct.nav')).toBeVisible();
  await expect(generate(page)).toBeEnabled();
  await shoot(page, 'idle');
});

test('Garry’s Mod not found', async ({ page }) => {
  await open(page, '?state=notfound');
  await expect(page.getByText("Garry's Mod was not found.")).toBeVisible();
  await expect(page.getByText('You can still open a map file with Browse.')).toBeVisible();
  await page.getByText('Where I looked').click();
  await expect(page.getByText('C:\\Program Files (x86)\\Steam', { exact: true })).toBeVisible();
  await shoot(page, 'notfound');

  await page.getByRole('button', { name: 'Browse…' }).click();
  await expect(page.getByRole('heading', { name: 'gm_boreas' })).toBeVisible();
  await expect(generate(page)).toBeEnabled();
  await shoot(page, 'notfound-browsed');

  await page.getByRole('button', { name: 'Choose folder…' }).first().click();
  await expect(option(page, 'gm_construct')).toBeVisible();
});

test('no maps', async ({ page }) => {
  await open(page, '?state=empty');
  await expect(page.getByText('No maps were found.')).toBeVisible();
  await shoot(page, 'empty');
});

test('a map with no spawn points', async ({ page }) => {
  await open(page, '?state=error-nospawn');
  const message = 'The map has no spawn point to start from.';
  await expect(page.getByRole('region', { name: 'Options and result' }).getByText(message)).toBeVisible();
  await expect(page.getByRole('status')).toHaveText(message);
  await shoot(page, 'error-nospawn');
  await page.getByRole('button', { name: 'Generate from all walkable ground' }).click();
  await expect(page.getByText(/^Done in/)).toBeVisible({ timeout: 15_000 });
  const everywhere = page.getByText('Started from all walkable ground. This stays on under Advanced, Start from.');
  await expect(everywhere).toBeVisible();
  await shoot(page, 'all-ground');

  await page.getByRole('button', { name: 'Back to options' }).click();
  await page.getByText('Advanced', { exact: true }).click();
  await expect(page.getByLabel('Also start from all walkable ground')).toBeChecked();
  await page.getByLabel('Find ladders').check();
  await page.getByLabel('Remove tiny areas that connect to nothing').check();
  await generate(page).click();
  await expect(page.getByText('37 tiny areas removed')).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText(/^Done in .* · 14 ladders · /)).toBeVisible();
});

test('five thousand maps', async ({ page }) => {
  await open(page, '?state=many');
  await expect(option(page, 'gm_construct')).toBeVisible();
  expect(await list(page).getByRole('option').count()).toBeLessThan(60);
  await list(page).focus();
  await page.keyboard.press('End');
  await expect(option(page, 'd3_breen_01')).toBeVisible();
  expect(await list(page).getByRole('option').count()).toBeLessThan(60);
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'd3_breen_01' })).toBeVisible();
  await shoot(page, 'many');
});

test('running, and cancelled', async ({ page }) => {
  await open(page, '?state=running');
  await expect(page.getByText(/^Sampling walkable space · 41,200 nodes · 0:0[78]$/)).toBeVisible();
  await expect(page.getByRole('radio', { name: 'Full' })).toBeDisabled();
  await shoot(page, 'running');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('region', { name: 'Options and result' })).toContainText('Cancelled. Nothing was saved.');
  await expect(generate(page)).toBeEnabled();
  await shoot(page, 'cancelled');
});

test('done', async ({ page }) => {
  await open(page, '?state=done');
  await expect(page.getByText(/^Done in 0:38 · [\d,]+ areas · [\d,]+ connections · 1,286 hiding spots · visibility computed$/)).toBeVisible();
  await expect(page.getByText('Previous file kept as rp_downtown_v4c_v2.nav.2026-12-25_1430.bak')).toBeVisible();
  await expect(page.getByText('Started from info_player_terrorist (the map has no info_player_start)')).toBeVisible();
  await expect(page.getByText('all walkable ground')).toHaveCount(0);
  await expect.poll(() => coloursInPreview(page)).toBeGreaterThan(10);
  await shoot(page, 'done');

  await page.getByText('12 props skipped: model not found').click();
  await expect(page.getByRole('cell', { name: 'models/props_downtown/metal_window03.mdl' })).toBeVisible();
  await shoot(page, 'done-details');
  await page.getByText('12 props skipped: model not found').click();

  const box = (await page.locator('canvas').boundingBox())!;
  const readout = page.getByText(/units, height/);
  await page.mouse.move(box.x + 2, box.y + 2);
  await expect(readout).toHaveCount(0);
  // Along the middle, until the pointer is on an area and not on something that stands there.
  for (let x = 0.4; x < 0.6 && (await readout.count()) === 0; x += 0.02) {
    await page.mouse.move(box.x + box.width * x, box.y + box.height * 0.56);
  }
  await expect(readout).toBeVisible();
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, -120);
  await shoot(page, 'done-zoomed');

  await page.getByRole('button', { name: 'Back to options' }).click();
  await expect(generate(page)).toBeEnabled();
});

test('the whole way with the keyboard', async ({ page }) => {
  await open(page);
  await page.getByRole('searchbox').focus();
  await page.keyboard.type('DUST');
  await expect(list(page).getByRole('option')).toHaveText([/de_dust/, /de_dust2/]);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await shoot(page, 'keyboard');
  await page.keyboard.press('Enter');
  await expect(option(page, 'de_dust2')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('ArrowUp');
  await expect(option(page, 'de_dust2')).toHaveAttribute('aria-selected', 'true');

  await page.getByRole('searchbox').press('Escape');
  await expect(page.getByRole('searchbox')).toHaveValue('');
  await page.getByRole('searchbox').fill('no such map');
  await expect(page.getByText('No map name contains “no such map”.')).toBeVisible();

  await generate(page).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await expect(page.getByText(/^Done in/)).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole('heading', { name: 'de_dust2' })).toBeFocused();
});

test('advanced values', async ({ page }) => {
  await open(page);
  await option(page, 'gm_flatgrass').click();
  await page.getByText('Advanced', { exact: true }).click();
  await expect(page.getByRole('radio', { name: 'Custom' })).toHaveCount(0);
  await shoot(page, 'advanced');

  await page.getByLabel('Slope limit', { exact: true }).fill('0.65');
  await expect(page.getByText('Default: 0.7')).toBeVisible();
  await expect(page.getByRole('radio', { name: 'Custom' })).toBeChecked();

  await page.getByLabel('Largest area').fill('500');
  await expect(page.getByText('Must be 1 to 200, not 500.')).toBeVisible();
  await expect(page.getByText('A value under Advanced is not valid.')).toBeVisible();
  await expect(generate(page)).toBeDisabled();
  await shoot(page, 'advanced-invalid');

  await page.getByLabel('Largest area').fill('50');
  await page.getByRole('button', { name: 'Reset to defaults' }).click();
  await shoot(page, 'advanced-end');
  await expect(page.getByLabel('Slope limit', { exact: true })).toHaveValue('0.7');
  await expect(page.getByRole('radio', { name: 'Same as GMod' })).toBeChecked();
  await expect(generate(page)).toBeEnabled();

  await page.getByRole('radio', { name: 'Full' }).check();
  await expect(page.getByLabel('Encounter spots')).toBeChecked();
  await page.getByLabel('Hiding spots', { exact: true }).uncheck();
  await expect(page.getByLabel('Encounter spots')).not.toBeChecked();
  await expect(page.getByLabel('Encounter spots')).toBeDisabled();
});

/** How many lines of text an element takes. */
const linesOf = (page: Page, text: string) =>
  page.getByText(text).evaluate((element) => Math.round(element.getBoundingClientRect().height / parseFloat(getComputedStyle(element).lineHeight)));

test('the presets', async ({ page }) => {
  await open(page);
  await option(page, 'gm_construct').click();
  for (const [width, height] of [[900, 640], [720, 520]] as const) {
    await page.setViewportSize({ width, height });
    for (const [name, meaning] of [
      ['Same as GMod', "What GMod's nav_generate writes: the mesh, hiding spots and visibility."],
      ['Mesh only', 'Areas and connections only. The quickest. GMod will say the mesh needs nav_analyze.'],
      ['Full', 'Adds sniper spots and encounter spots, as GMod does with nav_quicksave 0. The slowest.'],
    ] as const) {
      await page.getByRole('radio', { name }).check();
      await expect(page.getByText(meaning, { exact: true })).toBeVisible();
      expect(await linesOf(page, meaning)).toBeLessThanOrEqual(width === 900 ? 1 : 2);
      const tops = await page.getByRole('radio').evaluateAll((all) => all.map((radio) => radio.getBoundingClientRect().top));
      expect(new Set(tops).size).toBe(1);
      await shoot(page, `preset-${name.split(' ')[0]!.toLowerCase()}-${width}`);
    }
  }

  // The result names only what was computed.
  await page.getByRole('radio', { name: 'Mesh only' }).check();
  await generate(page).click();
  await expect(page.getByText(/^Done in [\d:]+ · [\d,]+ areas · [\d,]+ connections$/)).toBeVisible({ timeout: 15_000 });
});

test('where to save', async ({ page }) => {
  await open(page);
  await option(page, 'gm_flatgrass').click();
  await page.getByRole('combobox', { name: 'Save to' }).selectOption('Next to the map');
  await expect(page.getByTitle('C:\\Users\\Sam\\Downloads\\gm_flatgrass.nav')).toBeVisible();
  await page.getByRole('button', { name: 'Choose folder…' }).click();
  await expect(page.getByTitle('E:\\Server\\garrysmod\\maps\\gm_flatgrass.nav')).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Save to' })).toHaveValue('folder');
});

test('the theme button', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark' });
  await open(page);
  const background = () => page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor);
  const dark = await background();
  await page.getByRole('button', { name: 'Theme: System' }).click();
  await expect(page.getByRole('button', { name: 'Theme: Light' })).toBeVisible();
  const light = await background();
  expect(light).not.toBe(dark);
  await page.getByRole('button', { name: 'Theme: Light' }).click();
  expect(await background()).toBe(dark);
  await open(page, '?theme=light');
  expect(await background()).toBe(light);
});

test('the smallest window', async ({ page }) => {
  await page.setViewportSize({ width: 720, height: 520 });
  await open(page, '?state=done');
  await expect.poll(() => coloursInPreview(page)).toBeGreaterThan(10);
  await shoot(page, 'smallest-done');
  await page.getByRole('button', { name: 'Back to options' }).click();
  await shoot(page, 'smallest-idle');
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  expect(overflow).toBeLessThanOrEqual(0);
});

test('fifty thousand areas pan and zoom without stalling', async ({ page }) => {
  await open(page, '?state=done&areas=50000');
  await expect(page.locator('.legend')).toContainText(/5\d,\d{3} areas/);
  await expect.poll(() => coloursInPreview(page)).toBeGreaterThan(10);
  const box = (await page.locator('canvas').boundingBox())!;
  await page.mouse.move(box.x + 300, box.y + 150);
  // The time the page itself is busy for each move, with every area on screen.
  const busy = await page.evaluate(async () => {
    const canvas = document.querySelector('canvas')!;
    const times: number[] = [];
    for (let i = 0; i < 30; i++) {
      const start = performance.now();
      canvas.dispatchEvent(new WheelEvent('wheel', { deltaY: i % 2 ? 60 : -60, clientX: 600, clientY: 300, bubbles: true, cancelable: true }));
      await new Promise(requestAnimationFrame);
      await new Promise((done) => setTimeout(done));
      times.push(performance.now() - start);
    }
    return times.sort((a, b) => a - b)[15]!;
  });
  console.log(`median frame with 50,000 areas on screen: ${busy.toFixed(1)} ms`);
  expect(busy).toBeLessThan(100);
});

/** How many rows of the list can be seen, not just how many there are. */
const rowsInSight = (page: Page) =>
  list(page).evaluate((element) => {
    const frame = element.getBoundingClientRect();
    return [...element.querySelectorAll('[role=option]')].filter((row) => {
      const { top, bottom } = row.getBoundingClientRect();
      return bottom > frame.top && top < frame.bottom;
    }).length;
  });

test('the list is still there after a refresh far down', async ({ page }) => {
  await open(page, '?state=many');
  await list(page).evaluate((element) => (element.scrollTop = 60_000));
  await expect.poll(() => rowsInSight(page)).toBeGreaterThan(10);
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(list(page)).toBeVisible();
  await expect.poll(() => rowsInSight(page)).toBeGreaterThan(10);

  await list(page).focus();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(page.getByText('Looking for')).toHaveCount(0);
  await expect(option(page, 'd3_breen_01')).toBeInViewport();
});

test('the list is still there after a search without a match', async ({ page }) => {
  await open(page, '?state=many');
  await list(page).evaluate((element) => (element.scrollTop = 60_000));
  await expect.poll(() => rowsInSight(page)).toBeGreaterThan(10);
  await page.getByRole('searchbox').fill('zzzz');
  await expect(page.getByText('No map name contains “zzzz”.')).toBeVisible();
  await page.getByRole('searchbox').fill('gm');
  await expect.poll(() => rowsInSight(page)).toBeGreaterThan(10);
});

test('the list shows that it has the focus', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Refresh' }).focus();
  await page.keyboard.press('Tab');
  await expect(list(page)).toBeFocused();
  await expect(list(page)).toHaveCSS('outline-style', 'solid');
  await shoot(page, 'list-focus');
  await page.keyboard.press('ArrowDown');
  await expect(option(page, 'gm_construct')).toHaveCSS('outline-style', 'solid');
  await expect(option(page, 'gm_flatgrass')).toHaveAttribute('aria-posinset', '2');
  await expect(option(page, 'gm_flatgrass')).toHaveAttribute('aria-setsize', '300');
  await list(page).evaluate((element) => (element.scrollTop = 4000));
  await expect(list(page)).not.toHaveAttribute('aria-activedescendant');
  await expect(list(page)).toHaveCSS('outline-style', 'solid');
});

test('loading, and cancelled', async ({ page }) => {
  await page.goto('/?state=loading');
  await expect(page.getByText(/^Reading .+ · 12 of 340$/)).toBeVisible();
  await expect(page.getByRole('radio', { name: 'Full' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Theme' })).toBeDisabled();
  await shoot(page, 'loading');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('region', { name: 'Map' })).toContainText('Loading was cancelled.');
  await expect(page.getByText("Garry's Mod was not found.")).toHaveCount(0);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Browse…' })).toBeEnabled();
  await shoot(page, 'loading-cancelled');
  await page.getByRole('button', { name: 'Refresh' }).click();
  await expect(option(page, 'gm_construct')).toBeVisible();
});

test('a start that fails', async ({ page }) => {
  await open(page, '?state=failed');
  await expect(page.getByRole('alert')).toContainText('The Steam folder could not be read.');
  await expect(page.getByRole('alert')).toBeVisible();
  await expect(page.getByText("Garry's Mod was not found.")).toHaveCount(0);
  await shoot(page, 'failed');
});

test('a file that is not a map', async ({ page }) => {
  await open(page, '?state=badfile');
  await page.getByRole('button', { name: 'Browse…' }).click();
  const alert = page.getByRole('alert');
  await expect(alert).toContainText('C:\\Users\\Sam\\Downloads\\notes.bsp is not a Source map.');
  await expect(alert).toBeVisible();
  await page.mouse.move(700, 500);
  await shoot(page, 'badfile');
  await page.getByRole('button', { name: 'Dismiss' }).click();
  await expect(alert).toHaveCount(0);
});

test('the preview follows the pixel ratio', async ({ page }) => {
  // Chromium changes the ratio here without the event that a real move between
  // monitors sends, so the test keeps the queries and sends it.
  await page.addInitScript(() => {
    const matchMedia = window.matchMedia.bind(window);
    const queries: MediaQueryList[] = [];
    window.matchMedia = (text) => {
      const query = matchMedia(text);
      if (text.includes('resolution')) queries.push(query);
      return query;
    };
    window.addEventListener('test:moved', () => queries.at(-1)?.dispatchEvent(new Event('change')));
  });
  await open(page, '?state=done');
  const pixels = () => page.locator('canvas').evaluate((canvas: HTMLCanvasElement) => canvas.width / canvas.clientWidth);
  await expect.poll(pixels).toBe(2);
  const session = await page.context().newCDPSession(page);
  await session.send('Emulation.setDeviceMetricsOverride', { width: 900, height: 640, deviceScaleFactor: 1, mobile: false });
  await page.evaluate(() => window.dispatchEvent(new Event('test:moved')));
  await expect.poll(pixels).toBe(1);
});

/** Whether the page keeps the browser from doing what it does by itself. */
const isStopped = (page: Page, selector: string, type: 'keydown' | 'contextmenu', init: object = {}) =>
  page.locator(selector).first().evaluate(
    (element, [type, init]) => {
      const Kind = type === 'keydown' ? KeyboardEvent : MouseEvent;
      return !element.dispatchEvent(new Kind(type as string, { bubbles: true, cancelable: true, ...(init as object) }));
    },
    [type, init] as const,
  );

test('the keys that reload a page read the maps again instead', async ({ page }) => {
  await open(page);
  await option(page, 'gm_construct').click();
  await page.evaluate(() => ((window as { stays?: boolean }).stays = true));
  for (const init of [{ key: 'F5' }, { key: 'r', ctrlKey: true }, { key: 'R', ctrlKey: true, shiftKey: true }]) {
    expect(await isStopped(page, 'body', 'keydown', init)).toBe(true);
    await expect(page.getByRole('button', { name: 'Refresh' })).toBeDisabled();
    // Also while that goes on, when they do nothing.
    expect(await isStopped(page, 'body', 'keydown', init)).toBe(true);
    await expect(option(page, 'gm_construct')).toHaveAttribute('aria-selected', 'true');
  }
  expect(await isStopped(page, 'body', 'keydown', { key: 'r' })).toBe(false);
  await page.getByRole('searchbox').press('F5');
  await expect(page.getByRole('button', { name: 'Refresh' })).toBeDisabled();
  expect(await page.evaluate(() => (window as { stays?: boolean }).stays)).toBe(true);

  await open(page, '?state=running');
  expect(await isStopped(page, 'body', 'keydown', { key: 'F5' })).toBe(true);
  await expect(page.getByRole('button', { name: 'Cancel' })).toBeEnabled();
});

test('the menu of the page is only there to edit text', async ({ page }) => {
  await open(page);
  await expect(option(page, 'gm_construct')).toBeVisible();
  for (const selector of ['body', 'h1', '[role=option]', 'input[type=radio]']) {
    expect(await isStopped(page, selector, 'contextmenu')).toBe(true);
  }
  expect(await isStopped(page, 'input[type=search]', 'contextmenu')).toBe(false);
});

test('a folder that cannot be opened is said', async ({ page }) => {
  await open(page, '?state=nofolder');
  await page.getByRole('button', { name: 'Open folder' }).click();
  await expect(page.getByRole('alert')).toContainText('garrysmod\\maps is not there any more.');
  await expect(page.getByRole('alert')).toBeVisible();
  await expect(page.getByText(/^Done in/)).toBeVisible();
  await shoot(page, 'nofolder');
});

test('a second click on Cancel does not start another job', async ({ page }) => {
  await open(page, '?state=running');
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(generate(page)).toBeEnabled();
  await generate(page).dispatchEvent('click', { detail: 2 });
  await expect(generate(page)).toBeVisible();
});

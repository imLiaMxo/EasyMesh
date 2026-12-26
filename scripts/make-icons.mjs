// Draws the app's icon and makes the files that the Windows app needs of it.
// Run from anywhere: node scripts/make-icons.mjs
// Playwright comes from the interface's packages (npm --prefix ui ci) and its
// browser from `npx playwright install chromium` in ui/.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, cpSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const { chromium } = createRequire(join(root, 'ui/package.json'))('@playwright/test');

const SIZE = 1024;
const ICONS = ['32x32.png', '128x128.png', '128x128@2x.png', 'icon.png', 'icon.ico'];

// The interface's accent and background in its dark theme.
const css = readFileSync(join(root, 'ui/src/app.css'), 'utf8');
function dark(name) {
  const colour = css.match(new RegExp(`--${name}: light-dark\\([^,]+, (#[0-9a-f]{6})\\)`))?.[1];
  if (!colour) throw new Error(`--${name} was not found in ui/src/app.css`);
  return colour;
}

// Areas on a grid of 32. All numbers are even, so that the edges are sharp at 16 too.
const areas = [
  [6, 6, 12, 8],
  [20, 6, 6, 12],
  [6, 16, 4, 10],
  [12, 16, 6, 4],
  [12, 22, 14, 4],
];
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="0 0 32 32">
  <rect width="32" height="32" rx="6" fill="${dark('bg')}"/>
  ${areas.map(([x, y, w, h]) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="${dark('accent')}"/>`).join('\n  ')}
</svg>`;

const temp = mkdtempSync(join(tmpdir(), 'easymesh-icons-'));
try {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: SIZE, height: SIZE } });
  await page.setContent(`<style>body { margin: 0 } svg { display: block }</style>${svg}`);
  const png = join(temp, 'source.png');
  await page.screenshot({ path: png, omitBackground: true });
  await browser.close();

  const made = join(temp, 'icons');
  // npx is a script on Windows, which only a shell starts, and that splits at spaces.
  const shell = process.platform === 'win32';
  const quoted = (path) => (shell ? `"${path}"` : path);
  execFileSync('npx', ['--yes', '@tauri-apps/cli@2', 'icon', quoted(png), '-o', quoted(made)], { stdio: 'inherit', shell });
  // It makes sets for the Mac, phones and the Windows store as well.
  for (const name of ICONS) cpSync(join(made, name), join(root, 'src-tauri/icons', name));
} finally {
  rmSync(temp, { recursive: true, force: true });
}

// Writes THIRD-PARTY-NOTICES.txt: what other people's code is in the Windows app, the
// command-line tool and the interface, and its licences. Run it after a dependency
// changed, from anywhere: node scripts/third-party-notices.mjs
// It needs the interface's packages (npm --prefix ui ci), and cargo, which downloads
// the crates that are not there yet.
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));

/** Tools by the lock file, but parts of them end up in the page. */
const BUNDLED = ['svelte', 'esm-env'];

/** Crates that are used on Windows, without those that only build or test something. */
function crates(manifest) {
  const args = ['metadata', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc', '--manifest-path', join(root, manifest)];
  const { packages, resolve, workspace_members: own } = JSON.parse(execFileSync('cargo', args, { encoding: 'utf8', maxBuffer: 1 << 28 }));
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node]));
  const used = new Set(own);
  // A set can grow while it is gone through.
  for (const id of used) {
    for (const { pkg, dep_kinds: kinds } of nodes.get(id).deps) {
      if (kinds.some(({ kind }) => kind === null)) used.add(pkg);
    }
  }
  return packages
    // Without a source it is part of this repository.
    .filter(({ id, source }) => used.has(id) && source)
    .map(({ name, version, license, repository, manifest_path: path }) => ({ name, version, license, url: repository, folder: dirname(path) }));
}

function npmPackages() {
  const { packages } = JSON.parse(readFileSync(join(root, 'ui/package-lock.json'), 'utf8'));
  return Object.entries(packages)
    .map(([path, entry]) => ({ ...entry, path, name: path.replace(/^.*node_modules\//, '') }))
    .filter(({ path, name, dev }) => path && (!dev || BUNDLED.includes(name)))
    .map(({ path, name, version, license }) => ({ name, version, license, url: `https://www.npmjs.com/package/${name}`, folder: join(root, 'ui', path) }));
}

/** The licence texts that come with a package. Where there is a choice, MIT is chosen. */
function texts({ license, folder }) {
  const files = readdirSync(folder, { withFileTypes: true })
    .filter((file) => file.isFile() && /^(un)?licen[cs]e|^copying|^notice/i.test(file.name))
    .map((file) => file.name)
    .sort();
  const mit = files.filter((name) => /mit/i.test(name));
  const chosen = / OR |\//.test(license) && !license.includes('AND') && mit.length > 0 ? mit : files;
  return chosen.map((name) => readFileSync(join(folder, name), 'utf8').replace(/[ \t]*\r?\n/g, '\n').trim());
}

const key = ({ name, version }) => `${name} ${version}`;
const sorted = (packages) => [...new Map(packages.map((p) => [key(p), p])).entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, p]) => p);
const lines = (packages) => packages.map((p) => `${key(p)}\n    ${p.license ?? 'licence not stated'}\n    ${p.url ?? 'no address given'}`).join('\n');

const rust = sorted([...crates('Cargo.toml'), ...crates('src-tauri/Cargo.toml')]);
const npm = sorted(npmPackages());

/** Each text once, with the packages that it comes with. */
const byText = new Map();
for (const p of [...rust, ...npm]) {
  for (const text of texts(p)) byText.set(text, [...(byText.get(text) ?? []), key(p)]);
}
const rule = '-'.repeat(80);

writeFileSync(
  join(root, 'THIRD-PARTY-NOTICES.txt'),
  `EasyMesh contains code by other people. This file says whose, and under which licences.
All of it is used as published, without changes. The source of each package is at the
address given with it, which goes for the ones under the Mozilla Public License 2.0
(MPL-2.0) in particular. EasyMesh itself is under the MIT licence.

This file is made by scripts/third-party-notices.mjs.


RUST CRATES (Windows app and command-line tool)

${lines(rust)}


NPM PACKAGES (interface)

${lines(npm)}


LICENCE TEXTS

These are as they come with the packages. Where a package offers a choice of licences
that includes MIT, only that one is here.

${[...byText].map(([text, names]) => `${rule}\n${names.join(', ')}\n${rule}\n\n${text}\n`).join('\n')}`,
);
console.log(`${rust.length} crates, ${npm.length} npm packages, ${byText.size} licence texts`);

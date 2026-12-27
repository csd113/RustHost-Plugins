import { constants, copyFileSync, lstatSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, requireThat, runners, version } from '../metadata.mjs';
import { directory, exact, fingerprint, indexFiles, publicKey, reader, same, temporary } from './files.mjs';
import { checkReceipt } from './packages.mjs';
import { downloadUrl, filename, publisher, releaseNotes, tagOf } from './plan.mjs';
import { withSigner } from './sign.mjs';

const url = (item, name) => `${publisher.homepage}/releases/download/${tagOf(item)}/${name}`;
const exists = path => Boolean(lstatSync(path, { throwIfNoEntry: false }));

// Do not let the catalogue act as a list of arbitrary download destinations.
// Reject a partially accepted entry, duplicate target, or unsigned fallback.
export function catalogueRows(data, mapping = runners()) {
  same(data.publisher, publisher, 'Wrong catalogue publisher');
  requireThat(data.format === 1 && Number.isSafeInteger(data.serial) && data.serial > 0 &&
    Number.isFinite(Date.parse(data.generated)) && data.plugins.length, 'Invalid or empty catalogue');
  const rows = new Map();
  const ids = new Set();
  for (const entry of data.plugins) {
    requireThat(pluginId.test(entry.id) && !ids.has(entry.id) && entry.name.trim() && entry.summary.trim() && entry.releases.length,
      'Invalid catalogue plugin');
    ids.add(entry.id);
    const versions = new Set();
    for (const release of entry.releases) {
      const item = { id: entry.id, version: release.version };
      requireThat(version.test(item.version) && !versions.has(item.version) && release.notes?.trim() && release.artifacts.length,
        'Invalid catalogue release');
      same(release.protocol, [1], 'Unexpected catalogue protocol');
      versions.add(item.version);
      for (const artifact of release.artifacts) {
        const { target, size, sha256 } = artifact;
        const file = filename(item, target);
        requireThat(!rows.has(file) && Object.hasOwn(mapping, target) && artifact.url === url(item, file) &&
          Number.isSafeInteger(size) && size > 0 && size <= 1024 ** 3 && /^[a-f0-9]{64}$/.test(sha256),
          'Invalid or duplicate catalogue asset');
        rows.set(file, { ...item, name: entry.name, summary: entry.summary, target, size, sha256,
          protocol: release.protocol, host: release.host ?? [], plugins: release.plugins ?? [], notes: release.notes });
      }
    }
  }
  return rows;
}

export function committed(tools, pin, dir = 'catalogue') {
  const empty = { serial: 0, rows: new Map() };
  if (!exists(dir)) {
    requireThat(!pin, 'Missing pinned catalogue key');
    return empty;
  }
  directory(dir);
  const key = join(dir, 'official.pub');
  same(fingerprint(key).sha256, pin, 'Missing or changed publisher key pin');
  const read = reader(tools);
  read('key', key);
  const hasCatalogue = indexFiles.some(file => exists(join(dir, file)));
  exact(dir, ['official.pub', ...(hasCatalogue ? indexFiles : [])]);
  if (!hasCatalogue) return empty;
  for (const file of indexFiles) fingerprint(join(dir, file), true);
  const data = read('catalogue', dir, key);
  return { serial: data.serial, rows: catalogueRows(data) };
}

export function advance(previous, current) {
  same(current.serial, previous.serial + 1, 'Expected the next catalogue serial');
  const retained = new Set();
  for (const [file, row] of previous.rows) {
    same(current.rows.get(file), row, 'Previous release was dropped or changed');
    retained.add(tagOf(row));
  }
  const added = new Set();
  for (const [file, row] of current.rows) {
    if (!previous.rows.has(file)) added.add(tagOf(row));
  }
  requireThat(added.size === 1 && !retained.has([...added][0]), 'Expected exactly one new plugin version');
}

// An authentic next serial alone could belong to a different release run.
export function checkUpdate(plan, previous, next) {
  advance(previous, next);
  const added = [...next.rows.values()].filter(row => tagOf(row) === tagOf(plan));
  same(added.map(row => row.target).sort(), [...plan.targets].sort(), 'Wrong plugin or platforms');
  for (const row of added) same(row.notes, releaseNotes(plan), 'Wrong source or run');
}

export function expectedAssets(plan, previous, signed) {
  checkReceipt(plan, signed);
  const rows = new Map(previous.rows);
  for (const row of previous.rows.values()) {
    requireThat(tagOf(row) !== tagOf(plan), 'A published version cannot be replaced');
  }
  for (const { file, target, size, sha256 } of signed.records) {
    rows.set(file, { id: plan.id, version: plan.version, target, size, sha256 });
  }
  return rows;
}

// Check at publication and again before catalogue signing. Authenticate
// every retained package against the signed baseline and the full key.
export function verifyPublished(plan, tools, dir, signed, previous) {
  same(previous.serial, plan.serial, 'Catalogue changed after approval');
  const expected = expectedAssets(plan, previous, signed);
  exact(dir, expected.keys());
  const read = reader(tools);
  const notes = new Map();
  const descriptions = new Map();
  // The pinned packer takes each plugin's name and summary from the first
  // package in filename order, including previously published versions.
  for (const file of [...expected.keys()].sort()) {
    const row = expected.get(file);
    const path = join(dir, file);
    same(fingerprint(path, true), { sha256: row.sha256, size: row.size }, 'Published package changed');
    const info = temporary(root => read('signed', path, join(root, 'package'), publicKey));
    same([info.id, info.version, info.target], [row.id, row.version, row.target], 'Wrong published manifest');
    if (!previous.rows.has(file)) {
      same(info.digest, signed.records.find(r => r.file === file).digest, 'Wrong published package digest');
    }
    if (!descriptions.has(row.id)) descriptions.set(row.id, [info.name, info.summary]);
    const key = `${row.id} ${row.version}`;
    const note = row.notes ?? releaseNotes(plan);
    notes.set(key, note);
    const [name, summary] = descriptions.get(row.id);
    const metadata = { name, summary, host: info.host, plugins: info.plugins, protocol: info.protocol, notes: note };
    if (previous.rows.has(file)) same(row, { ...row, ...metadata }, 'Previous manifest differs from catalogue');
    expected.set(file, { ...row, ...metadata });
  }
  return { expected, descriptions, notes };
}

export function catalogue(plan, tools, dir, out, signed, credentials) {
  const previous = committed(tools, plan.key);
  const { expected, descriptions, notes } = verifyPublished(plan, tools, dir, signed, previous);
  const read = reader(tools);
  const source = [`url = "${downloadUrl}"`, '[publisher]', `name = "${publisher.name}"`,
    `homepage = "${publisher.homepage}"`, '[notes]',
    ...[...notes].map(([key, note]) => `${JSON.stringify(key)} = ${JSON.stringify(note)}`), ''];
  writeFileSync(join(dir, 'catalogue.toml'), source.join('\n'), { flag: 'wx' });
  withSigner(tools, credentials, pack => pack(['catalogue', dir, '--serial', String(previous.serial + 1)]));
  const data = read('catalogue', dir, publicKey);
  const rows = catalogueRows(data);
  same(new Map(data.plugins.map(p => [p.id, [p.name, p.summary]])), descriptions,
    'Catalogue descriptions differ from published manifests');
  advance(previous, { serial: data.serial, rows });
  same(rows, expected, 'Catalogue differs from published packages');
  mkdirSync(out);
  for (const file of indexFiles) {
    fingerprint(join(dir, file), true);
    copyFileSync(join(dir, file), join(out, file), constants.COPYFILE_EXCL);
  }
  exact(out, indexFiles);
  same(read('catalogue', out, publicKey), data, 'Final signed catalogue changed');
}

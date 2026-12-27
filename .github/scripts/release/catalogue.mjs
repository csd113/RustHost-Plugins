import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, requireThat, runners, version } from '../metadata.mjs';
import { fingerprint, reader, same } from './files.mjs';
import { filename, publisher, releaseNotes, tagOf } from './plan.mjs';

const url = (item, name) => `${publisher.homepage}/releases/download/${tagOf(item)}/${name}`;

// Do not let the catalogue act as a list of arbitrary download destinations.
// Reject a partially accepted entry, duplicate target, or unexpected URL.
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
      requireThat(version.test(item.version) && !item.version.includes('-') && !versions.has(item.version) && release.notes?.trim() && release.artifacts.length,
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

function advance(previous, current) {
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
function checkUpdate(plan, previous, next) {
  advance(previous, next);
  const added = [...next.rows.values()].filter(row => tagOf(row) === tagOf(plan));
  same(added.map(row => row.target).sort(), [...plan.targets].sort(), 'Wrong plugin or platforms');
  for (const row of added) same(row.notes, releaseNotes(plan), 'Wrong source or run');
}

// Build the next format-1 catalogue from the installer reader's results.
// The release asset is published atomically with the packages it adds.
export function catalogue(plan, tools, dir, previous, records, packages) {
  const data = structuredClone(previous);
  const [{ id, name, summary, version, protocol, host, plugins }] = packages;
  for (const info of packages) {
    same([info.name, info.summary, info.protocol, info.host, info.plugins],
      [name, summary, protocol, host, plugins], 'Release metadata differs by target');
  }
  const artifacts = records.map(({ file, target, size, sha256 }) =>
    ({ target, size, sha256, url: url(plan, file) }));
  let entry = data.plugins.find(p => p.id === id);
  if (!entry) {
    entry = { id, name, summary, releases: [] };
    data.plugins.push(entry);
  }
  entry.releases.push({ version, protocol, host, plugins, notes: releaseNotes(plan), artifacts });
  data.serial++;
  data.generated = new Date().toISOString();
  const file = join(dir, 'catalogue.json');
  writeFileSync(file, JSON.stringify(data, null, 2) + '\n', { flag: 'wx' });
  const checked = reader(tools)('catalogue', dir);
  same(checked, data, 'Catalogue did not round trip through RustHost');
  checkUpdate(plan, { serial: previous.serial, rows: previous.serial ? catalogueRows(previous) : new Map() },
    { serial: data.serial, rows: catalogueRows(checked) });
  return { file, ...fingerprint(file, true) };
}

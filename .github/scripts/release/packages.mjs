import { constants, copyFileSync, lstatSync, mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { requireThat } from '../metadata.mjs';
import { exact, fingerprint, invoke, publicKey, reader, same, sha256, temporary, text } from './files.mjs';
import { filename, notices, program, source } from './plan.mjs';

const copy = (from, to) => copyFileSync(from, to, constants.COPYFILE_EXCL);
const binding = plan => sha256(JSON.stringify(plan));
export const nativeDir = (plan, target) => `native-${plan.run}-${plan.attempt}-${target}`;

// Cargo's JSON contains local paths. Only export source IDs and the digest
// of the actual compiler output. The plugin itself is the sole path crate.
export function native(plan, target, log, out) {
  requireThat(plan.targets.includes(target), 'Unplanned build target');
  const binary = program(plan.id, target);
  const path = resolve('target/release', binary);
  const dependencies = new Set();
  let executable = false;
  const events = text(log, 64 << 20).trimEnd().split('\n').map(line => JSON.parse(line));
  same(events.at(-1), { reason: 'build-finished', success: true }, 'Build did not finish');
  for (const event of events.filter(e => e.reason === 'compiler-artifact')) {
    if (event.package_id.startsWith('path+')) {
      requireThat(resolve(event.manifest_path) === resolve(plan.id, 'Cargo.toml'), 'Unexpected path dependency');
      if (event.executable) {
        requireThat(!executable && resolve(event.executable) === path && event.target.name === plan.id &&
          event.target.kind.includes('bin') && event.profile.test === false &&
          event.profile.debug_assertions === false && event.profile.debuginfo === 0, 'Unexpected release executable');
        executable = true;
      }
    } else {
      requireThat(/^(registry\+https:\/\/github\.com\/rust-lang\/crates\.io-index|git\+https:\/\/github\.com\/csd113\/RustHost\?rev=[a-f0-9]{40})#[a-zA-Z0-9_-]+@[a-zA-Z0-9.+-]+$/.test(event.package_id),
        'Unrecognized dependency source');
      dependencies.add(event.package_id);
    }
  }
  requireThat(executable && dependencies.size, 'Missing compiler evidence');
  // Like rusthost-pack, allow hard links only for Cargo's exact build
  // output. The private copy and every transferred file must be unlinked.
  const info = lstatSync(path);
  requireThat(info.isFile() && info.size > 0 && info.size <= 1024 ** 3, 'Invalid compiler output');
  mkdirSync(out);
  const staged = join(out, binary);
  copy(path, staged);
  const record = { binding: binding(plan), target, binary: fingerprint(staged, true), dependencies: [...dependencies].sort() };
  const after = lstatSync(path);
  requireThat(after.isFile() && after.ino === info.ino && after.dev === info.dev &&
    after.ctimeMs === info.ctimeMs && record.binary.size === info.size, 'Compiler output changed during staging');
  writeFileSync(join(out, 'build.json'), JSON.stringify(record), { flag: 'wx' });
}

// Each notice refers to the exact source revision or registry checksum and
// one or more full license texts. A version bump requires a new notice review.
export function licensed(inventory, lock, dependencies) {
  const [index, ...sections] = inventory.replaceAll('\r\n', '\n').split(/\n==== ([a-f0-9]{12}) ====\n\n/);
  const texts = new Set();
  for (let i = 0; i < sections.length; i += 2) {
    const id = sections[i];
    const body = sections[i + 1].trimEnd();
    requireThat(!texts.has(id) && body && sha256(body).slice(0, 12) === id, 'Missing or altered license text');
    texts.add(id);
  }
  const rows = new Set();
  for (const line of index.split('\n').filter(s => s.includes(' | ') && !s.startsWith('Crate | '))) {
    const [name, version, pin, license, refs, ...extra] = line.split(' | ');
    const key = `${name} ${version} ${pin}`;
    requireThat(license && !extra.length && !rows.has(key) && refs.split(',').every(id => texts.has(id)),
      'Invalid or incomplete dependency notice');
    rows.add(key);
  }
  requireThat(Array.isArray(dependencies) && dependencies.length && new Set(dependencies).size === dependencies.length,
    'Incomplete compiler dependency list');
  const packages = new Map();
  for (const { name, version, source, checksum } of lock.package) {
    if (!source) continue;
    const [origin, revision] = source.split('#');
    const key = `${origin}#${name}@${version}`;
    requireThat(!packages.has(key), 'Ambiguous source in lockfile');
    packages.set(key, `${name} ${version} ${checksum ?? revision}`);
  }
  requireThat(dependencies.every(id => rows.has(packages.get(id))), 'Missing notice for a compiled dependency');
}

export function assemble(plan, tools, inputs, out) {
  const read = reader(tools);
  const { files } = source(plan, read);
  const inventory = text(join(plan.id, notices));
  const lock = read('toml', text('Cargo.lock'));
  exact(inputs, plan.targets.map(target => nativeDir(plan, target)));
  mkdirSync(out);
  const records = temporary(stage => {
    for (const file of files) {
      mkdirSync(dirname(join(stage, file)), { recursive: true });
      copy(join(plan.id, file), join(stage, file));
    }
    return plan.targets.map(target => {
      const dir = join(inputs, nativeDir(plan, target));
      const name = program(plan.id, target);
      exact(dir, ['build.json', name]);
      const record = JSON.parse(text(join(dir, 'build.json')));
      requireThat(record.binding === binding(plan) && record.target === target, 'Build came from another run or target');
      const binary = join(dir, name);
      same(fingerprint(binary, true), record.binary, 'Native binary changed');
      licensed(inventory, lock, record.dependencies);
      const result = invoke(tools, 'rusthost-pack', ['plugin', '--manifest', join(stage, 'plugin.toml'),
        '--binary', binary, '--target', target, '--out', out]);
      const digest = /\nPackage digest: ([a-f0-9]{64})\n$/.exec(result)?.[1];
      requireThat(digest, 'Missing package digest');
      const file = filename(plan, target);
      return { target, file, digest, binary: record.binary, ...fingerprint(join(out, file), true) };
    });
  });
  exact(out, records.map(r => r.file));
  return { binding: binding(plan), records };
}

// Check the receipt even when reading back a published release. The job
// that prepares the catalogue must never trust a list from another run.
export function checkReceipt(plan, receipt) {
  same(receipt.binding, binding(plan), 'Wrong release, commit or workflow run');
  same(receipt.records.map(({ target, file }) => [target, file]),
    plan.targets.map(t => [t, filename(plan, t)]), 'Wrong artifact list');
  const valid = item => Number.isSafeInteger(item.size) && item.size > 0 && item.size <= 1024 ** 3 &&
    typeof item.sha256 === 'string' && /^[0-9a-f]{64}$/.test(item.sha256);
  for (const record of receipt.records) {
    requireThat(valid(record) && valid(record.binary) && typeof record.digest === 'string' &&
      /^[0-9a-f]{64}$/.test(record.digest), 'Invalid release digest or size');
  }
}

export function compareBytes(plan, dir, receipt) {
  checkReceipt(plan, receipt);
  exact(dir, receipt.records.map(r => r.file));
  for (const { file, size, sha256 } of receipt.records) {
    // Archive metadata is outside the decompressed member contents.
    same(fingerprint(join(dir, file), true), { size, sha256 }, 'Artifact changed in transit');
  }
}

export function verify(plan, tools, dir, receipt, signed) {
  compareBytes(plan, dir, receipt);
  const read = reader(tools);
  const { files, manifest } = source(plan, read);
  if (signed) same(fingerprint(publicKey).sha256, plan.key, 'Wrong publisher');
  return receipt.records.map(record => temporary(stage => {
    const { target, file, digest, binary } = record;
    const unpacked = join(stage, 'package');
    const path = join(dir, file);
    const info = signed ? read('signed', path, unpacked, publicKey) : read('unsigned', path, unpacked);
    same([info.id, info.version, info.target, info.digest], [plan.id, plan.version, target, digest],
      'Package identity or digest differs from the build');
    const executable = `bin/${program(plan.id, target)}`;
    const expected = structuredClone(manifest);
    expected.compatibility.target = target;
    expected.process.executable = executable;
    const members = [...files, executable, 'package.sums'];
    if (signed) members.push('package.sums.minisig');
    for (const subdir of new Set(members.map(dirname))) {
      const prefix = subdir === '.' ? '' : subdir + '/';
      exact(join(unpacked, subdir), [...new Set(members.filter(f => f.startsWith(prefix))
        .map(f => f.slice(prefix.length).split('/')[0]))]);
    }
    for (const member of members) {
      const path = join(unpacked, member);
      const actual = fingerprint(path, true);
      if (member === 'plugin.toml') {
        same(read('toml', text(path)), expected, 'Packaged manifest does not match the source');
      } else if (member === executable) {
        same(actual, binary, 'Packaged binary differs from the native build');
      } else if (files.includes(member)) {
        same(actual, fingerprint(join(plan.id, member)), 'Packaged support file changed');
      }
    }
    return info;
  }));
}

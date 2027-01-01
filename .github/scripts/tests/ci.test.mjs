import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { lockGraph, matrix, select } from '../affected.mjs';
import { inventory, plugins, runners } from '../metadata.mjs';
import { bind, select as release, tagOf } from '../release/plan.mjs';

const mapping = runners();
const members = plugins(mapping);
const all = [...members.keys()];
const reference = [...members.values()].find(pkg => pkg.dependencies.some(dep => dep.name === 'rusthost-plugin'));
assert.ok(reference, 'At least one SDK-dependent reference plugin is required');
const lock = readFileSync(reference.name + '/Cargo.lock', 'utf8');
const graph = lockGraph(lock, reference);

test('release-only and documentation changes still have an independent required check', () => {
  assert.ok(graph);
  for (const path of ['.github/workflows/release.yml', '.github/scripts/verify-release.sh',
    '.github/scripts/release/github.mjs', '.github/release-check/src/main.rs', 'catalogue/catalogue.json',
    'README.md', `${reference.name}/README.md`]) {
    assert.deepEqual(select(members, [path], graph), []);
  }
  assert.deepEqual(select(members, ['rusthost-acme/src/main.rs'], graph), ['rusthost-acme']);
  assert.deepEqual(select(members, ['rusthost-acme/LICENSE.rs'], graph), ['rusthost-acme']);
  assert.deepEqual(select(members, ['rusthost-acme/src/a\nb.rs'], graph), ['rusthost-acme']);
  assert.deepEqual(select(members, ['.github/scripts/targets.json'], graph), all);
  assert.deepEqual(select(members, ['.github/scripts/toolchain.sh'], graph), all);
  assert.deepEqual(select(members, [`${reference.name}/README.md`, `${reference.name}/src/main.rs`], graph), [reference.name]);

  // Exercise the real aggregator for the two allowed cases and partial,
  // skipped or cancelled checks, including an empty plugin matrix.
  const code = execFileSync('ruby', ['-ryaml', '-e',
    "puts YAML.safe_load(File.read('.github/workflows/ci.yml'), aliases: true).dig('jobs','required','steps',0,'run')"]);
  for (const [PLAN, POLICY, ANY, VALIDATE, pass] of [
    ['success', 'success', 'false', 'skipped', true], ['success', 'success', 'true', 'success', true],
    ['success', 'failure', 'false', 'skipped', false], ['success', 'skipped', 'true', 'success', false],
    ['failure', 'success', 'true', 'success', false], ['success', 'success', 'true', 'skipped', false],
    ['success', 'success', 'false', 'success', false], ['success', 'success', 'true', 'cancelled', false],
    ['success', 'success', '', 'skipped', false],
  ]) {
    const run = spawnSync('bash', ['-eu'], { input: code, env: { PLAN, POLICY, ANY, VALIDATE } });
    assert.equal(run.status, pass ? 0 : 1);
  }
});

test('unknown, duplicate, ambiguous and unresolved lock data cannot narrow the matrix', () => {
  const entry = `name = "${reference.name}"\n`;
  const dep = ' "rusthost-plugin",';
  const current = lock.match(/\[\[package\]\]\nname = "rusthost-plugin"\nversion = "([^"]+)"/)[1];
  for (const input of [
    lock.replace('version = 4', 'version = 5'),
    lock.replace(entry, entry + 'unexpected_dependencies = ["opaque"]\n'),
    lock.replace(entry, entry + entry), lock.replace(entry, ''),
    lock.replace(dep, '  "rusthost-plugin",'), lock.replace(dep, ' "does-not-exist",'),
    lock.replace(dep, ' "rusthost-plugin 1.0.0 (git+https://invalid)",'),
    lock.replace(dep, dep + '\n' + dep),
    lock.replace(/checksum = "[a-f0-9]+"/, 'checksum = "bad"'),
    lock + '\n[[package]]\nname = "orphan"\nversion = "1.0.0"\n' +
      'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "' + '1'.repeat(64) + '"\n',
    lock + `\n[[package]]\nname = "rusthost-plugin"\nversion = "${current}-local"\n`,
  ]) {
    assert.notEqual(input, lock);
    assert.equal(lockGraph(input, reference), null);
  }
  assert.deepEqual(select(members, [], null), all);
});

test('each plugin lockfile selects only its owner and binds its cache key', () => {
  assert.deepEqual(select(members, ['Cargo.lock'], graph), []);
  for (const id of all) {
    assert.deepEqual(select(members, [id + '/Cargo.lock'], graph), [id]);
    assert.deepEqual(select(members, [id + '/catalogue.toml'], graph), [id]);
  }
  assert.equal(lockGraph(lock, { ...reference, version: reference.version + '-fixture' }), null);
  assert.equal(lockGraph(lock, members.get('rusthost-acme')), null);
  const changed = lockGraph(lock.replaceAll(/RustHost\?rev=[a-f0-9]{40}#[a-f0-9]{40}/g,
    `RustHost?rev=${'a'.repeat(40)}#${'a'.repeat(40)}`), reference);
  assert.ok(changed);
  assert.notDeepEqual(changed, graph);
  // Add a direct edge to a dependency already reachable through the SDK.
  // Only the reference plugin's root record changes, not the node set.
  const root = graph.find(row => row[0] === reference.name && !row[2]);
  const direct = new Set(root[4].map(dep => dep.split(' ')[0]));
  const reachable = graph.find(row => row[2] && !direct.has(row[0]));
  assert.ok(reachable);
  const record = lock.split('[[package]]\n').find(text => text.startsWith(`name = "${reference.name}"\n`));
  assert.ok(record);
  const alternate = record.replace('dependencies = [\n', `dependencies = [\n "${reachable[0]} ${reachable[1]}",\n`);
  assert.notEqual(record, alternate);
  const other = lock.replace(record, alternate);
  const rewired = lockGraph(other, reference);
  assert.ok(rewired);
  const nodes = g => g.map(row => row.slice(0, 4));
  assert.deepEqual(nodes(rewired), nodes(graph));
  assert.notDeepEqual(rewired, graph);
  const rows = matrix(['--package', reference.name]).include;
  assert.deepEqual(rows.map(row => row.target), reference.checks);
  for (const row of rows) assert.match(row['cache-key'], /^[a-f0-9]{64}$/);
  assert.throws(() => matrix(['--package', 'release-check']));
  assert.throws(() => matrix(['--package', `../${reference.name}`]));
});

test('each mapping is checked even before an empty matrix is selected', () => {
  for (const target of Object.keys(mapping)) {
    const altered = { ...mapping, [target]: 'self-hosted' };
    assert.throws(() => runners(JSON.stringify(altered, null, 2) + '\n'));
    delete altered[target];
    assert.throws(() => runners(JSON.stringify(altered, null, 2) + '\n'));
  }
  const metadata = inventory();
  const pkg = metadata.find(p => p.name === reference.name);
  pkg.metadata ??= {};
  const config = pkg.metadata.ci ??= {};
  for (const value of [null, 'linux', ['toString'], ['missing'], [reference.checks[0], reference.checks[0]]]) {
    config['release-targets'] = value;
    assert.throws(() => plugins(mapping, metadata));
  }
  // Release targets must still be checked if a separate check list omits one.
  config['check-targets'] = [];
  config['release-targets'] = ['x86_64-pc-windows-msvc'];
  assert.deepEqual(plugins(mapping, metadata).get(reference.name).checks,
    ['x86_64-unknown-linux-gnu', 'x86_64-pc-windows-msvc']);
});

test('target refusal and protected tag, version, commit and owner gates', () => {
  for (const pkg of members.values()) {
    if (pkg.releases.length) continue;
    const result = spawnSync('.github/scripts/verify-release.sh', [],
      { env: { ...process.env, GITHUB_REF_TYPE: 'branch', PACKAGE: pkg.name }, encoding: 'utf8' });
    assert.equal(result.status, 1);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /no release-targets/);
  }
  for (const id of ['rusthost-arti', 'rusthost-image', 'rusthost-transcode']) {
    const pkg = members.get(id);
    const tag = tagOf({ id, version: pkg.version });
    assert.equal(release({ GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: tag }, members), pkg);
    assert.deepEqual(matrix(['--package', id]).include.map(row => row.target), pkg.checks);
    assert.deepEqual(select(members, [id + '/src/main.rs'], graph), [id]);
  }
  const present = new Map([[reference.name, { ...reference, releases: [reference.checks[0]] }]]);
  const tag = tagOf({ id: reference.name, version: reference.version });
  const sha = 'a'.repeat(40);
  const env = { PACKAGE: reference.name, GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: tag, GITHUB_SHA: sha,
    GITHUB_REF: 'refs/tags/' + tag, GITHUB_RUN_ID: '1', GITHUB_RUN_ATTEMPT: '1', GITHUB_EVENT_NAME: 'push',
    GITHUB_ACTOR: 'csd113', GITHUB_ACTOR_ID: '1637164', GITHUB_REPOSITORY_ID: '1509511041',
    GITHUB_TRIGGERING_ACTOR: 'csd113', GITHUB_REF_PROTECTED: 'true',
    GITHUB_REPOSITORY: 'csd113/RustHost-Plugins' };
  const plan = e => bind(e, release(e, present), sha);
  assert.deepEqual(plan(env).targets, [reference.checks[0]]);
  for (const fields of [{ GITHUB_REF_NAME: tag + '0' }, { PACKAGE: 'rusthost-not-a-member' }, { GITHUB_SHA: 'b'.repeat(40) },
    { GITHUB_REF_PROTECTED: 'false' }, { GITHUB_EVENT_NAME: 'pull_request' }, { GITHUB_TRIGGERING_ACTOR: 'other' },
    { GITHUB_REF: 'refs/tags/other' }, { GITHUB_REPOSITORY: 'other/repo' },
    { GITHUB_RUN_ATTEMPT: '2' }, { GITHUB_ACTOR_ID: '1' }, { GITHUB_REPOSITORY_ID: '1' }]) {
    assert.throws(() => plan({ ...env, ...fields }));
  }
  const retry = plan({ ...env, GITHUB_REF_TYPE: 'branch', GITHUB_REF_NAME: 'test',
    GITHUB_REF: 'refs/heads/test', GITHUB_RUN_ATTEMPT: '2', GITHUB_EVENT_NAME: 'workflow_dispatch' });
  assert.equal(retry.ref, 'refs/heads/test');
});

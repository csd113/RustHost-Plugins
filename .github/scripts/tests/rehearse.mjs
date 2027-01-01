// Exercise the real packaging tools with a local substitute for the GitHub API.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import {
  appendFileSync, copyFileSync, linkSync, mkdirSync, readFileSync,
  renameSync, unlinkSync, writeFileSync,
} from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fingerprint, invoke, reader, sha256, temporary, text, toolDigests } from '../release/files.mjs';
import { publish } from '../release/github.mjs';
import { assemble, compareBytes, licensed, native, verify } from '../release/packages.mjs';
import { program, publisher, releaseNotes, source, tagOf } from '../release/plan.mjs';

const root = process.cwd();
const tools = resolve(process.env.RELEASE_TOOLS);
const read = reader(tools);
const target = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (.+)$/m)[1];
// A synthetic package, independent of whichever plugin implementation is present.
const version = '0.1.0';
const license = text('LICENSE').replaceAll('\r\n', '\n').trimEnd();
const manifest = id => `format = 1
id = "${id}"
name = "Release rehearsal"
version = "${version}"
description = "Synthetic release tooling fixture"
license = "MIT"
homepage = "https://github.com/csd113/RustHost-Plugins"
issues = "https://github.com/csd113/RustHost-Plugins/issues"
settings = "schemas/settings.json"

[compatibility]
protocol = [1]

[process]
executable = "bin/${id}"
lifecycle = "persistent"

[limits]
worker_threads = { default = 1, min = 1, max = 2 }

[[operations]]
id = "${id}.fixture"
summary = "Synthetic service"
permission = "Run the synthetic service"
since = "${version}"
kind = "service"
callers = ["operator"]
status = "schemas/status.json"
`;
const schema = { type: 'object', additionalProperties: false, properties: {
  value: { type: 'integer', minimum: 1, maximum: 2, default: 1, title: 'Fixture', 'x-apply': 'restart' } } };
const statusSchema = { type: 'object', additionalProperties: false, properties: {
  phase: { type: 'string', enum: ['ready'], title: 'Phase' } } };
const fixtureLock = text(join(root, 'Cargo.lock'));
const inputs = ['.github/scripts/targets.json'];

function prepare(id) {
  const plan = { id, version, targets: [target], notes: 'Synthetic native release.',
    ref: 'refs/tags/' + tagOf({ id, version }), commit: 'a'.repeat(40), run: '123', attempt: '1' };
  const sdk = read('toml', fixtureLock).package.find(p => p.name === 'rusthost-package');
  const revision = sdk.source.split('#')[1];
  const hash = sha256(license).slice(0, 12);
  const files = {
    'Cargo.lock': fixtureLock,
    'catalogue.toml': `[notes]\n"${id} ${version}" = "${plan.notes}"\n`,
    'plugin.toml': manifest(id), 'README.md': 'Synthetic release tooling fixture.\n',
    'LICENSE': license + '\n', 'schemas/settings.json': JSON.stringify(schema),
    'schemas/status.json': JSON.stringify(statusSchema),
    'licenses/THIRD-PARTY.txt': `Synthetic dependency notice\n\n${sdk.name} | ${sdk.version} | ${revision} | MIT | ${hash}\n\n==== ${hash} ====\n\n${license}\n`,
  };
  for (const [file, contents] of Object.entries(files)) {
    mkdirSync(dirname(join(id, file)), { recursive: true });
    writeFileSync(join(id, file), contents);
  }
  const binary = resolve('target/release', program(id, target));
  copyFileSync(join(tools, 'release-check'), binary);
  linkSync(binary, binary + '.cargo-output');
  const events = [
    { reason: 'compiler-artifact', package_id: sdk.source.split('#')[0] + '#' + sdk.name + '@' + sdk.version },
    { reason: 'compiler-artifact', package_id: 'path+file://fixture', manifest_path: resolve(id, 'Cargo.toml'),
      target: { kind: ['bin'], name: id }, executable: binary, profile: { test: false, debug_assertions: false, debuginfo: 0 } },
    { reason: 'build-finished', success: true },
  ];
  writeFileSync('build.jsonl', events.map(e => JSON.stringify(e)).join('\n'));
  const input = id + '-input';
  mkdirSync(input);
  native(plan, target, 'build.jsonl', join(input, 'native-123-1-' + target));
  const receipt = assemble(plan, tools, input, id + '-build');
  verify(plan, tools, id + '-build', receipt);
  return { plan, receipt };
}

function packageFailures({ plan, receipt }) {
  const build = plan.id + '-build';
  const file = join(build, receipt.records[0].file);
  const manifestPath = join(plan.id, 'plugin.toml');
  writeFileSync(manifestPath, manifest(plan.id).replace('protocol = [1]', 'protocol = []'));
  assert.throws(() => source(plan, read), /protocol/);
  writeFileSync(manifestPath, manifest(plan.id));
  assert.throws(() => source({ ...plan, notes: 'Swapped after preparation' }, read), /notes changed/);
  assert.throws(() => toolDigests(tools, ['0'.repeat(64), '1'.repeat(64)]), /digest mismatch/);
  const schema = join(plan.id, 'schemas/settings.json');
  renameSync(schema, 'withheld.json');
  assert.throws(() => source(plan, read), /unexpected/);
  renameSync('withheld.json', schema);
  const sidecar = join(plan.id, 'licenses/program.trim-paths.json');
  writeFileSync(sidecar, '{}');
  assert.throws(() => source(plan, read), /unexpected/);
  unlinkSync(sidecar);
  assert.throws(() => compareBytes({ ...plan, commit: 'b'.repeat(40) }, build, receipt), /Wrong release/);
  assert.throws(() => compareBytes({ ...plan, run: '124' }, build, receipt), /Wrong release/);
  const swapped = structuredClone(receipt);
  swapped.records[0].target = 'wrong-target';
  assert.throws(() => compareBytes(plan, build, swapped), /Wrong artifact/);
  const changed = structuredClone(receipt);
  changed.records[0].digest = '0'.repeat(64);
  assert.throws(() => verify(plan, tools, build, changed), /digest/);
  renameSync(file, 'missing.rhp');
  assert.throws(() => compareBytes(plan, build, receipt), /unexpected/);
  renameSync('missing.rhp', file);
  writeFileSync(join(build, 'extra.rhp'), 'extra');
  assert.throws(() => compareBytes(plan, build, receipt), /unexpected/);
  unlinkSync(join(build, 'extra.rhp'));
  const wrong = target.startsWith('aarch64') ? 'x86_64-unknown-linux-gnu' : 'aarch64-apple-darwin';
  assert.throws(() => invoke(tools, 'rusthost-pack', ['plugin', '--manifest', join(plan.id, 'plugin.toml'),
    '--target', wrong, '--out', 'wrong-target', '--binary', join('target/release', program(plan.id, target))]), /rejected/);
  assert.throws(() => licensed(text(join(plan.id, 'licenses/THIRD-PARTY.txt')), read('toml', text(join(plan.id, 'Cargo.lock'))),
    ['unknown@1']), /Missing notice/);
  // SQLite embeds these fallback directories on Unix. Even when Node uses
  // /tmp, names of files inside it must still fail the release scan.
  const savedTemp = process.env.TMPDIR;
  try {
    process.env.TMPDIR = '/tmp';
    writeFileSync('path-leak', '/var/tmp\0/usr/tmp\0/tmp\0');
    fingerprint('path-leak', true);
    for (const encoding of ['utf8', 'utf16le']) {
      writeFileSync('path-leak', Buffer.from('/tmp/build/program.rs', encoding));
      assert.throws(() => fingerprint('path-leak', true), /Private/);
    }
  } finally {
    if (savedTemp === undefined) delete process.env.TMPDIR;
    else process.env.TMPDIR = savedTemp;
  }
  // Catch private material and paths split across scan blocks.
  writeFileSync('path-leak', '-----BEGIN PRIVATE KEY-----');
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  writeFileSync('path-leak', Buffer.concat([Buffer.alloc((1 << 20) - 3), Buffer.from('/home/worker/package.rs')]));
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  writeFileSync('path-leak', Buffer.from('/Users/private/package.rs', 'utf16le'));
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  writeFileSync('path-leak', Buffer.from('C:\\windows\\temp\\build.pdb', 'utf16le'));
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  // Archive comments and extra fields can carry paths outside the members.
  // Even a matching transport hash must not let them reach the release.
  const archive = join(build, receipt.records[0].file);
  const clean = readFileSync(archive);
  const comment = Buffer.from('/home/worker/package.rs');
  const annotated = Buffer.concat([clean, comment]);
  assert.equal(clean.readUInt32LE(clean.length - 22), 0x06054b50);
  annotated.writeUInt16LE(comment.length, clean.length - 2);
  writeFileSync(archive, annotated);
  const leaked = structuredClone(receipt);
  Object.assign(leaked.records[0], fingerprint(archive));
  assert.throws(() => compareBytes(plan, build, leaked), /Private/);
  writeFileSync(archive, clean);
  appendFileSync(archive, 'changed');
  assert.throws(() => compareBytes(plan, build, receipt), /changed/);
  assert.throws(() => read('package', archive, 'damaged'), /rejected/);
  writeFileSync(archive, clean);
}

function simulate({ plan, receipt }, releases, failure = '') {
  const tag = tagOf(plan);
  const id = releases.size + 1;
  const author = { id: 41898282, login: 'github-actions[bot]' };
  const draft = { id, author, draft: true, tag_name: tag, assets: [], name: plan.id + ' ' + plan.version,
    body: releaseNotes(plan), prerelease: false };
  const bytes = new Map();
  const object = { type: 'commit', sha: plan.commit };
  const result = { head_sha: plan.commit, status: 'completed', conclusion: 'success', run_attempt: 1 };
  const owner = { login: 'csd113', id: 1637164 };
  const review = name => ({ state: 'approved', user: owner, environments: [{ name, id: name === 'release' ? 1 : 2 }] });
  const reviews = [review('release-signing')];
  let publishedDraft = false;
  const api = {
    releases() {
      const all = [...releases.values()].map(r => r.release);
      if (failure === 'stale') all.push({ tag_name: 'rusthost-missing-v0.1.0', prerelease: false });
      return all;
    },
    get(endpoint) {
      if (endpoint === 'releases/latest') return [...releases.values()].at(-1).release;
      if (endpoint === 'git/ref/heads/main') return { ref: 'refs/heads/main', object };
      if (endpoint === 'git/ref/tags/' + tag) return { ref: plan.ref,
        object: failure === 'tag' ? { ...object, sha: 'b'.repeat(40) } : object };
      if (endpoint === `actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=${plan.commit}&per_page=2`) {
        return { total_count: 1, workflow_runs: [{ ...result, id: 7, path: '.github/workflows/ci.yml', event: 'push',
          head_branch: 'main' }] };
      }
      if (endpoint === 'actions/runs/7/attempts/1/jobs?per_page=100') {
        return { total_count: 1, jobs: [{ ...result, run_id: 7, name: failure === 'ci' ? 'Manual CI result' : 'CI required' }] };
      }
      if (endpoint === `actions/runs/${plan.run}/approvals`) return [...reviews].reverse();
      if (endpoint.startsWith('releases/tags/')) return releases.get(endpoint.split('/').at(-1)).release;
      assert.equal(endpoint, 'releases/' + id);
      return draft;
    },
    draft(_, files) {
      assert.deepEqual(files.map(f => basename(f)), [receipt.records[0].file, 'catalogue.json']);
      for (const path of files) {
        const name = basename(path);
        const data = readFileSync(path);
        const number = id * 10 + bytes.size;
        bytes.set(number, data);
        draft.assets.push({ id: number, name, size: data.length, state: 'uploaded', uploader: author,
          digest: 'sha256:' + sha256(data),
          browser_download_url: `${publisher.homepage}/releases/download/${tag}/${name}` });
      }
      if (failure === 'extra') draft.assets.push({});
      if (failure === 'notes') draft.body = 'Replaced';
      if (failure === 'digest') delete draft.assets[0].digest;
      if (failure === 'owner') draft.author = owner;
      if (failure === 'uploader') draft.assets[0].uploader = owner;
      return id;
    },
    asset(number) {
      if (failure === 'bytes' || (failure === 'interrupted' && publishedDraft)) return Buffer.from('changed');
      if (failure === 'race' && number === draft.assets[1]?.id) draft.assets[0].id += 100;
      return bytes.get(number) ?? [...releases.values()].find(r => r.bytes.has(number)).bytes.get(number);
    },
    publish(number, latest) {
      assert.equal(number, id);
      assert.equal(latest, true);
      publishedDraft = true;
      draft.draft = false;
      draft.immutable = failure !== 'mutable';
      draft.published_at = '2026-12-25T00:00:00Z';
      releases.set(tag, { release: draft, bytes });
    },
    attest(release, path) {
      assert.ok(releases.has(release));
      assert.ok(readFileSync(path).length);
      if (failure === 'attestation') throw new Error('No attestation');
    },
  };
  if (failure === 'review') reviews.pop();
  if (failure === 'environment') reviews[0] = review('release');
  if (failure === 'rejected') reviews[0].state = 'rejected';
  if (failure === 'actor') reviews[0].user = { ...owner, id: 1 };
  if (failure === 'extra-review') reviews.push(review('release-signing'));
  const run = () => publish(api, plan, plan.id + '-build', receipt, tools);
  if (failure) {
    assert.throws(run, /deployment|CI required|moved|Wrong release|Downloaded bytes|Draft changed|changed release asset|attestation|Retained asset|Stale catalogue/);
    assert.equal(publishedDraft, ['interrupted', 'mutable', 'attestation'].includes(failure));
    return;
  }
  assert.match(run(), /attestations for 2 assets/);
  assert.equal(publishedDraft, true);
  assert.throws(run, /existing draft/);
  const data = JSON.parse(bytes.get(draft.assets[1].id));
  assert.equal(data.serial, releases.size);
  assert.deepEqual(data.plugins.map(p => p.id), [...releases.values()].map(r => r.release.name.split(' ')[0]));
  assert.equal(data.plugins.at(-1).releases[0].artifacts[0].sha256, receipt.records[0].sha256);
}

temporary(stage => {
  process.chdir(stage);
  try {
    mkdirSync('target/release', { recursive: true });
    for (const file of inputs) {
      mkdirSync(dirname(join(stage, file)), { recursive: true });
      copyFileSync(join(root, file), file);
    }
    const first = prepare('rusthost-fixture-one');
    packageFailures(first);
    const releases = new Map();
    for (const failure of ['review', 'environment', 'extra-review', 'rejected', 'actor', 'tag', 'ci', 'extra',
      'bytes', 'race', 'notes', 'digest', 'owner', 'uploader', 'interrupted', 'mutable', 'attestation']) {
      simulate(first, new Map(), failure);
    }
    simulate(first, releases);
    const second = prepare('rusthost-fixture-two');
    const altered = structuredClone(releases);
    altered.values().next().value.release.assets[0].digest = 'sha256:' + '0'.repeat(64);
    simulate(second, altered, 'retained');
    simulate(second, releases, 'stale');
    simulate(second, releases);
    console.log('Verified offline release and catalogue rehearsal, retained releases and failure paths.');
  } finally {
    process.chdir(root);
  }
});

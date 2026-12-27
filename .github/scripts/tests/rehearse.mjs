// Called only by tests/signatures.rs. No real publisher, tag, branch, release
// or network. Use a native executable as inert packaging input.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import {
  appendFileSync, copyFileSync, mkdirSync, readFileSync, readdirSync,
  renameSync, unlinkSync, writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { advance, catalogue, committed, expectedAssets } from '../release/catalogue.mjs';
import { fingerprint, indexFiles, invoke, publicKey, reader, sha256, temporary, text } from '../release/files.mjs';
import { approved, publish, published } from '../release/github.mjs';
import { assemble, compareBytes, licensed, native, verify } from '../release/packages.mjs';
import { program, publisher, source, tagOf } from '../release/plan.mjs';
import { sign, unchanged, withSigner } from '../release/sign.mjs';

const root = process.cwd();
const tools = resolve(process.env.RELEASE_TOOLS);
const read = reader(tools);
const [pub, secret, other] = process.argv.slice(2);
const credentials = { key: text(secret, 4096), password: 'synthetic rehearsal' };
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
const inputs = ['Cargo.lock', '.github/scripts/targets.json'];

function prepare(id) {
  const plan = { id, version, targets: [target], key: fingerprint(publicKey).sha256,
    ref: 'refs/tags/' + tagOf({ id, version }), commit: 'a'.repeat(40), run: '123', attempt: '1',
    serial: committed(tools, fingerprint(publicKey).sha256).serial };
  const sdk = read('toml', text('Cargo.lock')).package.find(p => p.name === 'rusthost-package');
  const revision = sdk.source.split('#')[1];
  const hash = sha256(license).slice(0, 12);
  const files = {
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
  const events = [
    { reason: 'compiler-artifact', package_id: sdk.source.split('#')[0] + '#' + sdk.name + '@' + sdk.version },
    { reason: 'compiler-artifact', package_id: 'path+file://fixture', manifest_path: resolve(id, 'Cargo.toml'),
      target: { kind: ['bin'], name: id }, executable: binary, profile: { test: false } },
    { reason: 'build-finished', success: true },
  ];
  writeFileSync('build.jsonl', events.map(e => JSON.stringify(e)).join('\n'));
  const input = id + '-input';
  mkdirSync(input);
  native(plan, target, 'build.jsonl', join(input, 'native-123-1-' + target));
  const unsigned = assemble(plan, tools, input, id + '-build');
  verify(plan, tools, id + '-build', unsigned, false);
  const signed = sign(plan, tools, id + '-build', id + '-signed', unsigned, credentials);
  unchanged(unsigned, signed);
  verify(plan, tools, id + '-signed', signed, true);
  return { plan, unsigned, signed };
}

function packageFailures({ plan, unsigned, signed }) {
  const build = plan.id + '-build';
  const file = join(plan.id + '-signed', signed.records[0].file);
  const schema = join(plan.id, 'schemas/settings.json');
  renameSync(schema, 'withheld.json');
  assert.throws(() => source(plan, read), /unexpected/);
  renameSync('withheld.json', schema);
  const sidecar = join(plan.id, 'licenses/program.trim-paths.json');
  writeFileSync(sidecar, '{}');
  assert.throws(() => source(plan, read), /unexpected/);
  unlinkSync(sidecar);
  assert.throws(() => read('signed', file, 'wrong-key', other), /rejected/);
  assert.throws(() => read('unsigned', file, 'already-signed'), /rejected/);
  assert.throws(() => withSigner(tools, { ...credentials, password: '' }, assert.fail), /Missing/);
  assert.throws(() => withSigner(tools, { ...credentials, key: text(pub) }, assert.fail), /encrypted/);
  assert.throws(() => sign(plan, tools, build, 'wrong-password', unsigned,
    { ...credentials, password: 'invalid' }), /rejected/);
  assert.throws(() => compareBytes({ ...plan, commit: 'b'.repeat(40) }, build, unsigned), /Wrong release/);
  const initial = committed(tools, plan.key);
  assert.throws(() => expectedAssets({ ...plan, attempt: '2' }, initial, signed), /Wrong release/);
  const swapped = structuredClone(signed);
  swapped.records[0].target = 'wrong-target';
  assert.throws(() => expectedAssets(plan, initial, swapped), /Wrong artifact/);
  const changed = structuredClone(signed);
  changed.records[0].digest = '0'.repeat(64);
  assert.throws(() => unchanged(unsigned, changed), /differs/);
  assert.throws(() => verify(plan, tools, plan.id + '-signed', changed, true), /digest/);
  renameSync(file, 'missing.rhp');
  assert.throws(() => compareBytes(plan, plan.id + '-signed', signed), /unexpected/);
  renameSync('missing.rhp', file);
  writeFileSync(join(build, 'extra.rhp'), 'extra');
  assert.throws(() => compareBytes(plan, build, unsigned), /unexpected/);
  unlinkSync(join(build, 'extra.rhp'));
  const wrong = target.startsWith('aarch64') ? 'x86_64-unknown-linux-gnu' : 'aarch64-apple-darwin';
  assert.throws(() => invoke(tools, 'rusthost-pack', ['plugin', '--manifest', join(plan.id, 'plugin.toml'),
    '--target', wrong, '--out', 'wrong-target', '--binary', join('target/release', program(plan.id, target))]), /rejected/);
  assert.throws(() => licensed(text(join(plan.id, 'licenses/THIRD-PARTY.txt')), read('toml', text('Cargo.lock')),
    ['unknown@1']), /Missing notice/);
  // Both a custom key comment and a path split across scan blocks must be caught.
  assert.throws(() => fingerprint(secret, true), /Private/);
  writeFileSync('path-leak', Buffer.concat([Buffer.alloc((1 << 20) - 3), Buffer.from('/home/worker/package.rs')]));
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  writeFileSync('path-leak', Buffer.from('/Users/private/package.rs', 'utf16le'));
  assert.throws(() => fingerprint('path-leak', true), /Private/);
  // Archive comments and extra fields can carry paths outside the members.
  // Even a matching transport hash must not let them reach the signer.
  const archive = join(build, unsigned.records[0].file);
  const clean = readFileSync(archive);
  const comment = Buffer.from('/home/worker/package.rs');
  const annotated = Buffer.concat([clean, comment]);
  assert.equal(clean.readUInt32LE(clean.length - 22), 0x06054b50);
  annotated.writeUInt16LE(comment.length, clean.length - 2);
  writeFileSync(archive, annotated);
  const leaked = structuredClone(unsigned);
  Object.assign(leaked.records[0], fingerprint(archive));
  assert.throws(() => compareBytes(plan, build, leaked), /Private/);
  writeFileSync(archive, clean);
  appendFileSync(archive, 'changed');
  assert.throws(() => compareBytes(plan, build, unsigned), /changed/);
  assert.throws(() => read('unsigned', archive, 'damaged'), /rejected/);
}

function simulate({ plan, signed }, releases, failure = '') {
  const tag = tagOf(plan);
  const file = signed.records[0].file;
  const bytes = readFileSync(join(plan.id + '-signed', file));
  const id = releases.size + 1;
  const asset = { id, name: file, size: bytes.length, state: 'uploaded',
    browser_download_url: `${publisher.homepage}/releases/download/${tag}/${file}` };
  const draft = { id, draft: true, tag_name: tag, assets: [asset] };
  const object = { type: 'commit', sha: plan.commit };
  let publishedDraft = false;
  const api = {
    get(endpoint) {
      if (endpoint === 'git/ref/heads/main') return { object };
      if (endpoint === 'git/ref/tags/' + tag) return { ref: plan.ref, object };
      if (endpoint.endsWith('/approvals')) return failure === 'review' ? [] :
        ['release-signing', 'release', 'release-signing'].map(name =>
          ({ state: 'approved', user: { login: 'csd113' }, environments: [{ name }] }));
      if (endpoint.startsWith('releases/tags/')) return releases.get(endpoint.split('/').at(-1)).release;
      assert.equal(endpoint, 'releases/' + id);
      return draft;
    },
    draft(_, files) {
      assert.deepEqual(files, [join(plan.id + '-signed', file)]);
      if (failure === 'extra') draft.assets.push({ ...asset, name: 'other' });
      return id;
    },
    asset(number) {
      if (failure === 'bytes') return Buffer.alloc(bytes.length);
      if (failure === 'race') draft.assets[0].id++;
      return number === id ? bytes : [...releases.values()].find(r => r.release.id === number).bytes;
    },
    publish(number) {
      assert.equal(number, id);
      publishedDraft = true;
      draft.draft = false;
      draft.published_at = '2026-12-25T00:00:00Z';
      releases.set(tag, { release: draft, bytes });
    },
  };
  const run = () => publish(api, plan, plan.id + '-signed', signed);
  if (failure) {
    assert.throws(run);
    assert.equal(publishedDraft, false);
    return;
  }
  approved(api, plan, 'sign');
  run();
  assert.equal(publishedDraft, true);
  approved(api, plan, 'catalogue');
  const previous = committed(tools, plan.key);
  const dir = plan.id + '-published';
  published(api, dir, expectedAssets(plan, previous, signed));
  const result = plan.id + '-result';
  catalogue(plan, tools, dir, result, signed, credentials);
  for (const name of indexFiles) copyFileSync(join(result, name), join('catalogue', name));
  const next = committed(tools, plan.key);
  advance(previous, next);
  assert.equal(next.rows.size, releases.size);
  assert.throws(() => expectedAssets(plan, next, signed), /cannot be replaced/);
}

temporary(stage => {
  process.chdir(stage);
  try {
    mkdirSync('catalogue');
    mkdirSync('target/release', { recursive: true });
    mkdirSync('private', { mode: 0o700 });
    process.env.TMPDIR = resolve('private');
    copyFileSync(pub, publicKey);
    for (const file of inputs) {
      mkdirSync(dirname(file), { recursive: true });
      copyFileSync(join(root, file), file);
    }
    const first = prepare('rusthost-fixture-one');
    packageFailures(first);
    const releases = new Map();
    for (const failure of ['review', 'extra', 'bytes', 'race']) simulate(first, releases, failure);
    simulate(first, releases);
    simulate(prepare('rusthost-fixture-two'), releases);
    appendFileSync('catalogue/catalogue.json', ' ');
    assert.throws(() => committed(tools, first.plan.key), /rejected/);
    unlinkSync('catalogue/catalogue.json.minisig');
    assert.throws(() => committed(tools, first.plan.key), /unexpected/);
    assert.deepEqual(readdirSync('private'), []);
    console.log('Verified offline release and catalogue rehearsal, retained releases and failure paths.');
  } finally {
    process.chdir(root);
  }
});

import { execFileSync } from 'node:child_process';
import { appendFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, requireThat, runners, version } from '../metadata.mjs';
import { advance, catalogue, committed, expectedAssets } from './catalogue.mjs';
import { indexFiles, reader, same, sha256, temporary, toolDigests } from './files.mjs';
import { approved, github, publish, published } from './github.mjs';
import { assemble, native, nativeDir, verify } from './packages.mjs';
import { bind, checkedNotes, checkSources, makePlan, tagOf } from './plan.mjs';
import { sign, unchanged } from './sign.mjs';

const env = process.env;
// Clear inherited step secrets before starting even the first Git process.
const credentials = { key: env.MINISIGN_KEY, password: env.MINISIGN_PASSWORD };
const token = env.GH_TOKEN;
delete env.MINISIGN_KEY;
delete env.MINISIGN_PASSWORD;
delete env.GH_TOKEN;
const output = (name, value) => console.log(`${name}=${JSON.stringify(value)}`);
const git = (...args) => execFileSync('git', args, { maxBuffer: 8 << 20 });
const data = name => JSON.parse(env[name]);
const path = name => join(env.RUNNER_TEMP, name);

// The plan travels separately from the assets, as a job output. Check its
// binding again on each fresh runner before using any path derived from it.
function boundPlan() {
  const plan = data('PLAN');
  const mapping = runners();
  requireThat(typeof plan.id === 'string' && pluginId.test(plan.id) &&
    typeof plan.version === 'string' && version.test(plan.version) && Array.isArray(plan.targets) &&
    plan.targets.length > 0 && plan.targets.length === new Set(plan.targets).size &&
    plan.targets.every(t => typeof t === 'string' && Object.hasOwn(mapping, t)), 'Invalid plan');
  const pkg = { name: plan.id, version: plan.version, releases: plan.targets };
  const expected = bind(env, pkg, git('rev-parse', 'HEAD').toString().trim());
  expected.notes = checkedNotes(plan.notes);
  if (expected.key) {
    requireThat(Number.isSafeInteger(plan.serial) && plan.serial >= 0, 'Invalid baseline serial');
    expected.serial = plan.serial;
  }
  same(plan, expected, 'Release context changed');
  return plan;
}

function checkCatalogue(tools) {
  const current = committed(tools, env.OFFICIAL_KEY_SHA256);
  const ref = env.CI_BASE;
  if (!ref) return;
  requireThat(/^[a-f0-9]{40}$/.test(ref), 'Invalid comparison commit');
  const files = git('ls-tree', '-rz', '--name-only', ref, '--', 'catalogue/').toString().split('\0').filter(Boolean);
  if (!files.length) {
    if (current.serial) advance({ serial: 0, rows: new Map() }, current);
    return;
  }
  const changes = git('diff', '--name-only', ref, 'HEAD', '--', 'catalogue/');
  if (!changes.length) return;
  temporary(dir => {
    for (const name of ['official.pub', ...indexFiles]) {
      if (files.includes(`catalogue/${name}`)) {
        writeFileSync(join(dir, name), git('show', `${ref}:catalogue/${name}`), { flag: 'wx' });
      }
    }
    advance(committed(tools, env.OFFICIAL_KEY_SHA256, dir), current);
  });
}

function summary(plan, receipt) {
  const rows = [`${plan.commit}  run ${plan.run} attempt ${plan.attempt}`, plan.notes,
    ...receipt.records.flatMap(r => [r.file, `binary ${r.binary.size} bytes  SHA-256 ${r.binary.sha256}`,
      `package digest ${r.digest}`, `archive ${r.size} bytes  SHA-256 ${r.sha256}`])];
  appendFileSync(env.GITHUB_STEP_SUMMARY, rows.map(row => '    ' + row).join('\n') + '\n');
}

function run(command) {
  if (command === 'plan') {
    const tools = env.RELEASE_TOOLS;
    const { plan, matrix } = makePlan(env, reader(tools));
    if (plan.key) {
      const previous = committed(tools, plan.key);
      requireThat(![...previous.rows.values()].some(row => tagOf(row) === tagOf(plan)),
        'This plugin version is already published');
      plan.serial = previous.serial;
    }
    output('plan', plan);
    output('matrix', matrix);
    console.log(`single=${plan.targets.length === 1 ? nativeDir(plan, plan.targets[0]) : ''}`);
    console.log(`package=${plan.id}`);
    console.log(`version=${plan.version}`);
    return;
  }
  if (command === 'tools') return output('digests', toolDigests(env.RELEASE_TOOLS));
  if (command === 'ci') {
    checkSources(reader(env.RELEASE_TOOLS));
    return checkCatalogue(env.RELEASE_TOOLS);
  }

  const plan = boundPlan();
  if (command === 'native') return native(plan, env.TARGET, path('build.jsonl'), path('native'));
  if (command === 'approve-sign') return approved(github(token), plan, 'sign');

  const tools = path('tools');
  const expected = data('TOOL_DIGESTS');
  requireThat(Array.isArray(expected), 'Missing pinned tool digests');
  toolDigests(tools, expected);
  if (command === 'build') {
    const result = assemble(plan, tools, path('inputs'), path('unsigned'));
    summary(plan, result);
    return output('unsigned', result);
  }
  if (command === 'check') {
    return verify(plan, tools, path('unsigned'), data('UNSIGNED'), false);
  }
  requireThat(plan.key, 'Branch runs stop after checking unsigned packages');
  if (command === 'sign') {
    return output('signed', sign(plan, tools, path('unsigned'), path('signed'), data('UNSIGNED'), credentials));
  }

  const signed = data('SIGNED');
  if (command === 'verify') {
    unchanged(data('UNSIGNED'), signed);
    verify(plan, tools, path('signed'), signed, true);
    summary(plan, signed);
    return output('verified', signed);
  }
  if (command === 'publish') {
    const { publication, review } = publish(github(token), plan, path('signed'), signed, tools);
    appendFileSync(env.GITHUB_STEP_SUMMARY, `### Verified assets for catalogue serial ${plan.serial + 1}\n\n` +
      review.map(line => '    ' + line).join('\n') + '\n');
    return output('publication', { ...publication, readback: sha256(JSON.stringify(review)) });
  }
  if (command === 'readback') {
    const api = github(token);
    approved(api, plan, 'catalogue');
    const previous = committed(tools, plan.key);
    same(previous.serial, plan.serial, 'Stale catalogue');
    const { readback, ...publication } = data('PUBLICATION');
    const review = published(api, path('published'), expectedAssets(plan, previous, signed), plan, publication);
    return same(sha256(JSON.stringify(review)), readback, 'Published assets changed after review');
  }
  if (command === 'catalogue') {
    return catalogue(plan, tools, path('published'), path('catalogue'), signed, credentials);
  }
  throw new Error('Unknown command');
}

try {
  run(process.argv[2]);
} catch (error) {
  // Parser and subprocess diagnostics can include file names or contents.
  const safe = error.constructor === Error && !error.code && !error.signal;
  console.error(safe ? error.message : 'Release input or tool failed validation');
  process.exitCode = 1;
}

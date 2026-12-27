import { execFileSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, requireThat, runners, version } from '../metadata.mjs';
import { reader, same, toolDigests } from './files.mjs';
import { github, publish } from './github.mjs';
import { assemble, native, nativeDir, verify } from './packages.mjs';
import { bind, checkedNotes, checkSources, makePlan, tagOf } from './plan.mjs';

const env = process.env;
const token = env.GH_TOKEN;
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
  same(plan, expected, 'Release context changed');
  return plan;
}

function summary(plan, receipt) {
  const rows = [`${tagOf(plan)} at ${plan.commit}  run ${plan.run} attempt ${plan.attempt}`, plan.notes,
    ...receipt.records.flatMap(r => [r.file, `binary ${r.binary.size} bytes  SHA-256 ${r.binary.sha256}`,
      `package digest ${r.digest}`, `archive ${r.size} bytes  SHA-256 ${r.sha256}`])];
  appendFileSync(env.GITHUB_STEP_SUMMARY, rows.map(row => '    ' + row).join('\n') + '\n');
}

function run(command) {
  if (command === 'plan') {
    const tools = env.RELEASE_TOOLS;
    const { plan, matrix } = makePlan(env, reader(tools));
    output('plan', plan);
    output('matrix', matrix);
    console.log(`single=${plan.targets.length === 1 ? nativeDir(plan, plan.targets[0]) : ''}`);
    console.log(`package=${plan.id}`);
    console.log(`version=${plan.version}`);
    return;
  }
  if (command === 'tools') return output('digests', toolDigests(env.RELEASE_TOOLS));
  if (command === 'ci') return checkSources(reader(env.RELEASE_TOOLS));

  const plan = boundPlan();
  if (command === 'native') return native(plan, env.TARGET, path('build.jsonl'), path('native'));

  const tools = path('tools');
  const expected = data('TOOL_DIGESTS');
  requireThat(Array.isArray(expected), 'Missing pinned tool digests');
  toolDigests(tools, expected);
  if (command === 'build') {
    const result = assemble(plan, tools, path('inputs'), path('packages'));
    summary(plan, result);
    return output('receipt', result);
  }
  const receipt = data('RECEIPT');
  const dir = path('packages');
  if (command === 'check') return verify(plan, tools, dir, receipt);
  if (command === 'publish') {
    requireThat(env.GITHUB_REF_TYPE === 'tag', 'Branch runs cannot publish');
    const result = publish(github(token), plan, dir, receipt, tools);
    appendFileSync(env.GITHUB_STEP_SUMMARY, result + '\n');
    return;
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

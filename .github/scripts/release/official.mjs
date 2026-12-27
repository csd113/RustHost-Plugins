// Owner-side entry point. Use the existing gh login so the catalogue PR
// triggers normal CI without putting an owner credential in Actions.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { plugins, repository, requireThat, runners } from '../metadata.mjs';
import { checkUpdate, committed } from './catalogue.mjs';
import { exact, indexFiles, publicKey, reader, same, temporary } from './files.mjs';
import { approved, requiredCI } from './github.mjs';
import { notesFor, publisher, select, tagOf } from './plan.mjs';

const exec = (bin, args, options = {}) => execFileSync(bin, args, {
  encoding: 'utf8', maxBuffer: 8 << 20, stdio: ['ignore', 'pipe', 'pipe'], ...options,
}).trim();
const gh = (...args) => exec('gh', args, { env: { ...process.env, GH_HOST: 'github.com', GH_REPO: repository } });
const api = (...args) => JSON.parse(gh('api', ...args));
const repo = (path, ...args) => api('repos/' + repository + '/' + path, ...args);
const git = (...args) => exec('git', args);
const main = () => repo('git/ref/heads/main').object.sha;

async function waitFor(read, attempts = 120) {
  for (let i = 0; i < attempts; i++) {
    const result = read();
    if (result) return result;
    await delay(10000);
  }
  throw new Error('Timed out waiting for GitHub. Inspect the existing run or PR before continuing.');
}

// Use the tagged main tree and a private index. Never stage local changes,
// switch branches, or update an existing remote branch.
function propose(plan, baseline, tools, stage) {
  const tag = tagOf(plan);
  const branch = 'catalogue/' + tag;
  const out = join(stage, 'result');
  gh('run', 'download', plan.run, '--name', 'catalogue-' + plan.run + '-1', '--dir', out);
  exact(out, indexFiles);
  writeFileSync(join(out, 'official.pub'), baseline.key, { flag: 'wx' });
  const next = committed(tools, plan.key, out);
  checkUpdate(plan, baseline, next);

  const index = (...args) => exec('git', args, { env: { ...process.env, GIT_INDEX_FILE: join(stage, 'index') } });
  index('read-tree', plan.commit);
  for (const file of indexFiles) {
    const blob = git('hash-object', '-w', '--no-filters', join(out, file));
    index('update-index', '--add', '--cacheinfo', '100644', blob, 'catalogue/' + file);
  }
  const title = 'Add ' + tag + ' to the signed plugin catalogue';
  const head = git('commit-tree', index('write-tree'), '-p', plan.commit, '-m', title);
  same(main(), plan.commit, 'Main moved. Keep the signed result for review.');
  git('push', publisher.homepage + '.git', head + ':refs/heads/' + branch);
  const pr = repo('pulls', '-f', 'base=main', '-f', 'head=' + branch, '-f', 'title=' + title,
    '-f', 'body=Signed catalogue serial ' + next.serial + ' from ' + publisher.homepage + '/actions/runs/' + plan.run);
  console.log(pr.html_url);
  return { number: pr.number, head, files: indexFiles.map(file => readFileSync(join(out, file))) };
}

async function merge({ number, head, files }, commit) {
  requireThat(Number.isSafeInteger(number) && number > 0, 'Invalid PR number');
  await waitFor(() => {
    const pr = JSON.parse(gh('pr', 'view', String(number), '--json',
      'state,baseRefName,baseRefOid,headRefOid,mergeStateStatus,statusCheckRollup'));
    same([pr.state, pr.baseRefName, pr.baseRefOid, pr.headRefOid], ['OPEN', 'main', commit, head], 'PR changed');
    const checks = pr.statusCheckRollup.filter(check => check.name === 'CI required' && check.workflowName === 'CI');
    if (!checks.length || checks.some(check => check.status !== 'COMPLETED') || pr.mergeStateStatus === 'UNKNOWN') return false;
    requireThat(checks.length === 1 && checks[0].conclusion === 'SUCCESS', 'Catalogue CI failed');
    requireThat(pr.mergeStateStatus === 'CLEAN', 'Catalogue PR blocked by GitHub. Left open without override.');
    return true;
  });
  const result = repo('pulls/' + number + '/merge', '-X', 'PUT', '-f', 'sha=' + head, '-f', 'merge_method=merge');
  requireThat(result.merged, 'Catalogue PR did not merge');
  const url = 'https://raw.githubusercontent.com/' + repository + '/HEAD/catalogue/';
  await waitFor(() => indexFiles.every((file, i) => {
    const bytes = execFileSync('curl', ['-q', '-fsS', '--max-time', '20', '--max-filesize', '8388608', url + file],
      { maxBuffer: 8 << 20, stdio: 'pipe' });
    return bytes.equals(files[i]);
  }), 40);
  console.log('Verified both files at ' + url + indexFiles[0] + ' after merge ' + result.sha);
}

async function release(tag, commit) {
  requireThat(/^[a-f0-9]{40}$/.test(commit), 'Supply the exact plugin tag and full main commit SHA');
  const pkg = select({ GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: tag }, plugins(runners()));
  console.log('Preparing ' + tag + ' at ' + commit);
  const owner = api('user');
  same([owner.id, owner.login, git('config', 'user.name')], [1637164, 'csd113', 'csd113'], 'Wrong GitHub or Git identity');
  same(main(), commit, 'Expected current main');
  requireThat(git('config', 'user.email'), 'Missing Git email');
  requiredCI({ get: repo }, { commit });
  git('fetch', publisher.homepage + '.git', 'main');
  same(git('rev-parse', 'FETCH_HEAD'), commit, 'Main moved');
  git('diff', '--quiet', commit, '--', '.github', 'Cargo.lock', 'Cargo.toml', pkg.name);
  const key = repo('actions/variables/OFFICIAL_KEY_SHA256').value;
  requireThat(/^[a-f0-9]{64}$/.test(key), 'Missing official publisher pin');
  const tools = 'target/release';
  exec('cargo', ['build', '--locked', '--release', '-p', 'release-check']);
  const baseline = temporary(dir => {
    const files = git('ls-tree', '--name-only', commit, '--', 'catalogue/').split('\n');
    for (const file of [publicKey, ...indexFiles.map(name => 'catalogue/' + name)]) {
      if (files.includes(file)) writeFileSync(join(dir, basename(file)), execFileSync('git', ['show', commit + ':' + file]));
    }
    return { ...committed(tools, key, dir), key: readFileSync(join(dir, 'official.pub')) };
  });
  const plan = { id: pkg.name, version: pkg.version, targets: pkg.releases, commit, key,
    ref: 'refs/tags/' + tag, attempt: '1' };
  plan.notes = notesFor(plan, reader(tools));
  console.log(tag + ' at ' + commit + ' on ' + plan.targets.join(', '));
  same(main(), commit, 'Main moved before tag creation');
  const existing = repo('git/matching-refs/tags/' + tag).find(item => item.ref === plan.ref);
  if (existing) same(existing.object.sha, commit, 'Existing tag differs');
  else repo('git/refs', '-f', 'ref=' + plan.ref, '-f', 'sha=' + commit);
  const run = await waitFor(() => repo('actions/workflows/release.yml/runs?head_sha=' + commit + '&per_page=100')
    .workflow_runs.find(r => r.head_branch === tag && r.head_sha === commit && r.run_attempt === 1 &&
      r.actor.id === owner.id && r.path === '.github/workflows/release.yml'), 12);
  console.log('Review this release once in ' + run.html_url);
  plan.run = String(run.id);
  await waitFor(() => {
    const status = repo('actions/runs/' + plan.run);
    if (status.status !== 'completed') return false;
    requireThat(status.conclusion === 'success' && status.run_attempt === 1, 'Release workflow did not succeed');
    return true;
  }, 720);
  approved({ get: repo }, plan);
  const pr = temporary(stage => propose(plan, baseline, tools, stage));
  await merge(pr, commit);
}

try {
  await release(...process.argv.slice(2));
} catch (error) {
  console.error(error.code || error.status != null ? 'Release command failed. Check the last reported GitHub operation.' : error.message);
  process.exitCode = 1;
}

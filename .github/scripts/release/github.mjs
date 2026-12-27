// All repository access is confined to this adapter. No release asset URL,
// credential or owner from a catalogue is used as a command or destination.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { repository, requireThat } from '../metadata.mjs';
import { committed, expectedAssets, verifyPublished } from './catalogue.mjs';
import { exact, fingerprint, same, temporary } from './files.mjs';
import { compareBytes } from './packages.mjs';
import { publisher, releaseNotes, tagOf } from './plan.mjs';

const numericId = value => Number.isSafeInteger(value) && value > 0;

export function github(token) {
  requireThat(token, 'Missing GitHub job token');
  const env = {
    PATH: process.env.PATH, HOME: process.env.HOME, GH_TOKEN: token,
    GH_HOST: 'github.com', GH_REPO: repository, GH_PROMPT_DISABLED: '1',
    GH_NO_UPDATE_NOTIFIER: '1', GH_NO_EXTENSION_UPDATE_NOTIFIER: '1',
  };
  function gh(args, maxBuffer = 8 << 20) {
    try {
      return execFileSync('gh', args, { env, maxBuffer, stdio: ['ignore', 'pipe', 'pipe'] });
    } catch {
      throw new Error('GitHub refused the release operation');
    }
  }
  const api = endpoint => ['api', `repos/${repository}/${endpoint}`];
  return {
    get: endpoint => JSON.parse(gh(api(endpoint))),
    asset: (id, size) => gh([...api(`releases/assets/${id}`), '-H', 'Accept: application/octet-stream'], size + 1),
    draft(plan, paths) {
      const tag = tagOf(plan);
      // Include drafts visible to this writer. Never resume an interrupted
      // upload implicitly. Selection and downloads always use exact tags.
      const existing = gh([...api('releases?per_page=100'), '--paginate', '--jq', '.[].tag_name']);
      requireThat(!existing.toString().split('\n').includes(tag), 'Resolve the existing draft or release first');
      gh(['release', 'create', tag, '--draft', '--verify-tag', '--latest=false', '--target', plan.commit,
        '--title', `${plan.id} ${plan.version}`, '--notes', releaseNotes(plan),
        ...(plan.version.includes('-') ? ['--prerelease'] : []), '--', ...paths]);
      return JSON.parse(gh(['release', 'view', tag, '--json', 'databaseId'])).databaseId;
    },
    publish(id) {
      gh([...api(`releases/${id}`), '--method', 'PATCH', '-F', 'draft=false', '-f', 'make_latest=false']);
    },
  };
}

function currentRef(api, plan) {
  const tag = tagOf(plan);
  const ref = api.get(`git/ref/tags/${tag}`);
  same(ref.ref, `refs/tags/${tag}`, 'Missing release tag');
  let object = ref.object;
  if (object.type === 'tag') {
    requireThat(/^[a-f0-9]{40}$/.test(object.sha), 'Invalid annotated tag');
    object = api.get(`git/tags/${object.sha}`).object;
  }
  const main = api.get('git/ref/heads/main');
  requireThat(object.type === 'commit' && object.sha === plan.commit && main.ref === 'refs/heads/main' &&
    main.object.type === 'commit' && main.object.sha === plan.commit, 'Release tag or default branch moved');
}

// A PR result or a manually selected package cannot authorize a tag. Check
// the actual push workflow and its latest attempt on the exact main commit.
function requiredCI(api, plan) {
  const runs = api.get(`actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=${plan.commit}&per_page=2`);
  const [run] = runs.workflow_runs;
  const successful = item => item.head_sha === plan.commit && item.status === 'completed' && item.conclusion === 'success';
  requireThat(runs.total_count === 1 && runs.workflow_runs.length === 1 && numericId(run.id) &&
    numericId(run.run_attempt) && run.path === '.github/workflows/ci.yml' && run.event === 'push' &&
    run.head_branch === 'main' && successful(run), 'Missing successful CI push on the approved commit');
  const result = api.get(`actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`);
  const required = result.jobs.filter(job => job.name === 'CI required');
  requireThat(result.total_count === result.jobs.length && required.length === 1 &&
    required[0].run_id === run.id && required[0].run_attempt === run.run_attempt && successful(required[0]),
    'Missing successful CI required job');
}

// A named environment alone is not proof of protection. Check the recorded
// owner review before the secret-bearing steps and before creating a draft.
export function approved(api, plan, job) {
  const stages = ['sign', 'publish', 'catalogue'];
  requireThat(plan.key && plan.ref === `refs/tags/${tagOf(plan)}` && plan.attempt === '1' &&
    stages.includes(job), 'Not an official first-attempt tag job');
  currentRef(api, plan);
  requiredCI(api, plan);
  const reviews = api.get(`actions/runs/${plan.run}/approvals`);
  // History is run-scoped, with no attempt or job ID and no ordering
  // guarantee. Each sequential job must see exactly one additional review.
  const expected = stages.slice(0, stages.indexOf(job) + 1).map(s => s === 'publish' ? 'release' : 'release-signing');
  const ids = new Map();
  const names = reviews.map(review => {
    requireThat(review.state === 'approved' && review.user.login === 'csd113' && review.user.id === 1637164 &&
      review.environments.length === 1, 'Missing explicit owner approval for this deployment');
    const { id, name } = review.environments[0];
    requireThat(numericId(id) && (!ids.has(name) || ids.get(name) === id), 'Deployment environment changed');
    ids.set(name, id);
    return name;
  });
  same(names.sort(), expected.sort(), 'Missing or ambiguous deployment reviews');
  same(new Set(ids.values()).size, ids.size, 'Ambiguous deployment environments');
}

function assets(release, expected, item, notes, draft) {
  const tag = tagOf(item);
  requireThat(numericId(release.id) && release.draft === draft && release.tag_name === tag &&
    release.name === `${item.id} ${item.version}` && release.body?.replaceAll('\r\n', '\n') === notes &&
    release.prerelease === item.version.includes('-') &&
    (draft || release.published_at) && release.assets.length === expected.size,
    'Wrong release, notes, status or asset count');
  const ids = new Map();
  for (const asset of release.assets) {
    const row = expected.get(asset.name);
    requireThat(row && !ids.has(asset.name) && numericId(asset.id) && asset.state === 'uploaded' &&
      row.size === asset.size && (!asset.digest || asset.digest === `sha256:${row.sha256}`) &&
      (draft || asset.browser_download_url === `${publisher.homepage}/releases/download/${tag}/${asset.name}`),
      'Unexpected, incomplete or changed release asset');
    ids.set(asset.name, asset.id);
  }
  same(new Set(ids.values()).size, ids.size, 'Duplicate release asset ID');
  return ids;
}

function download(api, dir, ids, expected) {
  for (const [name, id] of ids) {
    const { size, sha256 } = expected.get(name);
    const path = join(dir, name);
    writeFileSync(path, api.asset(id, size), { flag: 'wx' });
    same(fingerprint(path), { size, sha256 }, 'Downloaded bytes differ from verified release');
  }
}

export function publish(api, plan, dir, signed, tools) {
  approved(api, plan, 'publish');
  const previous = committed(tools, plan.key);
  same(previous.serial, plan.serial, 'Stale catalogue');
  const rows = expectedAssets(plan, previous, signed);
  compareBytes(plan, dir, signed);
  const expected = new Map(signed.records.map(row => [row.file, row]));
  const id = api.draft(plan, signed.records.map(row => join(dir, row.file)));
  requireThat(numericId(id), 'No draft release ID');
  const fetch = draft => {
    const release = api.get(`releases/${id}`);
    same(release.id, id, 'Wrong release ID');
    return assets(release, expected, plan, releaseNotes(plan), draft);
  };
  const uploaded = fetch(true);
  temporary(stage => {
    download(api, stage, uploaded, expected);
    compareBytes(plan, stage, signed);
  });
  currentRef(api, plan);
  same(fetch(true), uploaded, 'Draft changed after readback');
  api.publish(id);
  same(fetch(false), uploaded, 'Published asset set differs from draft');
  const publication = { id, assets: Object.fromEntries(uploaded) };
  // GitHub asks for an environment review before the next job starts.
  // Complete the entire readback here so its evidence is available then.
  return temporary(stage => {
    const folder = join(stage, 'published');
    const review = published(api, folder, rows, plan, publication);
    verifyPublished(plan, tools, folder, signed, previous);
    return { publication, review };
  });
}

// Fetch by repository and asset ID both before and after the last approval.
export function published(api, dir, rows, plan, publication) {
  const releases = new Map();
  const review = [];
  for (const [name, item] of rows) {
    const tag = tagOf(item);
    if (!releases.has(tag)) releases.set(tag, new Map());
    releases.get(tag).set(name, item);
  }
  mkdirSync(dir);
  requireThat(releases.has(tagOf(plan)), 'Missing new release');
  for (const [tag, expected] of releases) {
    const release = api.get(`releases/tags/${tag}`);
    const item = expected.values().next().value;
    const current = tag === tagOf(plan);
    const ids = assets(release, expected, item, current ? releaseNotes(plan) : item.notes, false);
    if (current) {
      same({ id: release.id, assets: Object.fromEntries(ids) }, publication, 'Published release identity changed');
    }
    download(api, dir, ids, expected);
    for (const [name, asset] of ids) {
      const { size, sha256 } = expected.get(name);
      review.push(`${name}  release ${release.id}  asset ${asset}  ${size} bytes  SHA-256 ${sha256}`);
    }
  }
  exact(dir, rows.keys());
  currentRef(api, plan);
  return review.sort();
}

// Workflow repository access is confined to this adapter. No release asset URL,
// credential or owner from a catalogue is used as a command or destination.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, repository, requireThat, version } from '../metadata.mjs';
import { catalogue, catalogueRows } from './catalogue.mjs';
import { fingerprint, reader, same, temporary } from './files.mjs';
import { verify } from './packages.mjs';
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
    releases: () => JSON.parse(gh([...api('releases?per_page=100'), '--paginate', '--slurp'])).flat(),
    attest: (tag, path) => gh(['release', 'verify-asset', tag, path]),
    draft(plan, paths) {
      const tag = tagOf(plan);
      gh(['release', 'create', tag, '--draft', '--verify-tag', '--latest=false', '--target', plan.commit,
        '--title', `${plan.id} ${plan.version}`, '--notes', releaseNotes(plan),
        ...(plan.version.includes('-') ? ['--prerelease'] : []), '--', ...paths]);
      return JSON.parse(gh(['release', 'view', tag, '--json', 'databaseId'])).databaseId;
    },
    publish(id, latest) {
      gh([...api(`releases/${id}`), '--method', 'PATCH', '-F', 'draft=false', '-f', 'make_latest=' + latest]);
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
export function requiredCI(api, plan) {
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
// owner review before creating a draft.
export function approved(api, plan) {
  requireThat(plan.ref === `refs/tags/${tagOf(plan)}` && plan.attempt === '1',
    'Not an official first-attempt tag job');
  currentRef(api, plan);
  requiredCI(api, plan);
  const reviews = api.get(`actions/runs/${plan.run}/approvals`);
  const [review] = reviews;
  requireThat(reviews.length === 1 && review.state === 'approved' &&
    review.user.login === 'csd113' && review.user.id === 1637164 &&
    review.environments.length === 1 && review.environments[0].name === 'release-signing' &&
    numericId(review.environments[0].id), 'Missing or ambiguous owner deployment approval');
}

const actions = user => user?.id === 41898282 && user.login === 'github-actions[bot]';
const index = 'catalogue.json';

function asset(release, name) {
  const matches = release.assets.filter(a => a.name === name);
  const [item] = matches;
  requireThat(matches.length === 1 && numericId(item.id) && actions(item.uploader) &&
    item.state === 'uploaded' && numericId(item.size) && /^sha256:[0-9a-f]{64}$/.test(item.digest) &&
    (release.draft || item.browser_download_url === `${publisher.homepage}/releases/download/${release.tag_name}/${name}`),
    'Unexpected, incomplete or changed release asset');
  return item;
}

function readBack(api, dir, release, name, expected) {
  const item = asset(release, name);
  const path = join(dir, name);
  writeFileSync(path, api.asset(item.id, item.size), { flag: 'wx' });
  same(fingerprint(path, true), expected, 'Downloaded bytes differ from verified release');
  if (!release.draft) api.attest(release.tag_name, path);
}

// Only stable releases advance the catalogue. Match the complete history
// against GitHub, so a stale latest pointer cannot silently drop a version.
function baseline(api, tools, dir, tag) {
  const all = api.releases();
  requireThat(!all.some(r => r.tag_name === tag || r.draft), 'Resolve the existing draft or release first');
  const stable = all.filter(release => {
    const match = /^(rusthost-[a-z0-9-]+)-v([0-9].*)$/.exec(release.tag_name);
    requireThat(match && pluginId.test(match[1]) && version.test(match[2]) &&
      release.prerelease === match[2].includes('-'), 'Invalid previous plugin release');
    return !release.prerelease;
  });
  if (!stable.length) return { format: 1, serial: 0, publisher, plugins: [] };
  const latest = api.get('releases/latest');
  requireThat(latest.immutable && !latest.draft && !latest.prerelease && actions(latest.author) &&
    stable.some(r => r.id === latest.id && r.tag_name === latest.tag_name && numericId(r.id)), 'Missing immutable latest release');
  const item = asset(latest, index);
  requireThat(item.size <= 8 << 20, 'Catalogue too large');
  readBack(api, dir, latest, index, { size: item.size, sha256: item.digest.slice(7) });
  const data = reader(tools)('catalogue', dir);
  const rows = catalogueRows(data);
  same(data.serial, stable.length, 'Stale catalogue');
  same(new Set([...rows.values()].map(tagOf)), new Set(stable.map(r => r.tag_name)), 'Missing release');
  for (const release of stable) {
    const retained = [...rows].filter(([, row]) => tagOf(row) === release.tag_name);
    requireThat(release.immutable && actions(release.author) && release.assets.length === retained.length + 1,
      'Wrong retained release');
    asset(release, index);
    for (const [name, row] of retained) {
      const item = asset(release, name);
      requireThat(item.digest === 'sha256:' + row.sha256 && item.size === row.size, 'Retained asset changed');
    }
  }
  return data;
}

export function publish(api, plan, dir, receipt, tools) {
  approved(api, plan);
  const packages = verify(plan, tools, dir, receipt);
  const tag = tagOf(plan);
  const stable = !plan.version.includes('-');
  const previous = temporary(stage => baseline(api, tools, stage, tag));
  const files = new Map(receipt.records.map(({ file, size, sha256 }) =>
    [file, { path: join(dir, file), size, sha256 }]));
  return temporary(stage => {
    if (stable) {
      const { file, size, sha256 } = catalogue(plan, tools, stage, previous, receipt.records, packages);
      files.set(index, { path: file, size, sha256 });
    }
    const id = api.draft(plan, [...files.values()].map(f => f.path));
    requireThat(numericId(id), 'Missing draft ID');
    function check(release, draft) {
      requireThat(release.id === id && release.draft === draft && release.tag_name === tag &&
        release.name === `${plan.id} ${plan.version}` && release.body?.replaceAll('\r\n', '\n') === releaseNotes(plan) &&
        release.prerelease === !stable && actions(release.author) && release.assets.length === files.size &&
        (draft || (release.published_at && release.immutable === true)), 'Wrong release, notes, status or asset count');
      const ids = new Map();
      for (const [name, file] of files) {
        const item = asset(release, name);
        requireThat(item.size === file.size && item.digest === 'sha256:' + file.sha256, 'Release digest mismatch');
        ids.set(name, item.id);
      }
      same(new Set(ids.values()).size, ids.size, 'Duplicate release asset ID');
      return ids;
    }
    const draft = api.get(`releases/${id}`);
    const uploaded = check(draft, true);
    const download = release => temporary(folder => {
      for (const [name, { size, sha256 }] of files) readBack(api, folder, release, name, { size, sha256 });
    });
    download(draft);
    currentRef(api, plan);
    same(check(api.get(`releases/${id}`), true), uploaded, 'Draft changed after readback');
    api.publish(id, stable);
    const published = api.get('releases/tags/' + tag);
    same(check(published, false), uploaded, 'Published asset set differs from draft');
    download(published);
    if (stable) same(api.get('releases/latest').id, id, 'Catalogue is not current');
    return `Verified GitHub release ${id} and attestations for ${files.size} assets.`;
  });
}

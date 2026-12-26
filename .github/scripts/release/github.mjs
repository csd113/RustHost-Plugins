// All repository access is confined to this adapter. No release asset URL,
// credential or owner from a catalogue is used as a command or destination.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { repository, requireThat } from '../metadata.mjs';
import { exact, fingerprint, same, temporary } from './files.mjs';
import { compareBytes } from './packages.mjs';
import { publisher, tagOf } from './plan.mjs';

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
      gh(['release', 'create', tag, '--draft', '--verify-tag', '--latest=false', '--target', plan.commit,
        '--title', `${plan.id} ${plan.version}`, '--notes', `See ${publisher.homepage}/blob/${tag}/${plan.id}/README.md`,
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
  requireThat(object.type === 'commit' && object.sha === plan.commit &&
    api.get('git/ref/heads/main').object.sha === plan.commit, 'Release tag or default branch moved');
}

// A named environment alone is not proof of protection. Check the recorded
// owner review before the secret-bearing steps and before creating a draft.
export function approved(api, plan, job) {
  requireThat(plan.key && plan.ref === `refs/tags/${tagOf(plan)}` &&
    ['sign', 'publish', 'catalogue'].includes(job), 'Not an official tag job');
  currentRef(api, plan);
  const reviews = api.get(`actions/runs/${plan.run}/approvals`);
  const environment = job === 'publish' ? 'release' : 'release-signing';
  const relevant = reviews.filter(r => r.environments.some(e => e.name === environment));
  requireThat(relevant.length >= (job === 'catalogue' ? 2 : 1) &&
    relevant.every(r => r.state === 'approved' && r.user.login === 'csd113'),
    'Missing explicit owner approval for this deployment');
}

const numericId = value => Number.isSafeInteger(value) && value > 0;

function assets(release, expected, tag, draft) {
  requireThat(numericId(release.id) && release.draft === draft && release.tag_name === tag &&
    (draft || release.published_at) && release.assets.length === expected.size,
    'Wrong release, status or asset count');
  const ids = new Map();
  for (const asset of release.assets) {
    const row = expected.get(asset.name);
    requireThat(row && !ids.has(asset.name) && numericId(asset.id) && asset.state === 'uploaded' &&
      row.size === asset.size && (!asset.digest || asset.digest === `sha256:${row.sha256}`) &&
      (draft || asset.browser_download_url === `${publisher.homepage}/releases/download/${tag}/${asset.name}`),
      'Unexpected, incomplete or changed release asset');
    ids.set(asset.name, asset.id);
  }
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

export function publish(api, plan, dir, signed) {
  approved(api, plan, 'publish');
  compareBytes(plan, dir, signed);
  const expected = new Map(signed.records.map(row => [row.file, row]));
  const tag = tagOf(plan);
  const id = api.draft(plan, signed.records.map(row => join(dir, row.file)));
  requireThat(numericId(id), 'No draft release ID');
  const fetch = draft => {
    const release = api.get(`releases/${id}`);
    same(release.id, id, 'Wrong release ID');
    return assets(release, expected, tag, draft);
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
}

// The catalogue job has read access only. Re-fetch new and retained releases
// by repository and asset ID. A missing release stops catalogue creation.
export function published(api, dir, rows) {
  const releases = new Map();
  for (const [name, item] of rows) {
    const tag = tagOf(item);
    if (!releases.has(tag)) releases.set(tag, new Map());
    releases.get(tag).set(name, item);
  }
  mkdirSync(dir);
  for (const [tag, expected] of releases) {
    const release = api.get(`releases/tags/${tag}`);
    download(api, dir, assets(release, expected, tag, false), expected);
  }
  exact(dir, rows.keys());
}

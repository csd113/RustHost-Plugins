import { execFileSync } from 'node:child_process';
import { lstatSync } from 'node:fs';
import { join } from 'node:path';
import { pluginId, plugins, repository, requireThat, runners, version } from '../metadata.mjs';
import { directory, exact, fingerprint, same, text } from './files.mjs';

export const notices = 'licenses/THIRD-PARTY.txt';
export const program = (id, target) => id + (target.endsWith('-windows-msvc') ? '.exe' : '');
export const tagOf = ({ id, version }) => `${id}-v${version}`;
export const filename = (release, target) => `${release.id}-${release.version}-${target}.rhp`;
export const publisher = { name: 'RustHost', homepage: `https://github.com/${repository}` };

export function checkedNotes(notes) {
  requireThat(typeof notes === 'string' && notes.trim() && !/[\p{Cc}\p{Zl}\p{Zp}]/u.test(notes),
    'Expected release notes on one line');
  return notes;
}

export function notesFor({ id, version }, read) {
  directory(id);
  const file = join(id, 'catalogue.toml');
  fingerprint(file, true);
  const input = read('toml', text(file, 64 << 10));
  const key = `${id} ${version}`;
  const notes = checkedNotes(input.notes?.[key]);
  same(input, { notes: { [key]: notes } }, 'Expected only the current plugin release notes');
  return notes;
}

export function releaseNotes(plan) {
  return [checkedNotes(plan.notes), `Tag ${tagOf(plan)}`, `Source ${publisher.homepage}/commit/${plan.commit}`,
    `Build ${publisher.homepage}/actions/runs/${plan.run}/attempts/${plan.attempt}`].join('\n\n');
}

export function select(env, members) {
  let id = env.PACKAGE;
  const tagged = env.GITHUB_REF_TYPE === 'tag';
  if (tagged) {
    const match = /^(rusthost-[a-z0-9-]+)-v([0-9].*)$/.exec(env.GITHUB_REF_NAME);
    requireThat(match && (!id || id === match[1]), 'Invalid or mismatched release tag');
    id = match[1];
  }
  const pkg = members.get(id);
  requireThat(pkg && pluginId.test(id), 'Unknown plugin');
  requireThat(version.test(pkg.version) && (!tagged || env.GITHUB_REF_NAME === tagOf({ id, version: pkg.version })),
    'Tag and Cargo version must agree');
  requireThat(pkg.releases.length > 0, 'Plugin declares no release-targets. Release is disabled.');
  requireThat(pkg.description?.trim() && pkg.license?.trim() && pkg.repository === publisher.homepage &&
    pkg.targets.some(t => t.name === id && t.kind.includes('bin')), 'Missing plugin or binary metadata');
  return pkg;
}

export function bind(env, pkg, head) {
  const { GITHUB_REF_TYPE: type, GITHUB_REF: ref, GITHUB_REF_NAME: name, GITHUB_SHA: commit,
    GITHUB_RUN_ID: run, GITHUB_RUN_ATTEMPT: attempt, GITHUB_EVENT_NAME: event } = env;
  requireThat(commit === head && /^[a-f0-9]{40}$/.test(commit) &&
    /^[1-9]\d*$/.test(run) && /^[1-9]\d*$/.test(attempt), 'Invalid commit or workflow run');
  const official = type === 'tag';
  if (official) {
    // The approvals endpoint is keyed by run ID. A rerun reuses that ID
    // and cannot prove which attempt the owner reviewed.
    requireThat(attempt === '1', 'Start a new dispatch on the approved tag for a fresh review');
    requireThat(env.GITHUB_REPOSITORY === repository && env.GITHUB_REPOSITORY_ID === '1509511041' &&
      env.GITHUB_REF_PROTECTED === 'true' && env.GITHUB_ACTOR_ID === '1637164' &&
      ['push', 'workflow_dispatch'].includes(event) &&
      env.GITHUB_ACTOR === 'csd113' && env.GITHUB_TRIGGERING_ACTOR === 'csd113' &&
      name === tagOf({ id: pkg.name, version: pkg.version }) && ref === `refs/tags/${name}`,
      'Official release requires owner and protected repository tag');
  } else {
    requireThat(event === 'workflow_dispatch' && type === 'branch' && ref === `refs/heads/${name}`,
      'Only branch dispatch can rehearse a build');
  }
  return { id: pkg.name, version: pkg.version, targets: pkg.releases, ref, commit, run, attempt };
}

export function source(plan, read) {
  const root = plan.id;
  same(plan.notes, notesFor(plan, read), 'Release notes changed');
  const manifestPath = join(root, 'plugin.toml');
  const manifest = read('toml', text(manifestPath));
  requireThat(manifest.format === 1 && manifest.id === root && manifest.version === plan.version &&
    !('target' in manifest.compatibility) && manifest.operations?.length &&
    manifest.process.executable === `bin/${root}` && !manifest.process.helpers?.length,
    'Unexpected source manifest, executable or platform');
  same(manifest.compatibility.protocol, [1], 'Unexpected plugin protocol');
  const schemas = [...new Set(read('schemas', manifestPath))];
  requireThat(schemas.every(s => /^schemas\/[A-Za-z0-9_-]+\.json$/.test(s)), 'Unsupported schema path');
  // Only the files declared by this packaging contract enter the fresh
  // staging directory. A new helper or resource requires an explicit review.
  if (schemas.length) exact(join(root, 'schemas'), schemas.map(s => s.slice('schemas/'.length)));
  exact(join(root, 'licenses'), ['THIRD-PARTY.txt']);
  for (const dir of ['bin', 'share', ...(!schemas.length ? ['schemas'] : [])]) {
    requireThat(!lstatSync(join(root, dir), { throwIfNoEntry: false }), 'Unreviewed support files');
  }
  const files = ['plugin.toml', 'README.md', 'LICENSE', notices, ...schemas];
  for (const file of files) {
    const data = text(join(root, file));
    requireThat(data.trim().length, 'Empty support file');
    fingerprint(join(root, file), true);
  }
  return { files, manifest };
}

// Check actual source inputs in ordinary CI even before an owner selects
// any release platforms. Scaffolds without packaging inputs remain inert.
export function checkSources(read) {
  const root = read('toml', text('Cargo.toml'));
  for (const pkg of plugins(runners()).values()) {
    const manifestData = read('toml', text(pkg.manifest_path));
    same(manifestData.lints, root.workspace.lints, 'Plugin lint policy differs from the repository');
    same(manifestData.profile, root.profile, 'Plugin build profiles differ from the repository');
    same(manifestData.workspace.resolver, root.workspace.resolver, 'Plugin resolver differs from the repository');
    same(pkg.rust_version, root.workspace.package['rust-version'], 'Plugin Rust version differs from the repository');
    same(pkg.edition, root.workspace.package.edition, 'Plugin edition differs from the repository');
    if (!pkg.releases.length && !lstatSync(join(pkg.name, 'plugin.toml'), { throwIfNoEntry: false })) continue;
    const plan = { id: pkg.name, version: pkg.version };
    const { manifest } = source({ ...plan, notes: notesFor(plan, read) }, read);
    same(manifest.license, pkg.license, 'Cargo and plugin licenses differ');
  }
}

export function makePlan(env, read) {
  const mapping = runners();
  const pkg = select(env, plugins(mapping));
  const revision = ref => execFileSync('git', ['rev-parse', '--verify', '--end-of-options', `${ref}^{commit}`],
    { encoding: 'utf8' }).trim();
  const plan = bind(env, pkg, revision('HEAD'));
  plan.notes = notesFor(plan, read);
  if (env.GITHUB_REF_TYPE === 'tag') {
    same(revision(plan.ref), plan.commit, 'Tag changed during checkout');
  }
  const { manifest } = source(plan, read);
  same(manifest.license, pkg.license, 'Cargo and plugin licenses differ');
  return { plan, matrix: { include: plan.targets.map(target => ({ target, runner: mapping[target] })) } };
}

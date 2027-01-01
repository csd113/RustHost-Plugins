import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { plugins, requireThat, runners } from './metadata.mjs';

const maxBuffer = 16 << 20;
const git = (...args) => execFileSync('git', args, { maxBuffer });
const docs = /^(?:[^/]+\/)?(?:[^/]+\.md|LICENSE(?:\.txt)?)$/;
const hash = data => createHash('sha256').update(data).digest('hex');

// A parse failure only disables selection and caching. Cargo still has to
// accept the exact lockfile in every selected --locked build.
export function lockGraph(input, { name, version }) {
  try {
    const graph = JSON.parse(execFileSync('jq', ['-Rsec', '-f', '.github/scripts/lockfile.jq'],
      { input, maxBuffer, stdio: ['pipe', 'pipe', 'pipe'] }));
    if (Object.keys(graph).length !== 1 ||
      !graph[name]?.some(([id, v, source]) => id === name && !source && v === version)) return null;
    return graph[name];
  } catch {
    return null;
  }
}

function paths(bytes) {
  return new TextDecoder('utf-8', { fatal: true }).decode(bytes).split('\0').filter(Boolean);
}

function changes(base) {
  const changed = paths(git('diff', '--no-renames', '--name-only', '-z', base, '--'));
  for (const file of changed.filter(path => docs.test(path))) {
    try {
      changed.push(...paths(git('grep', '-zlF', '-e', basename(file), '--', '*.rs')));
    } catch (error) {
      if (error.status !== 1) throw error;
    }
  }
  return changed;
}

export function select(members, files, current) {
  if (!current) {
    console.error('Unrecognized lock graph. Checking every plugin without a cache.');
    return [...members.keys()];
  }
  const direct = new Set();
  for (const file of files) {
    if (docs.test(file) || ['.gitignore', 'Cargo.lock'].includes(file)) continue;
    // These have their own required job, even with an empty plugin matrix.
    if (/^(\.github\/(workflows\/release\.yml$|release-check\/|scripts\/(release\/|tests\/|verify-release\.sh$|policy\.rb$))|catalogue\/)/.test(file)) continue;
    const [owner] = file.split('/');
    if (!members.has(owner)) return [...members.keys()];
    direct.add(owner);
  }
  return [...members.keys()].filter(name => direct.has(name));
}

function graphs(members) {
  const result = new Map();
  for (const pkg of members.values()) {
    const graph = lockGraph(readFileSync(pkg.name + '/Cargo.lock'), pkg);
    if (!graph) return null;
    result.set(pkg.name, graph);
  }
  return result;
}

export function matrix(args) {
  const mapping = runners();
  const members = plugins(mapping);
  const current = graphs(members);
  let selected;
  const [mode, arg] = args;
  if (mode === '--all' && args.length === 1) {
    selected = [...members.keys()];
  } else if (mode === '--package' && args.length === 2) {
    requireThat(members.has(arg), 'Unknown plugin');
    selected = [arg];
  } else if (mode === '--base' && args.length === 2) {
    const base = git('rev-parse', '--verify', '--end-of-options', `${arg}^{commit}`).toString().trim();
    selected = select(members, changes(base), current);
  } else {
    throw new Error('Expected --base <commit> | --package <plugin> | --all');
  }

  const include = [];
  for (const name of selected) {
    const { checks, manifest_path: path } = members.get(name);
    const graph = current?.get(name);
    const key = graph?.some(([, , source]) => source) ?
      hash(JSON.stringify([name, hash(readFileSync(path)), graph])) : '';
    for (const target of checks) {
      include.push({ package: name, target, 'cache-key': key, runner: mapping[target] });
    }
  }
  return { include };
}

if (resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  console.log(JSON.stringify(matrix(process.argv.slice(2))));
}

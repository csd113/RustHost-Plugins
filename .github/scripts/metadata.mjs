// Shared input checks for CI planning and release selection. No third-party
// JavaScript, workflow expressions or shell interpolation of metadata.
import { execFileSync } from 'node:child_process';
import { lstatSync, readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { isDeepStrictEqual } from 'node:util';

export const repository = 'csd113/RustHost-Plugins';
export const linux = 'x86_64-unknown-linux-gnu';
export const pluginId = /^rusthost-[a-z0-9]+(?:-[a-z0-9]+)*$/;
export const version = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?$/;

export function requireThat(condition, message) {
  if (!condition) throw new Error(message);
}

// The runner is an execution boundary. Check this before using matrix.runner,
// even when no packages are selected. Reject duplicate JSON keys as well.
export function runners(text = readFileSync('.github/scripts/targets.json', 'utf8')) {
  const result = JSON.parse(text);
  requireThat(JSON.stringify(result, null, 2) + '\n' === text.replaceAll('\r\n', '\n') &&
    isDeepStrictEqual(result, {
      [linux]: 'ubuntu-24.04',
      'aarch64-unknown-linux-gnu': 'ubuntu-24.04-arm',
      'aarch64-apple-darwin': 'macos-15',
      'x86_64-apple-darwin': 'macos-15-intel',
      'x86_64-pc-windows-msvc': 'windows-2025',
    }), 'Unexpected target or runner mapping');
  return result;
}

export function inventory() {
  const packages = [];
  for (const entry of readdirSync('.', { withFileTypes: true })) {
    const name = entry.name;
    if (!name.startsWith('rusthost-')) continue;
    const manifest = resolve(name, 'Cargo.toml');
    requireThat(pluginId.test(name) && entry.isDirectory() && lstatSync(manifest).isFile() &&
      lstatSync(join(name, 'Cargo.lock')).isFile(), 'Unexpected plugin directory or Cargo input');
    const metadata = JSON.parse(execFileSync('cargo',
      ['metadata', '--locked', '--no-deps', '--format-version', '1', '--manifest-path', manifest],
      { maxBuffer: 8 << 20 }));
    const [pkg] = metadata.packages;
    requireThat(metadata.workspace_root === resolve(name) && metadata.packages.length === 1 &&
      pkg.name === name && pkg.manifest_path === manifest &&
      isDeepStrictEqual(metadata.workspace_members, [pkg.id]) &&
      pkg.dependencies.every(dep => dep.source), 'Expected a single independent plugin');
    packages.push(pkg);
  }
  return packages;
}

export function plugins(mapping, packages = inventory()) {
  const result = new Map();
  for (const pkg of packages) {
    const { name } = pkg;
    requireThat(pluginId.test(name) && !result.has(name), 'Unexpected plugin');
    const config = pkg.metadata?.ci;
    requireThat(config === undefined || (config !== null && typeof config === 'object' &&
      !Array.isArray(config) && Object.keys(config).every(k => ['check-targets', 'release-targets'].includes(k))),
      'Unsupported CI metadata');
    function targets(key) {
      if (!config || !Object.hasOwn(config, key)) return [];
      const items = config[key];
      requireThat(Array.isArray(items) && new Set(items).size === items.length &&
        items.every(t => typeof t === 'string' && Object.hasOwn(mapping, t)), 'Invalid target list');
      return items;
    }
    const releases = targets('release-targets');
    const checks = [...new Set([linux, ...targets('check-targets'), ...releases])];
    result.set(name, { ...pkg, checks, releases });
  }
  requireThat(result.size > 0, 'Empty plugin inventory');
  return result;
}

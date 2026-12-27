import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  chmodSync, closeSync, lstatSync, mkdtempSync, openSync, readFileSync,
  readSync, readdirSync, rmSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { requireThat } from '../metadata.mjs';

export const sha256 = data => createHash('sha256').update(data).digest('hex');
export const tools = ['release-check', 'rusthost-pack'];
export const publicKey = 'catalogue/official.pub';
export const indexFiles = ['catalogue.json', 'catalogue.json.minisig'];
export const same = (a, b, message) => requireThat(isDeepStrictEqual(a, b), message);

export function directory(path) {
  requireThat(lstatSync(path).isDirectory(), 'Expected a directory without links');
}

export function regular(path, limit = 1024 ** 3) {
  const info = lstatSync(path);
  requireThat(info.isFile() && info.nlink === 1 && info.size > 0 && info.size <= limit,
    'Unexpected file type, link count or size');
  return info.size;
}

export function text(path, limit = 8 << 20) {
  regular(path, limit);
  return new TextDecoder('utf-8', { fatal: true }).decode(readFileSync(path));
}

export function exact(dir, names) {
  directory(dir);
  same(readdirSync(dir).sort(), [...names].sort(), 'Missing or unexpected files');
}

export function temporary(callback) {
  const dir = mkdtempSync(join(tmpdir(), 'rhp-'));
  try {
    return callback(dir);
  } finally {
    rmSync(dir, { recursive: true });
  }
}

// Cargo remapping is best effort. Check the native build on its original
// runner, the tools, and every decompressed file, including the signed build.
function needles() {
  const roots = [homedir(), process.cwd(), tmpdir(), process.env.GITHUB_WORKSPACE, process.env.RUNNER_TEMP,
    process.env.CARGO_HOME, process.env.RUSTUP_HOME, process.env.RUNNER_TOOL_CACHE,
    '/Users/', '/home/', '/root/', '/tmp/', '/var/folders/', '/Volumes/', '/__w/', '/target/release/',
    '/target/debug/', '/.cargo/registry/src/', '/.cargo/git/checkouts/', '/.rustup/toolchains/',
    '/AppData/Local/Temp/', '/Windows/Temp/', '/_work/', 'D:/a/', 'C:/a/', 'C:/actions-runner/'];
  const variants = new Set(roots.filter(Boolean).flatMap(root => {
    const path = root.replaceAll('\\', '/');
    return [path, path.toLowerCase(), path.toUpperCase()].flatMap(s => [s, s.replaceAll('/', '\\')]);
  }));
  for (const marker of [
    // Encrypted minisign packets start with EdScB2, regardless of the
    // untrusted comment chosen when the key was generated.
    'RWRTY0Iy', 'untrusted comment: minisign encrypted secret key', '-----BEGIN PRIVATE KEY-----',
    '-----BEGIN ENCRYPTED PRIVATE KEY-----', '-----BEGIN OPENSSH PRIVATE KEY-----',
    '-----BEGIN RSA PRIVATE KEY-----', '-----BEGIN EC PRIVATE KEY-----', 'github_pat_',
    'MINISIGN_PASSWORD=', 'RUSTHOST_PACK_PASSWORD=', 'GH_TOKEN=']) variants.add(marker);
  return [...variants].flatMap(value => [Buffer.from(value), Buffer.from(value, 'utf16le')]);
}

export function fingerprint(file, scan = false) {
  const size = regular(file);
  const hash = createHash('sha256');
  const patterns = scan ? needles() : [];
  const overlap = Math.max(0, ...patterns.map(p => p.length - 1));
  const buffer = Buffer.alloc((1 << 20) + overlap);
  const fd = openSync(file, 'r');
  try {
    let keep = 0;
    let total = 0;
    for (;;) {
      const count = readSync(fd, buffer, keep, 1 << 20);
      if (!count) break;
      total += count;
      requireThat(total <= size, 'File changed during validation');
      hash.update(buffer.subarray(keep, keep + count));
      const window = buffer.subarray(0, keep + count);
      requireThat(!patterns.some(pattern => window.includes(pattern)), 'Private build material in artifact');
      keep = Math.min(window.length, overlap);
      window.copy(buffer, 0, window.length - keep);
    }
    requireThat(total === size, 'File changed during validation');
  } finally {
    closeSync(fd);
  }
  return { size, sha256: hash.digest('hex') };
}

// Only a read-only build job creates tools. Check both digests from that
// job's outputs before making downloaded files executable.
export function toolDigests(dir, expected) {
  exact(dir, tools);
  const result = tools.map(name => fingerprint(join(dir, name), true).sha256);
  if (expected) {
    same(result, expected, 'Release tool digest mismatch');
    for (const name of tools) chmodSync(join(dir, name), 0o700);
  }
  return result;
}

export function invoke(toolsDir, command, args, input, password) {
  // Only the packer receives the password. No GitHub credentials, Cargo
  // environment, prompts, diagnostic payloads or secret-bearing command line.
  const env = password ? { RUSTHOST_PACK_PASSWORD: password } : {};
  try {
    return execFileSync(resolve(toolsDir, command), args,
      { env, input, encoding: 'utf8', maxBuffer: 16 << 20, stdio: ['pipe', 'pipe', 'pipe'] });
  } catch {
    throw new Error(`${command} rejected the ${args[0]} operation`);
  }
}

export function reader(toolsDir) {
  return (command, ...args) => JSON.parse(command === 'toml' ?
    invoke(toolsDir, 'release-check', ['toml'], args[0]) :
    invoke(toolsDir, 'release-check', [command, ...args]));
}

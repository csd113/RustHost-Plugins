// Branch-only diagnosis. Keep the real scanner authoritative and never emit
// file contents, build paths, caught exception text or compiler output.
import { copyFileSync, readFileSync, readdirSync, existsSync, constants } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fingerprint, temporary } from '../release/files.mjs';

function compilerEvidence(bytes) {
  const categories = new Set();
  const flags = process.env.AWS_LC_SYS_CFLAGS ?? '';
  const registry = process.env.DIAG_REGISTRY;
  if (registry) {
    if (bytes.includes(registry)) categories.add('literal prefix');
    if (bytes.includes(registry.replaceAll('\\', '/'))) categories.add('forward prefix');
    if (bytes.includes(registry.replaceAll('\\', '\\\\'))) categories.add('escaped prefix');
  }
  if (bytes.includes('\\Users\\')) categories.add('user prefix');
  if (bytes.includes('\\.cargo\\')) categories.add('cargo directory');
  if (bytes.includes('\\.rustup\\')) categories.add('toolchain directory');
  const program = bytes.toString('latin1').toLowerCase();
  if (/cargo[\\/]index[^\0]{1,80}[\\/]aws-lc-sys-/.test(program)) categories.add('registry-relative references');
  for (const subdir of readdirSync('target/release/build')) {
    if (!subdir.startsWith('aws-lc-sys-')) continue;
    const report = join('target/release/build', subdir, 'output');
    if (!existsSync(report)) continue;
    const details = readFileSync(report, 'utf8');
    categories.add('AWS-LC build report found');
    if (details.includes('clang')) categories.add('clang mentioned');
    if (details.includes('CMake')) categories.add('CMake mentioned');
    if (details.includes('Using flag: -ffile-prefix-map')) categories.add('native prefix map applied');
    if (details.includes('clang-cl')) categories.add('clang-cl selected');
    if (flags && details.includes(flags)) categories.add('flags forwarded');
    if (details.includes('-ffile-prefix-map=')) categories.add('mapping requested');
    if (/unused argument|argument unused|unknown argument|ignoring unknown/i.test(details)) categories.add('compiler option warning');
  }
  console.log('Compiler evidence:', [...categories].sort().join(', ') || 'none');
}

function classify(bytes) {
  const categories = new Set();
  for (const encoding of ['utf8', 'utf16le']) {
    const matches = (text, label) => {
      if (text && bytes.includes(Buffer.from(text, encoding))) categories.add(label);
    };
    matches(process.cwd(), 'workspace');
    matches(tmpdir(), 'temporary directory');
    for (const root of [process.env.GITHUB_WORKSPACE, process.env.RUNNER_TEMP, process.env.RUNNER_TOOL_CACHE]) {
      matches(root, 'runner directory');
    }
    // Check both byte alignments for wide strings. Report only fixed labels.
    for (const offset of encoding === 'utf8' ? [0] : [0, 1]) {
      const text = bytes.toString(encoding === 'utf8' ? 'latin1' : encoding, offset)
        .replaceAll('\\', '/').toLowerCase();
      if (/\\users\\/i.test(bytes.toString('latin1'))) categories.add('backslash user path');
      if (bytes.includes('/Users/')) categories.add('forward slash user path');
      if (text.includes('/users/')) categories.add(encoding);
      for (const marker of ['/tmp/', '/home/', '/root/', '/__w/', '/windows/temp/', '/target/release/', '/_work/', 'c:/a/', 'd:/a/']) {
        if (text.includes(marker)) categories.add('build or temp root');
      }
      const paths = text.match(/(?:[a-z]:\/|\/users\/|\/\.cargo\/)[\x20-\x7e]{1,512}/g) ?? [];
      for (const path of paths) {
        if (!/(?:\/users\/|\/\.cargo\/|\/\.rustup\/|\/target\/|\/temp\/|[cd]:\/a\/|\/_work\/)/.test(path)) continue;
        if (path.includes('/users/')) categories.add('user directory');
        if (path.includes('/.cargo/registry/src/')) categories.add('Cargo registry source');
        if (path.includes('/.cargo/git/checkouts/')) categories.add('Cargo Git checkout');
        if (path.includes('/.rustup/')) categories.add('Rust toolchain');
        if (path.includes('/target/')) categories.add('Cargo output');
        if (path.includes('/temp/')) categories.add('temporary directory');
        if (path.includes('.pdb')) categories.add('debug database');
        if (path.includes('/aws-lc-sys-') || path.includes('/aws-lc/')) categories.add('AWS-LC source');
        if (path.includes('/libsqlite3-sys-')) categories.add('SQLite source');
        if (/\.(?:c|cc|cpp|h)\b/.test(path)) categories.add('native source');
        if (/\.rs\b/.test(path)) categories.add('Rust source');
      }
    }
  }
  return [...categories].sort().join(', ') || 'unclassified';
}

try {
  temporary(dir => {
    const file = join(dir, 'arti.exe');
    copyFileSync('target/release/rusthost-arti.exe', file, constants.COPYFILE_EXCL);
    compilerEvidence(readFileSync(file));
    try {
      fingerprint(file, true);
      console.log('Release scan passed. No match reproduced.');
    } catch (error) {
      if (error.message !== 'Private build material in artifact') throw error;
      console.log('Release scan rejected executable. Path categories:', classify(readFileSync(file)));
      process.exitCode = 1;
    }
  });
} catch {
  console.error('Unable to complete the private build scan.');
  process.exitCode = 1;
}

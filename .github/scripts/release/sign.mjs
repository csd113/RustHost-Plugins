import { constants, copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { requireThat } from '../metadata.mjs';
import { fingerprint, invoke, publicKey, same, temporary } from './files.mjs';
import { compareBytes } from './packages.mjs';

// rusthost-pack also accepts unencrypted keys. Official signing requires an
// encrypted Ed25519 minisign file and a separate, nonempty password.
export function withSigner(tools, credentials, work) {
  const { key, password } = credentials;
  requireThat(typeof password === 'string' && password.trim() && typeof key === 'string' &&
    key.length < 4096, 'Missing signing configuration');
  const lines = key.trimEnd().split(/\r?\n/);
  requireThat(lines.length === 2 && lines[0].startsWith('untrusted comment: '), 'Invalid signing key file');
  const bytes = Buffer.from(lines[1], 'base64');
  requireThat(bytes.length === 158 && bytes.toString('base64') === lines[1] &&
    bytes.subarray(0, 6).equals(Buffer.from('EdScB2')), 'Expected an encrypted Ed25519 signing key');
  return temporary(dir => {
    const path = join(dir, 'publisher.key');
    writeFileSync(path, key, { flag: 'wx', mode: 0o600 });
    return work(args => invoke(tools, 'rusthost-pack', [...args, '--key', path], undefined, password));
  });
}

export function sign(plan, tools, input, out, unsigned, credentials) {
  same(fingerprint(publicKey).sha256, plan.key, 'Unexpected publisher key');
  compareBytes(plan, input, unsigned);
  mkdirSync(out);
  for (const { file } of unsigned.records) {
    copyFileSync(join(input, file), join(out, file), constants.COPYFILE_EXCL);
  }
  compareBytes(plan, out, unsigned);
  const records = withSigner(tools, credentials, pack => unsigned.records.map(record => {
    const path = join(out, record.file);
    const result = pack(['sign', path]);
    requireThat(result.includes(`\nPackage digest: ${record.digest}\n`), 'Package digest changed while signing');
    return { ...record, ...fingerprint(path) };
  }));
  const signed = { binding: unsigned.binding, records };
  compareBytes(plan, out, signed);
  return signed;
}

// A transferred signed receipt may only change the ZIP size and SHA-256.
// The package digest, build binary, exact file set and run must survive.
export function unchanged(unsigned, signed) {
  const content = receipt => ({
    binding: receipt.binding,
    records: receipt.records.map(({ size, sha256, ...rest }) => rest),
  });
  same(content(unsigned), content(signed), 'Signed package differs from approved build');
}

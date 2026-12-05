// A worker is given the module compiled and cannot hash it: the package says the fingerprint of its module, which must be that of the bytes it ships.
import fs from 'node:fs';
import { expect, test } from 'vitest';
import { fingerprint } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

test('moduleFingerprint is the fingerprint of the module the package ships', async () => {
  const shipped = new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_linux.wasm'))));
  expect(moduleFingerprint).toBe(await fingerprint(shipped));
});

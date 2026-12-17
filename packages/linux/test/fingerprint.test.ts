// A worker is given the module compiled and cannot hash it: the package says the fingerprint of its module, which must be that of the bytes it ships.
import { expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { fingerprint } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

test('moduleFingerprint is the fingerprint of the module the package ships', async ({ moduleBytes }) => {
  expect(moduleFingerprint).toBe(await fingerprint(moduleBytes));
});

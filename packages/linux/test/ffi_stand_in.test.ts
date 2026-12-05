// The stand-in program of @armuser/linux/ffi is the bytes that the pinned compiler makes of its source (packages/linux/src/ffi/stand_in.c).
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { expect, test } from 'vitest';
import { STAND_IN_SHA256 } from '../../../tests/support/stand_in.ts';
import { standInFile } from './ffi_guest.ts';

test('the stand-in program the package ships is the bytes the pinned compiler makes of its source', () => {
  expect(createHash('sha256').update(fs.readFileSync(standInFile)).digest('hex')).toBe(STAND_IN_SHA256);
});

// What the package gives an embedder before any guest runs: the library an add-on links against, as a file of the package, and the two names that are
// fixed for good.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { NODE_API_LIBRARY, SNAPSHOT_FORMAT } from '@armuser/node-api';
import { LIBRARY_SHA256 } from '../../../tests/support/stand_in.ts';

describe('libnode_api.so of the package', () => {
  const library = fs.readFileSync(new URL(import.meta.resolve('@armuser/node-api/libnode_api.so')));
  const header = new DataView(library.buffer, library.byteOffset, 20);

  test('is an ELF file', () => {
    expect([...library.subarray(0, 4)]).toEqual([0x7f, 0x45, 0x4c, 0x46]);
  });

  // The bytes the pinned compiler makes of packages/node-api/src/node-api/node_api.S: a change of the source or of the compiler is a change of the pinned line.
  test('is the bytes the pinned compiler makes of its source', () => {
    expect(createHash('sha256').update(library).digest('hex')).toBe(LIBRARY_SHA256);
  });

  test('is a shared object', () => {
    expect(header.getUint16(16, true)).toBe(3);
  });

  test('is built for AArch64', () => {
    expect(header.getUint16(18, true)).toBe(183);
  });
});

test('NODE_API_LIBRARY is where a root holds the library', () => {
  expect(NODE_API_LIBRARY).toBe('/usr/lib/libnode_api.so');
});

test('SNAPSHOT_FORMAT is node-api-1', () => {
  expect(SNAPSHOT_FORMAT).toBe('node-api-1');
});

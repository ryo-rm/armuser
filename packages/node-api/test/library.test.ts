// What the package gives an embedder before any guest runs: the library an add-on links against, as a file of the package, and the two names that are
// fixed for good.
import { describe, expect } from 'vitest';
import { NODE_API_LIBRARY, SNAPSHOT_FORMAT } from '@armuser/node-api';
import { nodeTest as test } from './fixtures.ts';

describe('libnode_api.so of the package', () => {
  test('is an ELF file', ({ library }) => {
    expect([...library.subarray(0, 4)]).toEqual([0x7f, 0x45, 0x4c, 0x46]);
  });

  // ELF e_type is ET_DYN for a shared object.
  test('is a shared object', ({ libraryHeader }) => {
    expect(libraryHeader.getUint16(16, true)).toBe(3);
  });

  test('is built for AArch64', ({ libraryHeader }) => {
    expect(libraryHeader.getUint16(18, true)).toBe(183);
  });
});

test('NODE_API_LIBRARY is where a root holds the library', () => {
  expect(NODE_API_LIBRARY).toBe('/usr/lib/libnode_api.so');
});

test('SNAPSHOT_FORMAT is node-api-1', () => {
  expect(SNAPSHOT_FORMAT).toBe('node-api-1');
});

// What the package ships for loadAddon, beside libnode_api.so: musl's dynamic linker and C library with the notice of its licence, and copies of the library
// and of the stand-in program under names that end in .bin, which a bundler of workers imports as bytes. The build writes them (cmake/tests.cmake).
import { createHash } from 'node:crypto';
import { describe, expect } from 'vitest';
import { nodeTest as test } from './fixtures.ts';

const sha256 = (bytes: Uint8Array): string => createHash('sha256').update(bytes).digest('hex');

describe('dist/ of the package', () => {
  test('ld-musl-aarch64.so.1.bin is the dynamic linker of the pinned Alpine package', ({ muslLinker, pinnedLinker }) => {
    expect(sha256(muslLinker)).toBe(sha256(pinnedLinker));
  });

  test('ld-musl-aarch64.so.1.COPYRIGHT is the notice of the musl source release', ({ muslNotice: notice, pinnedNotice }) => {
    expect(notice.toString('utf8')).toContain('musl as a whole is licensed under the following standard MIT license');
    expect(sha256(notice)).toBe(sha256(pinnedNotice));
  });

  test('libnode_api.so.bin is libnode_api.so', ({ library, libraryBin }) => {
    expect(sha256(libraryBin)).toBe(sha256(library));
  });

  test('armuser_ffi_musl.elf.bin is the stand-in program of @armuser/linux', ({ elf, elfBin }) => {
    expect(sha256(elfBin)).toBe(sha256(elf));
  });
});

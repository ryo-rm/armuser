// What the package ships for loadAddon, beside libnode_api.so: musl's dynamic linker and C library with the notice of its licence, and copies of the library
// and of the stand-in program under names that end in .bin, which a bundler of workers imports as bytes. The build writes them (cmake/tests.cmake).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, test } from 'vitest';
import { MUSL, pinned } from '../../../tests/support/pinned.ts';

const MUSL_SOURCE = 'musl-1.2.6.tar.gz';
const dist = (name: string): Buffer => fs.readFileSync(fileURLToPath(new URL(`../dist/${name}`, import.meta.url)));
const sha256 = (bytes: Uint8Array): string => createHash('sha256').update(bytes).digest('hex');
const tarMember = (archive: string, member: string): Buffer => execFileSync('tar', ['-xzOf', pinned(archive), member], { maxBuffer: 1 << 26 });

describe('dist/ of the package', () => {
  test('ld-musl-aarch64.so.1.bin is the dynamic linker of the pinned Alpine package', () => {
    expect(sha256(dist('ld-musl-aarch64.so.1.bin'))).toBe(sha256(tarMember(MUSL, 'lib/ld-musl-aarch64.so.1')));
  });

  test('ld-musl-aarch64.so.1.COPYRIGHT is the notice of the musl source release', () => {
    const notice = dist('ld-musl-aarch64.so.1.COPYRIGHT');
    expect(notice.toString('utf8')).toContain('musl as a whole is licensed under the following standard MIT license');
    expect(sha256(notice)).toBe(sha256(tarMember(MUSL_SOURCE, 'musl-1.2.6/COPYRIGHT')));
  });

  test('libnode_api.so.bin is libnode_api.so', () => {
    expect(sha256(dist('libnode_api.so.bin'))).toBe(sha256(dist('libnode_api.so')));
  });

  test('armuser_ffi_musl.elf.bin is the stand-in program of @armuser/linux', () => {
    const shipped = fs.readFileSync(fileURLToPath(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf')));
    expect(sha256(dist('armuser_ffi_musl.elf.bin'))).toBe(sha256(shipped));
  });
});

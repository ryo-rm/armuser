// What the tests of the package take from the pinned downloads to make a guest's root: the files of Alpine packages (musl and its headers, libgcc, libstdc++), the dynamic
// linker of the C library, and the Node-API headers of the pinned Node release.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../tests/support/pinned.ts';

/** Unpacks the pinned Alpine packages into `into`, without the files of the package manager (the names that start with a dot). */
export function unpackPackages(into: string, packages: string[]): void {
  fs.mkdirSync(into, { recursive: true });
  for (const p of packages) execFileSync('tar', ['-xzf', pinned(p), '-C', into, '--exclude', '.*'], { stdio: 'ignore' });
}

/** The four headers that declare Node-API, as the pinned Node release has them, copied into `into`. */
export function nodeHeaders(into: string): void {
  fs.mkdirSync(into, { recursive: true });
  const names = ['js_native_api.h', 'js_native_api_types.h', 'node_api.h', 'node_api_types.h'];
  execFileSync('tar', ['-xzf', pinned(NODE_SOURCE), '-C', into, '--strip-components=2', ...names.map((n) => `${NODE_SOURCE_DIR}/src/${n}`)], { stdio: 'ignore' });
}

/** Puts the dynamic linker and the C library of musl into the root `root` of a guest, where a program of Alpine names them. */
export function muslRoot(root: string, sysroot: string): void {
  fs.mkdirSync(path.join(root, 'lib'), { recursive: true });
  fs.copyFileSync(path.join(sysroot, 'lib/ld-musl-aarch64.so.1'), path.join(root, 'lib/ld-musl-aarch64.so.1'));
  fs.symlinkSync('ld-musl-aarch64.so.1', path.join(root, 'lib/libc.musl-aarch64.so.1'));
}

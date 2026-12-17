import type { RunChild } from '../../../tests/support/child.ts';
// The Alpine sysroot for building test add-ons, and the musl runtime for guest roots.
import fs from 'node:fs';
import path from 'node:path';
import { pinned } from '../../../tests/support/pinned.ts';

/** Unpacks the pinned Alpine packages into `into`, without the files of the package manager (the names that start with a dot). */
export async function unpackPackages(into: string, packages: string[], runChild: RunChild): Promise<void> {
  fs.mkdirSync(into, { recursive: true });
  for (const p of packages) await runChild('tar', ['-xzf', pinned(p), '-C', into, '--exclude', '.*']);
}

/** Puts the musl runtime shipped with the package under its guest paths. */
export function muslRoot(root: string): void {
  fs.mkdirSync(path.join(root, 'lib'), { recursive: true });
  fs.copyFileSync(new URL('../dist/ld-musl-aarch64.so.1.bin', import.meta.url), path.join(root, 'lib/ld-musl-aarch64.so.1'));
  fs.symlinkSync('ld-musl-aarch64.so.1', path.join(root, 'lib/libc.musl-aarch64.so.1'));
}

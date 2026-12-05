// What the tests of @armuser/linux/ffi share: a root with musl and the test library, the stand-in program the package ships, and the guests a test opens,
// which the fixture closes after the test. The library is tests/e2e/guest/ffi_lib.c with its dependency ffi_dep.c, built by the wasm32 preset.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll } from 'vitest';
import type { Host } from '@armuser/linux';
import * as ffi from '@armuser/linux/ffi';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { memoryHost } from '@armuser/linux/host-memory';
import { built } from '../../../tests/support/built.ts';
import { HOST_KINDS, hostFactory, loadTree } from '../../../tests/support/hosts.ts';
import { MUSL, pinned } from '../../../tests/support/pinned.ts';
import { shippedModule } from './module.ts';

export const LIB = '/usr/lib/libffi_lib.so';
export { HOST_KINDS };
export type HostKind = (typeof HOST_KINDS)[number];

/** The stand-in program the package ships: the file its exports map names. */
export const standInFile: string = createRequire(import.meta.url).resolve('@armuser/linux/armuser_ffi_musl.elf');

/** A function of a library, defined by its parameters and its result. */
export const fn = (lib: ffi.Library, name: string, parameters: ffi.Type[], result: ffi.Type, more: Partial<ffi.Definition> = {}): ffi.GuestFunction =>
  lib.function(name, { parameters, result, ...more });

/**
 * Registers the hooks that make the root (musl of the pinned Alpine package, the two libraries and /hello.txt) in a directory of this machine and remove it.
 * Returns the functions that open a guest on a host of a kind; each guest is closed after the test that opened it.
 */
export function useFfiRoot() {
  let root = '', standIn: Uint8Array, module: WebAssembly.Module;
  const open: ffi.GuestProcess[] = [];
  beforeAll(async () => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-ffi-'));
    fs.mkdirSync(path.join(root, 'usr', 'lib'), { recursive: true });
    execFileSync('tar', ['-xzf', pinned(MUSL), '-C', root, '--exclude', '.*'], { stdio: 'ignore' });
    for (const lib of ['libffi_lib.so', 'libffi_dep.so']) fs.copyFileSync(built(lib), path.join(root, 'usr', 'lib', lib));
    fs.writeFileSync(path.join(root, 'hello.txt'), 'hello, guest\n');
    standIn = new Uint8Array(fs.readFileSync(standInFile));
    module = await shippedModule();
  });
  afterEach(() => { for (const guest of open.splice(0)) guest.close(); });
  afterAll(() => { fs.rmSync(root, { recursive: true, force: true }); });

  // The host of a kind over the root. `noSleep` is a host that does not sleep inside a step: the Node host does not for a millisecond or more, the memory host when it is told so.
  const host = (kind: HostKind, noSleep = false): Host => (noSleep && kind === 'memory' ? memoryHost({ fs: loadTree(root), sleep: false }) : hostFactory(kind, root)());
  return {
    host,
    /** A guest of the stand-in program on a host of the kind. */
    async open(kind: HostKind, more: Partial<ffi.StartOptions> = {}, noSleep = false): Promise<ffi.GuestProcess> {
      const guest = await ffi.start({ module, fingerprint: moduleFingerprint, elf: standIn, host: host(kind, noSleep), ...more });
      open.push(guest);
      return guest;
    },
    /** A guest of the stand-in program over a host that the test made. */
    async openOn(hostOfTheTest: Host): Promise<ffi.GuestProcess> {
      const guest = await ffi.start({ module, fingerprint: moduleFingerprint, elf: standIn, host: hostOfTheTest });
      open.push(guest);
      return guest;
    },
    /** The guest of a snapshot, on a host with no files. */
    async restore(kind: HostKind, snapshot: ffi.GuestSnapshot): Promise<ffi.GuestProcess> {
      const guest = await ffi.restore({ module, fingerprint: moduleFingerprint, host: hostFactory(kind)(), snapshot });
      open.push(guest);
      return guest;
    },
  };
}

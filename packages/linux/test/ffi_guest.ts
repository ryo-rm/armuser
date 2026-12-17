import type { Host } from '@armuser/linux';
import * as ffi from '@armuser/linux/ffi';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { memoryHost } from '@armuser/linux/host-memory';
import { HOST_KINDS, hostFactory, loadTree } from '../../../tests/support/hosts.ts';

export const LIB = '/usr/lib/libffi_lib.so';
export { HOST_KINDS };
export type HostKind = (typeof HOST_KINDS)[number];

/** A function of a library, defined by its parameters and its result. */
export const fn = (lib: ffi.Library, name: string, parameters: ffi.Type[], result: ffi.Type, more: Partial<ffi.Definition> = {}): ffi.GuestFunction =>
  lib.function(name, { parameters, result, ...more });

export function ffiRoot(root: string, standIn: Uint8Array, module: WebAssembly.Module, ownHost: (host: Host) => Host) {
  // The host of a kind over the root. `noSleep` is a host that does not sleep inside a step: the Node host does not for a millisecond or more, the memory host when it is told so.
  const host = (kind: HostKind, noSleep = false): Host => ownHost(noSleep && kind === 'memory' ? memoryHost({ fs: loadTree(root), sleep: false }) : hostFactory(kind, root)());
  return {
    host,
    /** A guest of the stand-in program on a host of the kind. */
    async open(kind: HostKind, more: Partial<ffi.StartOptions> = {}, noSleep = false): Promise<ffi.GuestProcess> {
      return ffi.start({ module, fingerprint: moduleFingerprint, elf: standIn, host: host(kind, noSleep), ...more });
    },
    /** A guest of the stand-in program over a host that the test made. */
    async openOn(hostOfTheTest: Host): Promise<ffi.GuestProcess> {
      return ffi.start({ module, fingerprint: moduleFingerprint, elf: standIn, host: hostOfTheTest });
    },
    /** The guest of a snapshot, on a host with no files. */
    async restore(kind: HostKind, snapshot: ffi.GuestSnapshot): Promise<ffi.GuestProcess> {
      return ffi.restore({ module, fingerprint: moduleFingerprint, host: ownHost(hostFactory(kind)()), snapshot });
    },
  };
}

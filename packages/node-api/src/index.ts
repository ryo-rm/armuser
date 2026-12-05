// The entry of @armuser/node-api for workers and bundlers (the conditions workerd and default of the exports map) and the one the declarations are written from:
// start, restore and what they return (node-api.ts), and loadAddon on the files that the package imports (parts.import.ts). index.node.ts is the entry for Node.
import { loadAddonWith } from './loader.js';
import type { LoadAddonOptions } from './loader.js';
import { parts } from './parts.import.js';

export * from './node-api.js';
export { unloadAddon } from './loader.js';
export type { LoadAddonOptions } from './loader.js';

/**
 * The exports object of a Node add-on built for arm64 Linux with musl, what `require()` of it gives, from the bytes of its `.node` file: the add-on runs in a guest of its own
 * (armuser's emulator, in this runtime), its Node-API calls answered by JavaScript, and its functions and its promises work as in Node with nothing else to call. In a worker
 * the bytes are an import of the file (`import addon from './argon2.bin'`); in Node, `fs.readFileSync`.
 * A top-level export with a `then` method or accessor rejects with ERR_ARMUSER_STATE. Use the synchronous `NodeApiGuest.require()` to obtain such an export,
 * or a Proxy whose `get` trap changes the value of `then` between reads.
 * Methods on the exports object can return promises.
 *
 * The files of musl, of the guest's layer and of the module come with this package. A shared library the add-on names that the package does not hold (libstdc++, libgcc_s) is
 * in `files`: before a guest starts, the dynamic section of the add-on and of each library of `files` is read, and every library that is needed and that neither the package nor
 * `files` holds rejects, all at once, with an ArmuserError (ERR_ARMUSER_STATE) whose message names each as a path of `files` (`options.files['/usr/lib/libstdc++.so.6']`).
 * Anything that is not the bytes of a little-endian 64-bit ELF file, or whose dynamic section is malformed, rejects with an ArmuserError (ERR_ARMUSER_FORMAT); what the dynamic
 * linker or the add-on's own initialisation refuses rejects with its message (a library it still cannot load, `Error loading shared library NAME: ...`; `Out of memory`, with the
 * `memoryBytes` in force). The guest is ended before the promise rejects, and `unloadAddon` ends it after it resolves.
 *
 * The memory host: the files are the ones given here, the standard streams are `stdout` and `stderr`, there is no network, and the realtime clock is the runtime's at each reading
 * (the monotonic clock and the sleeps are virtual). For another host, several add-ons in one guest, a snapshot or a guest to step (`pump`), use `start` and `restore`.
 */
export function loadAddon(addon: ArrayBuffer | ArrayBufferView, options?: LoadAddonOptions): Promise<any> {
  return loadAddonWith(parts, addon, options);
}

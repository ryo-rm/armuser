// The plain module over a shared memory (armuser_linux_threads.wasm): how the loader tells it from the plain module, the memory it imports, the host
// functions that see private copies of guest memory, and what the session gives the code that attaches workers. Not an entry of the package.

import type { Host } from './host.js';

type Pointer = number | bigint;
type HostImport = (...args: never[]) => number | bigint;

// The largest maximum of a wasm32 memory, which the module declares (--max-memory=4294967296): a shared memory must have a maximum, and the one the
// loader creates is the module's, so a run grows as far on it as on the plain module.
const MAXIMUM_PAGES = 65536;
// The minimum of the memory the module declares is not visible from a WebAssembly.Module; the loader finds it by instantiating over small memories,
// doubling up to this many pages (64 MiB) and then halving the gap. A module that needs more is given this many, and its instantiation then fails
// with the LinkError, which nothing caches.
const PROBE_PAGES_MAX = 1024;
const minimums = new WeakMap<WebAssembly.Module, number>();

/** Whether the module imports its memory as `env.memory`, which only the plain module over a shared memory does. */
export function importsMemory(module: WebAssembly.Module): boolean {
  return WebAssembly.Module.imports(module).some((i) => i.module === 'env' && i.name === 'memory' && i.kind === 'memory');
}

// Whether the module links with a memory of this many pages, which a probe gives no larger maximum than its size, so that nothing is reserved for it.
// Asynchronous, as instantiateShared is: the main thread of a page may refuse to instantiate a large module synchronously.
async function links(module: WebAssembly.Module, imports: WebAssembly.Imports, pages: number): Promise<boolean> {
  const memory = new WebAssembly.Memory({ initial: pages, maximum: pages, shared: true });
  try {
    await WebAssembly.instantiate(module, { ...imports, env: { ...imports.env, memory } });
    return true;
  } catch (e) {
    if (e instanceof WebAssembly.LinkError) return false;
    throw e;
  }
}

// The fewest pages the module links with, once for each compiled module.
async function minimumPages(module: WebAssembly.Module, imports: WebAssembly.Imports): Promise<number> {
  const known = minimums.get(module);
  if (known !== undefined) return known;
  let fail = 0, pass = 1;
  while (!(await links(module, imports, pass))) {
    if (pass >= PROBE_PAGES_MAX) return PROBE_PAGES_MAX;
    [fail, pass] = [pass, Math.min(pass * 2, PROBE_PAGES_MAX)];
  }
  while (pass - fail > 1) {
    const mid = (fail + pass) >>> 1;
    if (await links(module, imports, mid)) pass = mid;
    else fail = mid;
  }
  minimums.set(module, pass);
  return pass;
}

/**
 * An instance of the module over a new shared memory of the module's minimum and maximum. A memory the module does not take (a memory64 module) fails
 * with the LinkError of the instantiation.
 */
export async function instantiateShared(module: WebAssembly.Module, imports: WebAssembly.Imports): Promise<{ instance: WebAssembly.Instance; memory: WebAssembly.Memory }> {
  const memory = new WebAssembly.Memory({ initial: await minimumPages(module, imports), maximum: MAXIMUM_PAGES, shared: true });
  const instance = await WebAssembly.instantiate(module, { ...imports, env: { ...imports.env, memory } });
  return { instance, memory };
}

/**
 * The host functions of the imports that take a buffer of guest memory, for a module over a shared memory. A Web API may refuse a view of a
 * SharedArrayBuffer (crypto.getRandomValues does, in Node too), and another thread may change the bytes during the call, so each function gets a
 * private copy: what the layer hands the host is copied in, and what the host writes is copied back after the call, the bytes the result counts
 * where it counts them (read, readdir, readlink, recvfrom) and the whole buffer otherwise. The plain module keeps its views, which cost nothing.
 */
export function copyingImports(host: Host, heap: () => Uint8Array, address: (v: Pointer) => number): Record<string, HostImport> {
  const copy = (ptr: Pointer, len: Pointer): Uint8Array => {
    const at = address(ptr);
    return heap().slice(at, at + address(len));
  };
  // The host writes into a buffer of len bytes, which goes back to ptr: all of it, or the first `count(result)` bytes.
  const into = <R extends number | bigint>(ptr: Pointer, len: Pointer, call: (buf: Uint8Array) => R, count?: (result: R, len: number) => number): R => {
    const n = address(len), buf = new Uint8Array(n), r = call(buf);
    const back = count ? count(r, n) : n;
    if (back > 0) heap().set(back === n ? buf : buf.subarray(0, back), address(ptr));
    return r;
  };
  const counted = (r: number, n: number): number => (r > 0 ? Math.min(r, n) : 0);
  return {
    armu_host_read: (fd: number, buf: Pointer, n: Pointer) => into(buf, n, (b) => host.read(fd, b), counted),
    armu_host_write: (fd: number, buf: Pointer, n: Pointer) => host.write(fd, copy(buf, n)),
    armu_host_open: (path: Pointer, len: Pointer, flags: number, mode: number) => host.open(copy(path, len), flags, mode),
    armu_host_stat_path: (path: Pointer, len: Pointer, flags: number, out: Pointer) => into(out, 96, (b) => host.stat(copy(path, len), flags, b)),
    armu_host_fstat: (fd: number, out: Pointer) => into(out, 96, (b) => host.fstat(fd, b)),
    armu_host_readdir: (fd: number, buf: Pointer, n: Pointer) => into(buf, n, (b) => host.readdir(fd, b), counted),
    armu_host_random: (buf: Pointer, n: Pointer) => into(buf, n, (b) => host.random(b)),
    armu_host_mkdir: (path: Pointer, len: Pointer, mode: number) => host.mkdir(copy(path, len), mode),
    armu_host_unlink: (path: Pointer, len: Pointer, flags: number) => host.unlink(copy(path, len), flags),
    armu_host_rename: (from: Pointer, fromLen: Pointer, to: Pointer, toLen: Pointer) => host.rename(copy(from, fromLen), copy(to, toLen)),
    armu_host_utimens: (path: Pointer, len: Pointer, flags: number, atime: bigint, mtime: bigint) => host.utimens(copy(path, len), flags, atime, mtime),
    armu_host_readlink: (path: Pointer, len: Pointer, buf: Pointer, n: Pointer) => into(buf, n, (b) => host.readlink(copy(path, len), b), counted),
    armu_host_chmod: (path: Pointer, len: Pointer, flags: number, mode: number) => host.chmod(copy(path, len), flags, mode),
    armu_host_chown: (path: Pointer, len: Pointer, flags: number, uid: number, gid: number) => host.chown(copy(path, len), flags, uid >>> 0, gid >>> 0),
    armu_host_symlink: (target: Pointer, targetLen: Pointer, path: Pointer, len: Pointer) => host.symlink(copy(target, targetLen), copy(path, len)),
    // -38 is ARMU_ERRNO_ENOSYS, as for the plain module: a host without the optional function.
    armu_host_link: (from: Pointer, fromLen: Pointer, to: Pointer, toLen: Pointer) => (host.link ? host.link(copy(from, fromLen), copy(to, toLen)) : -38),
    armu_host_statfs: (path: Pointer, len: Pointer, out: Pointer) => into(out, 96, (b) => host.statfs(copy(path, len), b)),
    armu_host_connect: (kind: number, name: Pointer, len: Pointer) => (host.connect ? host.connect(kind, copy(name, len)) : -38),
    armu_host_sendto: (fd: number, name: Pointer, nameLen: Pointer, buf: Pointer, n: Pointer) => (host.sendto ? host.sendto(fd, copy(name, nameLen), copy(buf, n)) : -38),
    armu_host_recvfrom: (fd: number, name: Pointer, nameLen: Pointer, buf: Pointer, n: Pointer) => {
      const recvfrom = host.recvfrom;
      if (!recvfrom) return -38;
      return into(buf, n, (b) => into(name, nameLen, (nb) => recvfrom(fd, nb, b)), counted);
    },
  };
}

/** The bytes [start, end) of a memory as text. A decoder of the web may refuse a view of a SharedArrayBuffer: that one is copied first. */
export function decodeText(heap: Uint8Array, start: number, end: number): string {
  const bytes = heap.subarray(start, end);
  return new TextDecoder().decode(typeof SharedArrayBuffer === 'function' && heap.buffer instanceof SharedArrayBuffer ? bytes.slice() : bytes);
}

/** What the stepping instance of a module over a shared memory exports that the code attaching workers calls (crates/wasm/src/lib.rs, the worker recipe). */
export interface SharedExports {
  calloc(count: number, size: number): number;
  free(ptr: number): void;
  armu_wasm_linux_worker_run(p: number): number;
  armu_wasm_linux_workers_stop(p: number): void;
  armu_wasm_linux_workers_attached(p: number): number;
  __tls_size: WebAssembly.Global;
  __tls_align: WebAssembly.Global;
}

/**
 * What a session of the module over a shared memory gives the code that attaches workers to it: the compiled module and the shared memory, which a worker
 * instantiates the module over, the handle of the run, which goes to armu_wasm_linux_worker_run, the exports of the stepping instance, the state of
 * the session, read when asked, and what fails it when a worker has damaged the memory of the run: nothing enters the module again.
 */
export interface SharedRun {
  readonly module: WebAssembly.Module;
  readonly memory: WebAssembly.Memory;
  readonly handle: number;
  readonly exports: SharedExports;
  readonly state: () => string;
  readonly fail: () => void;
}

const runs = new WeakMap<object, SharedRun>();

/** Records what a session of the module over a shared memory gives (start and restore). */
export function keepSharedRun(session: object, run: SharedRun): void {
  runs.set(session, run);
}

/** What `session` gives the code that attaches workers, or undefined for a session of another module. */
export function sharedRun(session: object): SharedRun | undefined {
  return runs.get(session);
}

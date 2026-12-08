// The shape of the plain WebAssembly module the package ships (armuser_linux.wasm): it imports only the host table, the page source, the place to write pages to
// and the sink of a core file, and exports only the stepped entry, its memory and its allocator; and its allocator through those exports (crates/wasm/tests/areas.rs
// has the areas on their own).
import { beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { shippedModule } from './module.ts';

interface Allocator {
  memory: WebAssembly.Memory;
  calloc(count: number, size: number): number;
  free(pointer: number): void;
  armu_wasm_compact_reserve(mebibytes: number): number;
  armu_wasm_kept_end(): number;
}

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

// An instance of its own, with imports that answer nothing.
function instance(): Allocator {
  const host = Object.fromEntries(WebAssembly.Module.imports(module).map((i) => [i.name, () => -1]));
  return new WebAssembly.Instance(module, { armuser_host: host }).exports as unknown as Allocator;
}
// Whether every byte is zero, compared natively: the tests look at megabytes.
const allZero = (bytes: Uint8Array): boolean => Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length).equals(Buffer.alloc(bytes.length));
const MiB = 1 << 20, ARG = -4097, NOMEM = -4099;

describe('the shape of the module', () => {
  test('it imports only the host table, the page source of a compact snapshot and its place to write pages to, and the sink and the source of a core file', () => {
    const names = WebAssembly.Module.imports(module).map((i) => `${i.module}.${i.name}:${i.kind}`).sort();
    expect(names).toEqual(['close', 'clock', 'fstat', 'mkdir', 'open', 'random', 'read', 'readdir', 'readlink', 'rename', 'seek', 'sleep', 'stat_path', 'unlink', 'utimens', 'write', 'chmod', 'fchmod', 'chown', 'fchown', 'symlink', 'link', 'ftruncate', 'statfs', 'poll', 'connect', 'connect_status', 'shutdown', 'open_datagram', 'sendto', 'recvfrom']
      .map((f) => `armuser_host.armu_host_${f}:function`).concat('armuser_host.armu_page_source:function', 'armuser_host.armu_swap_out:function', 'armuser_host.armu_core_sink:function', 'armuser_host.armu_core_source:function').sort());
  });

  test('it exports the stepped entry, the connections from outside, the host calls, the compact snapshot, its memory and its allocator, and no global', () => {
    const names = WebAssembly.Module.exports(module).map((e) => `${e.name}:${e.kind}`).sort();
    expect(names).toEqual(['memory:memory', 'calloc:function', 'armu_version:function', 'free:function', 'armu_wasm_compact_reserve:function', 'armu_wasm_kept_end:function',
      ...['block_read', 'set_page_source', 'set_resident_limit', 'set_swap_out', 'page_source_totals'].map((f) => `armu_wasm_linux_${f}:function`), ...['new', 'exec', 'step', 'free', 'message', 'after_restore', 'charged', 'notify', 'drop_code_cache', 'memory_run', 'memory_process', 'memory_mappings', 'memory_mapping_name', 'first_touch_totals', 'first_touch_chain', 'fetch_requests', 'fetch_path',
        'conn_open', 'conn_read', 'conn_write', 'conn_shutdown', 'conn_close',
        'hostcall', 'hostcall_state_ptr', 'hostcall_hold', 'hostcall_resume', 'mem_read', 'mem_write', 'core_write', 'exec_core'].map((f) => `armu_wasm_linux_${f}:function`)].sort());
  });
});

// The allocator keeps pages that memory.grow returned fresh uncleared (they are zero already) and must clear every block it hands out a second time.
describe('calloc without a reserve', () => {
  // A smaller, an equal and a larger request: each must read as zero over its whole size, whether it is the recycled block, a part of it or new pages.
  test.each([100, 3 * MiB, 8 * MiB + 12345])('returns zeroed memory for a block that was freed after it was written, of %d bytes', (size) => {
    const x = instance();
    const first = x.calloc(1, size);
    expect(first).not.toBe(0);
    new Uint8Array(x.memory.buffer, first, size).fill(0xa5);
    x.free(first);
    for (const again of [size / 2 | 0, size, size + 4 * MiB]) {
      const p = x.calloc(1, again);
      expect(p).not.toBe(0);
      const bytes = new Uint8Array(x.memory.buffer, p, again);
      expect(allZero(bytes), `a block of ${again} bytes after one of ${size} was freed`).toBe(true);
      bytes.fill(0x5a);
      x.free(p);
    }
  });

  // The reserve of a compact snapshot (crates/wasm/src/plain.rs, "The areas") is taken before the first block or never: a module that has allocated keeps the
  // allocator it began with, and a run without a reserve has no compact form.
  test('refuses the reserve of the kept area by name once the module has allocated, and does not grow the memory', () => {
    const x = instance();
    x.calloc(1, 100);
    const grown = x.memory.buffer.byteLength;
    expect(x.armu_wasm_compact_reserve(8)).toBe(ARG);
    expect(x.memory.buffer.byteLength).toBe(grown);
    expect(x.armu_wasm_kept_end()).toBe(0);
  });

  test('takes whole pages for a large request (and the header of calloc) and nothing more', () => {
    const x = instance();
    x.free(x.calloc(1, 100));
    const q = x.calloc(1, 3 * MiB) - 16;
    expect(q % 65536).toBe(0);
    expect(x.memory.buffer.byteLength).toBe(q + 3 * MiB + 65536);
  });
});

describe('calloc with a reserve of 64 MiB', () => {
  let x: Allocator, lo: number;
  beforeEach(() => {
    x = instance();
    lo = x.memory.buffer.byteLength;
  });

  test('a reserve of 0 is refused as an argument', () => {
    expect(x.armu_wasm_compact_reserve(0)).toBe(ARG);
  });

  test('a reserve that the memory cannot grow by is refused with NOMEM', () => {
    expect(x.armu_wasm_compact_reserve(0xffffffff)).toBe(NOMEM);
  });

  test('grows the memory by the reserve, once', () => {
    expect(x.armu_wasm_compact_reserve(64)).toBe(0);
    expect(x.memory.buffer.byteLength).toBe(lo + 64 * MiB);
    expect(x.armu_wasm_compact_reserve(8)).toBe(ARG);
  });

  test('serves the first block from the low end of the reserve, after the 16 bytes of its header', () => {
    x.armu_wasm_compact_reserve(64);
    expect(x.calloc(1, 100)).toBe(lo + 16);
  });

  // A walk of allocations and frees from a fixed seed: small blocks and blocks above the size the standard large path begins at.
  test('serves every block of a random walk from the reserve, zeroed, and does not grow the memory', () => {
    x.armu_wasm_compact_reserve(64);
    const blocks: [number, number][] = [];
    let large = 0, state = 12345;
    for (let step = 0; step < 3000; step++) {
      state = (Math.imul(state, 1103515245) + 12345) >>> 0;
      if (blocks.length < 200 && state % 3 !== 0) {
        const size = state % 7 === 0 && large < 16 ? MiB + (state >>> 8) % 4096 : 1 + (state >>> 8) % 3000;
        if (size >= MiB) large++;
        const at = x.calloc(1, size);
        expect(at > lo && at + size <= lo + 64 * MiB, `step ${step}: ${size} bytes at ${at}`).toBe(true);
        const bytes = new Uint8Array(x.memory.buffer, at, size);
        expect(allZero(bytes), `step ${step}`).toBe(true);
        bytes.fill(0xa5);
        blocks.push([at, size]);
      } else if (blocks.length) {
        const [at, size] = blocks.splice((state >>> 8) % blocks.length, 1)[0];
        if (size >= MiB) large--;
        x.free(at);
      }
    }
    expect(x.memory.buffer.byteLength).toBe(lo + 64 * MiB);
  });

  // Not closed: the run has not changed its form.
  test('leaves the kept area open', () => {
    x.armu_wasm_compact_reserve(64);
    x.calloc(1, 100);
    expect(x.armu_wasm_kept_end()).toBe(0);
  });
});

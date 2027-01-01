// The shape of the plain WebAssembly module the package ships (armuser_linux.wasm): it imports only the host table, the page source, the place to write pages to
// and the sink of a core file, and exports only the stepped entry, its memory and its allocator; and its allocator through those exports (crates/wasm/tests/areas.rs
// has the areas on their own).
import { describe, expect } from 'vitest';
import { B_SELF, SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { drive, restore, run, start } from '@armuser/linux';
import { compactPageSource } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { buildGuest, RESERVE } from './snapshot_run.ts';
import { linuxTest as base } from './fixtures.ts';

interface Allocator {
  memory: WebAssembly.Memory;
  calloc(count: number, size: number): number;
  free(pointer: number): void;
  armu_wasm_compact_reserve(mebibytes: number): number;
  armu_wasm_kept_end(): number;
  armu_wasm_linux_new(mib: number, chunk: number, frames: number, exact: number, hostcall: bigint, period: bigint, limit: bigint, devices: number, uid: number, gid: number, cwd: number, groups: number, groupsLength: number, processors: number): number;
  armu_wasm_linux_set_direct_mmap(p: number, enabled: number): number;
  armu_wasm_linux_exec(p: number, elf: number, length: number, strings: number, argc: number, envc: number): number;
  armu_wasm_linux_message(p: number): number;
  armu_wasm_linux_step(p: number, budget: number, out: number): number;
  armu_wasm_linux_pty_master_open_stdio(p: number, rows: number, columns: number): number;
  armu_wasm_linux_pty_master_ended(p: number, master: number, stop: number): number;
  armu_wasm_linux_after_restore(p: number): number;
  armu_wasm_linux_free(p: number): void;
}

// An instance of its own, with imports that answer nothing.
const test = base.extend('instance', ({ module }) => function (write = (_fd: number, _at: number, n: number) => n): Allocator {
  const host = Object.fromEntries(WebAssembly.Module.imports(module).map((i) => [i.name, () => -1]));
  return new WebAssembly.Instance(module, { armuser_host: { ...host, armu_host_write: write, armu_host_clock: () => 0n, armu_host_random: () => 0 } }).exports as unknown as Allocator;
});
// Whether every byte is zero, compared natively: the tests look at megabytes.
const allZero = (bytes: Uint8Array): boolean => Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length).equals(Buffer.alloc(bytes.length));
const MiB = 1 << 20, ARG = -4097, NOMEM = -4099;

function begin(m: Allocator, mib = 32): number {
  const p = m.armu_wasm_linux_new(mib, 0, 0, 0, 0n, 0n, 0n, 0, 0, 0, 0, 0, 0, 1);
  expect(p).not.toBe(0);
  return p;
}

function load(m: Allocator, p: number, elf: Uint8Array, argv = ['guest']): number {
  const args = Buffer.from(argv.join('\0') + '\0');
  const file = m.calloc(1, elf.length), strings = m.calloc(1, args.length), out = m.calloc(1, 64);
  const heap = new Uint8Array(m.memory.buffer);
  heap.set(elf, file);
  heap.set(args, strings);
  expect(m.armu_wasm_linux_exec(p, file, elf.length, strings, argv.length, 0)).toBe(0);
  m.free(strings);
  m.free(file);
  return out;
}

function expectExit(m: Allocator, p: number, out: number): void {
  expect(m.armu_wasm_linux_step(p, 0, out)).toBe(0);
  const outcome = new DataView(m.memory.buffer, out);
  expect([outcome.getUint32(0, true), outcome.getInt32(8, true)]).toEqual([1, 0]);
  m.free(out);
}

function restorePages(x: Allocator, y: Allocator, p: number): void {
  const bytes = Buffer.from(x.memory.buffer);
  y.memory.grow((bytes.length - y.memory.buffer.byteLength) / 65536);
  const restored = Buffer.from(y.memory.buffer);
  restored.fill(0);
  for (let i = 0; i < bytes.length; i += 4096) {
    const page = bytes.subarray(i, i + 4096);
    if (!allZero(page)) restored.set(page, i);
  }
  expect(y.armu_wasm_linux_after_restore(p)).toBe(0);
}

describe('the shape of the module', () => {
  test('it imports only the host table, the page source of a compact snapshot and its place to write pages to, and the sink and the source of a core file', ({ module }) => {
    const names = WebAssembly.Module.imports(module).map((i) => `${i.module}.${i.name}:${i.kind}`).sort();
    expect(names).toEqual(['close', 'clock', 'fstat', 'mkdir', 'open', 'random', 'read', 'readdir', 'readlink', 'rename', 'seek', 'sleep', 'stat_path', 'unlink', 'utimens', 'write', 'chmod', 'fchmod', 'chown', 'fchown', 'symlink', 'link', 'ftruncate', 'statfs', 'poll', 'connect', 'connect_status', 'shutdown', 'open_datagram', 'sendto', 'recvfrom', 'ioctl', 'mappable', 'kill', 'job_change', 'process_exit']
      .map((f) => `armuser_host.armu_host_${f}:function`).concat('armuser_host.armu_page_source:function', 'armuser_host.armu_swap_out:function', 'armuser_host.armu_core_sink:function', 'armuser_host.armu_core_source:function', 'armuser_host.armu_program_source:function').sort());
  });

  test('it exports the stepped entry, the connections from outside, the PTY master, the host calls, the compact snapshot, its memory and its allocator, and no global', ({ module }) => {
    const names = WebAssembly.Module.exports(module).map((e) => `${e.name}:${e.kind}`).sort();
    expect(names).toEqual(['memory:memory', 'calloc:function', 'armu_version:function', 'free:function', 'armu_wasm_compact_reserve:function', 'armu_wasm_kept_end:function',
      ...['set_direct_mmap', 'block_read', 'set_page_source', 'set_resident_limit', 'set_swap_out', 'page_source_totals'].map((f) => `armu_wasm_linux_${f}:function`), ...['new', 'new_with_reported_memory', 'new_with_options', 'exec', 'exec_source', 'exec_path', 'step', 'free', 'message', 'after_restore', 'charged', 'instructions', 'pc', 'replay_limit', 'replay_restore', 'notify', 'send_signal', 'set_wait_for_signal', 'host_failed', 'drop_code_cache', 'memory_run', 'memory_process', 'memory_mappings', 'memory_mapping_name', 'first_touch_totals', 'first_touch_chain', 'fetch_requests', 'fetch_path',
        'conn_open', 'conn_read', 'conn_write', 'conn_shutdown', 'conn_close',
        'install_fd', 'pty_master_open_stdio', 'pty_master_write', 'pty_master_read', 'pty_master_poll', 'pty_master_resize', 'pty_master_close', 'pty_master_getattr', 'pty_master_setattr', 'pty_master_ended',
        'hostcall', 'hostcall_state_ptr', 'hostcall_hold', 'hostcall_resume', 'mem_read', 'mem_write', 'ioctl_read', 'ioctl_write', 'device_mappings', 'core_write', 'exec_core', 'profile_write', 'profile_clear'].map((f) => `armu_wasm_linux_${f}:function`)].sort());
  });
});

test('a valid driver stop ends the run and its master', ({ instance }) => {
  const x = instance(), p = begin(x);
  const out = load(x, p, tinyElf([B_SELF]));
  expect(x.armu_wasm_linux_pty_master_open_stdio(p, 24, 80)).toBe(0);
  expect(x.armu_wasm_linux_pty_master_ended(0, 0, 1)).toBe(-22);
  expect(x.armu_wasm_linux_pty_master_ended(p, 1, 1)).toBe(-9);
  expect(x.armu_wasm_linux_pty_master_ended(p, 0, 2)).toBe(-22);
  expect(x.armu_wasm_linux_pty_master_ended(p, 0, 0)).toBe(0);
  expect(x.armu_wasm_linux_pty_master_ended(p, 0, 1)).toBe(1);
  expect(x.armu_wasm_linux_pty_master_ended(p, 0, 0)).toBe(1);
  expect(x.armu_wasm_linux_step(p, 1000, out)).toBe(0);
  const outcome = new DataView(x.memory.buffer, out);
  expect([outcome.getUint32(0, true), outcome.getUint32(4, true)]).toEqual([3, 3]); // ARMU_LINUX_STOP, ARMU_STOP_HOST
  x.free(out);
  x.armu_wasm_linux_free(p);
});

test('a run reserves space in linear memory only for the part of its budget it uses', ({ instance }) => {
  const x = instance();
  const before = x.memory.buffer.byteLength;
  const p = begin(x, 256);
  expect(x.memory.buffer.byteLength - before).toBeLessThan(16 * MiB);
  x.armu_wasm_linux_free(p);
});

test.for([false, true])('a syscall writing untouched stack pieces with memory growth denied = %s', (full, { threadsModule }) => {
  const maximum = 512;
  const memory = new WebAssembly.Memory({ initial: 64, maximum, shared: true });
  const host = Object.fromEntries(WebAssembly.Module.imports(threadsModule).map(i => [i.name, () => -1]));
  const instance = new WebAssembly.Instance(threadsModule, {
    env: { memory }, armuser_host: { ...host, armu_host_clock: () => 0n, armu_host_random: () => 0 },
  });
  const x = { ...instance.exports, memory } as unknown as Allocator;
  expect(x.armu_wasm_compact_reserve(16)).toBe(0);
  const p = begin(x);
  // uname on successive 64 KiB pieces of the stack (the top 4 MiB) exhausts any spares left by the loader.
  const calls = Array.from({ length: 16 }, (_, i) => [movz(0, 0), movk(0, 480 + i, 1), movz(8, 160), SVC]);
  const out = load(x, p, tinyElf([movz(8, 172), SVC, ...calls.flat(), movz(8, 94), SVC]));
  // Decode the code page before denying growth to the guest.
  expect(x.armu_wasm_linux_step(p, 1, out)).toBe(0);
  expect(new DataView(memory.buffer, out).getUint32(0, true)).toBe(4);
  if (!full) {
    expectExit(x, p, out);
    x.armu_wasm_linux_free(p);
    return;
  }
  memory.grow(maximum - memory.buffer.byteLength / 65536);
  expect(x.armu_wasm_linux_step(p, 0, out)).toBe(0);
  const outcome = new DataView(memory.buffer, out);
  expect([outcome.getUint32(0, true), outcome.getInt32(12, true)]).toEqual([2, 9]); // ARMU_LINUX_SIGNAL, SIGKILL
  const message = Buffer.from(memory.buffer, x.armu_wasm_linux_message(p));
  expect(message.subarray(0, message.indexOf(0)).toString()).toContain('out of memory');
  x.free(out);
  x.armu_wasm_linux_free(p);
});

test('a guest store to an unbooked page is scrubbed before another run can snapshot it, also after page-wise restore', ({ instance }) => {
  const x = instance();
  const p = begin(x);
  const elf = tinyElf([movz(0, 0), movk(0, 192, 1), movz(1, 0xcafe), movk(1, 0x5678, 1), movk(1, 0x4321, 2), movk(1, 0xabcd, 3),
    0xa9000401, movz(1, 0), B_SELF]); // stp x1, x1, [x0]
  const out = load(x, p, elf);
  const marker = Buffer.from('feca78562143cdab'.repeat(2), 'hex');
  let at = -1;
  for (let step = 0; step < 8 && at < 0; step++) {
    expect(x.armu_wasm_linux_step(p, 1000, out)).toBe(0);
    at = Buffer.from(x.memory.buffer).indexOf(marker);
  }
  expect(at).toBeGreaterThan(0);
  const y = instance();
  restorePages(x, y, p);
  const peer = begin(y);
  y.armu_wasm_linux_free(p);
  expect(Buffer.from(y.memory.buffer).subarray(at, at + marker.length)).toEqual(Buffer.alloc(marker.length));
  y.armu_wasm_linux_free(peer);
  x.armu_wasm_linux_free(p);
  expect(Buffer.from(x.memory.buffer).subarray(at, at + marker.length)).toEqual(marker);
  const next = begin(x, 8);
  expect(Buffer.from(x.memory.buffer).subarray(at, at + marker.length)).toEqual(Buffer.alloc(marker.length));
  x.armu_wasm_linux_free(next);
});

const directTest = test.extend('elf', ({ tempDir, runChild }) => buildGuest(tempDir, runChild, 'direct_mmap'));

directTest('a forked direct mapping survives page-wise restore and its backing is scrubbed on reuse', ({ instance, elf }) => {
  const writes: number[] = [];
  const x = instance((_fd, at, n) => { writes.push(at); return n; });
  const before = x.memory.buffer.byteLength;
  const p = begin(x);
  expect(x.armu_wasm_linux_set_direct_mmap(p, 1)).toBe(0);
  const out = load(x, p, elf);
  for (let i = 0; i < 100 && writes.length < 4; i++) expect(x.armu_wasm_linux_step(p, 100, out)).toBe(0);
  const contents = (m: Allocator) => writes.map((at) => new Uint8Array(m.memory.buffer)[at]);
  expect(contents(x)).toEqual([41, 41, 73, 73]);
  expect(x.memory.buffer.byteLength - before).toBeLessThan(32 * MiB);
  const y = instance();
  restorePages(x, y, p);
  for (const m of [x, y]) {
    expect(contents(m)).toEqual([41, 41, 73, 73]);
    expectExit(m, p, out);
    expect(contents(m)).toEqual([41, 41, 0, 0]);
    m.armu_wasm_linux_free(p);
    const next = begin(m);
    expect(contents(m)).toEqual([0, 0, 0, 0]);
    expectExit(m, next, load(m, next, elf, ['guest', 'cleared']));
    m.armu_wasm_linux_free(next);
  }
});

directTest('a compact restore fetches the parent and child copies of a direct mapping', async ({ loaded, elf }) => {
  const writes: number[] = [];
  const host = memoryHost({ stdout: (bytes) => writes.push(...bytes) });
  using session = await start({ ...loaded, host, elf, argv: ['/guest'], directMmap: true, memoryBytes: 32 * MiB, compactReserveBytes: RESERVE });
  for (let i = 0; i < 100 && writes.length < 4; i++) expect(session.step(100).kind).toBe('yield');
  expect(writes).toEqual([41, 41, 73, 73]);
  const compact = session.compactSnapshot();
  session.free();
  using back = await restore({ ...loaded, host: memoryHost(), snapshot: compact, pageSource: compactPageSource(compact) });
  await expect(drive(back)).resolves.toEqual({ kind: 'exit', code: 0 });
});

directTest.for([
  { mode: 'exec', name: 'exec clears both mapped and released pages' },
  { mode: 'move', name: 'mremap preserves the moved bytes and munmap allows zeroed reuse' },
])('$name', async ({ mode }, { module, elf }) => {
  const fs = new MemoryFs();
  fs.add('/guest', 'file', { mode: 0o755, bytes: elf });
  await expect(run({ module, elf, argv: ['/guest', mode], memoryBytes: 32 * MiB, directMmap: true, host: memoryHost({ fs }) }))
    .resolves.toEqual({ kind: 'exit', code: 0 });
});

test('a host write spanning two backing pieces leaves no copy in a later snapshot', ({ instance }) => {
  let buffer = 0;
  const x = instance((_fd, at, n) => { buffer = at; return n; });
  const p = begin(x), peer = begin(x);
  const elf = tinyElf([
    movz(1, 0xfff8), movk(1, 0x1ff, 1), movz(2, 0xcafe), movk(2, 0x5678, 1), movk(2, 0x4321, 2), movk(2, 0xabcd, 3),
    0xa9000822, 0xa9030822, movz(0, 1), movz(2, 64), movz(8, 64), SVC, B_SELF,  // stp at x1 and x1 + 48; write(1, x1, 64)
  ]);
  const out = load(x, p, elf);
  for (let step = 0; step < 8 && buffer === 0; step++) expect(x.armu_wasm_linux_step(p, 1000, out)).toBe(0);
  expect(buffer).toBeGreaterThan(0);
  x.armu_wasm_linux_free(p);
  const marker = Buffer.from('feca78562143cdab', 'hex');
  expect(Buffer.from(x.memory.buffer, buffer, 64).includes(marker)).toBe(false);
  x.armu_wasm_linux_free(peer);
});

// The allocator keeps pages that memory.grow returned fresh uncleared (they are zero already) and must clear every block it hands out a second time.
describe('calloc without a reserve', () => {
  // A smaller, an equal and a larger request: each must read as zero over its whole size, whether it is the recycled block, a part of it or new pages.
  test.for([100, 3 * MiB, 8 * MiB + 12345])('returns zeroed memory for a block that was freed after it was written, of %d bytes', (size, { instance }) => {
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
  test('refuses the reserve of the kept area by name once the module has allocated, and does not grow the memory', ({ instance }) => {
    const x = instance();
    x.calloc(1, 100);
    const grown = x.memory.buffer.byteLength;
    expect(x.armu_wasm_compact_reserve(8)).toBe(ARG);
    expect(x.memory.buffer.byteLength).toBe(grown);
    expect(x.armu_wasm_kept_end()).toBe(0);
  });

  test('takes whole pages for a large request (and the header of calloc) and nothing more', ({ instance }) => {
    const x = instance();
    x.free(x.calloc(1, 100));
    const q = x.calloc(1, 3 * MiB) - 16;
    expect(q % 65536).toBe(0);
    expect(x.memory.buffer.byteLength).toBe(q + 3 * MiB + 65536);
  });
});

describe('calloc with a reserve of 64 MiB', () => {
  const allocatorTest = test.extend('allocator', ({ instance }) => {
    const x = instance();
    const lo = x.memory.buffer.byteLength;
    return { x, lo };
  });

  allocatorTest('a reserve of 0 is refused as an argument', ({ allocator: { x } }) => {
    expect(x.armu_wasm_compact_reserve(0)).toBe(ARG);
  });

  allocatorTest('a reserve that the memory cannot grow by is refused with NOMEM', ({ allocator: { x } }) => {
    expect(x.armu_wasm_compact_reserve(0xffffffff)).toBe(NOMEM);
  });

  allocatorTest('grows the memory by the reserve, once', ({ allocator: { x, lo } }) => {
    expect(x.armu_wasm_compact_reserve(64)).toBe(0);
    expect(x.memory.buffer.byteLength).toBe(lo + 64 * MiB);
    expect(x.armu_wasm_compact_reserve(8)).toBe(ARG);
  });

  allocatorTest('serves the first block from the low end of the reserve, after the 16 bytes of its header', ({ allocator: { x, lo } }) => {
    x.armu_wasm_compact_reserve(64);
    expect(x.calloc(1, 100)).toBe(lo + 16);
  });

  // A walk of allocations and frees from a fixed seed: small blocks and blocks above the size the standard large path begins at.
  allocatorTest('serves every block of a random walk from the reserve, zeroed, and does not grow the memory', ({ allocator: { x, lo } }) => {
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
  allocatorTest('leaves the kept area open', ({ allocator: { x } }) => {
    x.armu_wasm_compact_reserve(64);
    x.calloc(1, 100);
    expect(x.armu_wasm_kept_end()).toBe(0);
  });
});

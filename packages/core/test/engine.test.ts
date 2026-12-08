// The memory of an engine through the loader: mapped pages, a direct region and its executable ranges, the protection object, the decoded code it
// keeps, and the memory of the module that the engines share.
import { afterEach, beforeAll, beforeEach, describe, expect, test, vi } from 'vitest';
import { loadCore, type Core, type Engine } from '@armuser/core';
import { ADD_X0_X1_3, CODE, RWX, SVC_123, moduleBytes, words } from './module.ts';

let core: Core, engine: Engine;
beforeAll(async () => { core = await loadCore({ module: moduleBytes() }); });
beforeEach(() => { engine = core.newEngine(); });
afterEach(() => engine.free());

const unmapped = { name: 'ArmuserError', code: 'ERR_ARMUSER_UNMAPPED' };
const noMemory = { name: 'ArmuserError', code: 'ERR_ARMUSER_NOMEM' };

describe('mapped memory', () => {
  test('a write to a direct region is read back', () => {
    engine.mapDirect(CODE, 65536n, RWX);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    expect(engine.read(CODE, 8)).toEqual(words(ADD_X0_X1_3, SVC_123));
  });

  test('write copies an input view of module memory even when its transfer buffer grows the module', async () => {
    const fresh = await loadCore({ module: moduleBytes() });
    const target = fresh.newEngine();
    try {
      const length = 65536;
      target.map(CODE, length, { read: true, write: true });
      const input = Buffer.from(fresh.memory.buffer, 0, length);
      const expected = new Uint8Array(input);
      target.write(CODE, input);
      expect(input.byteLength).toBe(0);
      expect(target.read(CODE, length)).toEqual(expected);
    } finally {
      target.free();
    }
  });

  test('a read of an address that is not mapped is ERR_ARMUSER_UNMAPPED, with a message that says so', () => {
    expect(() => engine.read(0x10000n, 8)).toThrow(expect.objectContaining({ ...unmapped, message: expect.stringMatching(/not mapped/) }));
  });

  test('protect changes the protection of mapped pages', () => {
    engine.map(0x10000n, 4096n, { read: true, write: true });
    expect(() => engine.protect(0x10000n, 4096n, {})).not.toThrow();
  });

  test('protect of pages that are not mapped is ERR_ARMUSER_UNMAPPED', () => {
    expect(() => engine.protect(0x20000n, 4096n, {})).toThrow(expect.objectContaining(unmapped));
  });

  test('a second direct region is a RangeError', () => {
    engine.mapDirect(CODE, 4096n, { read: true });
    expect(() => engine.mapDirect(CODE, 8192n, { read: true })).toThrow(RangeError);
  });

  // The engine owns only memory the allocator gave: the memory of the module, a wasm32 one that can grow to 4 GiB, really grew by the 2 GiB of the pages.
  // A fresh core, as the allocator serves blocks from the memory the engines of the earlier tests gave back.
  test('a request for 2 GiB is granted with the memory grown by 2 GiB', async () => {
    const fresh = await loadCore({ module: moduleBytes() });
    const loaded = fresh.memory.buffer.byteLength, target = fresh.newEngine();
    target.map(0x100000000n, 0x80000000n, { read: true, write: true });
    expect(fresh.memory.buffer.byteLength - loaded).toBeGreaterThanOrEqual(0x80000000);
    target.free();
  });

  // The module of the package is a wasm32 one, which counts sizes in 32 bits: the block is never a wrapped, smaller one.
  test.each([2n ** 32n - 4096n, 2n ** 32n - 16n, 2n ** 32n])('a direct region of %d bytes is refused with ERR_ARMUSER_NOMEM and takes nothing near 4 GiB', (size) => {
    const before = core.memory.buffer.byteLength;
    expect(() => engine.mapDirect(CODE, size, { read: true, write: true })).toThrow(expect.objectContaining(noMemory));
    expect(core.memory.buffer.byteLength - before).toBeLessThan(2 ** 28);
  });
});

describe('the protection object of map, protect and mapDirect', () => {
  const calls = {
    map: (p: never) => engine.map(0x10000n, 4096n, p),
    protect: (p: never) => engine.protect(0x10000n, 4096n, p),
    mapDirect: (p: never) => engine.mapDirect(CODE, 65536n, p),
  };
  const bad = [['a number', 3], ['a member it does not know', { read: true, wirte: true }], ['a value that is no boolean', { read: 1 }], ['undefined', undefined]] as const;

  describe.each(Object.keys(calls) as (keyof typeof calls)[])('%s', (name) => {
    test.each(bad)('%s is a TypeError', (_, protection) => {
      expect(() => calls[name](protection as never)).toThrow(TypeError);
    });
  });

  test('an empty object is no access at all', () => {
    expect(() => engine.map(0x10000n, 4096n, {})).not.toThrow();
  });
});

describe('a direct region mapped without execute', () => {
  let cpu: ReturnType<Engine['newCpu']>;
  const runAt = (pc: bigint) => {
    cpu.state.pc = pc;
    return cpu.run();
  };
  const fetchFault = (addr: bigint) => expect.objectContaining({ kind: 'fault', fault: 'fetch', protection: true, addr });

  beforeEach(() => {
    engine.mapDirect(CODE, 65536n, { read: true, write: true });
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    engine.write(CODE + 0x1000n, words(ADD_X0_X1_3, SVC_123));
    cpu = engine.newCpu();
  });

  test('a fetch is a fault of kind fetch with protection, and the text of the event says why', () => {
    expect(runAt(CODE)).toEqual(fetchFault(CODE));
    expect(cpu.eventText()).toBe('instruction fetch from a non-executable region');
  });

  test('regionSetExec makes the pages of a range executable and no other page', () => {
    engine.regionSetExec(CODE, 4096n, true);
    expect(runAt(CODE)).toEqual({ kind: 'syscall', imm: 0x123 });
    expect(runAt(CODE + 0x1000n)).toEqual(fetchFault(CODE + 0x1000n));
  });

  test('regionSetExec with false takes the permission back', () => {
    engine.regionSetExec(CODE, 4096n, true);
    engine.regionSetExec(CODE, 4096n, false);
    expect(runAt(CODE)).toEqual(fetchFault(CODE));
  });

  test('regionSetExec outside the region is ERR_ARMUSER_UNMAPPED', () => {
    expect(() => engine.regionSetExec(CODE + 0x10000n, 4096n, true)).toThrow(expect.objectContaining(unmapped));
  });

  test('regionSetExec of an address that is not page-aligned is a RangeError', () => {
    expect(() => engine.regionSetExec(CODE + 4n, 4096n, true)).toThrow(RangeError);
  });
});

// 1024 adds, of which the first four, a branch, the last add and the svc run: the first and the last chunk of the page.
describe('codeChunkInsns', () => {
  const code = words(...Array.from({ length: 1024 }, (_, k) => (k === 4 ? 0x140003fa : k === 1023 ? 0xd4000001 : 0x91000400)));
  // The bytes an engine with the option holds for the decoded code after the run.
  function held(options?: { codeChunkInsns?: number }): number {
    const chunked = core.newEngine(options);
    try {
      chunked.mapDirect(CODE, 65536n, RWX);
      chunked.write(CODE, code);
      const cpu = chunked.newCpu();
      cpu.state.pc = CODE;
      cpu.run();
      return chunked.codeCacheBytes;
    } finally {
      chunked.free();
    }
  }

  test('by default an engine keeps the decoded code of a whole page: 32 bytes for each of its 1024 words', () => {
    const whole = held();
    expect(whole).toBeGreaterThanOrEqual(32 * 1024);
    expect(whole).toBeLessThanOrEqual(32 * 1024 + 128);
  });

  test.each([0, 1024])('%d is whole pages, as the default', (insns) => {
    expect(held({ codeChunkInsns: insns })).toBe(held());
  });

  test.each([32, 64, 128, 256, 512])('with chunks of %d words it keeps the two chunks that ran, and less than a whole page', (insns) => {
    const bytes = held({ codeChunkInsns: insns });
    expect(bytes).toBeGreaterThanOrEqual(2 * 32 * insns);
    expect(bytes).toBeLessThanOrEqual(32 * 1024 + 1024);
  });

  test.each([1, 16, 48, 2048, 32.5, 2 ** 32 + 32, NaN])('%d is a RangeError', (insns) => {
    expect(() => core.newEngine({ codeChunkInsns: insns })).toThrow(RangeError);
  });

  test('codeInvalidate drops the decoded code of the range', () => {
    engine.mapDirect(CODE, 65536n, RWX);
    engine.write(CODE, code);
    const cpu = engine.newCpu();
    cpu.state.pc = CODE;
    cpu.run();
    engine.codeInvalidate(CODE, 4096n);
    expect(engine.codeCacheBytes).toBe(0);
  });
});

describe('the memory of the module', () => {
  test('failed engine allocations leave enough space to reuse a freed engine', async () => {
    const fresh = await loadCore({ module: moduleBytes() });
    fresh.newEngine().free();
    vi.spyOn(fresh.memory, 'grow').mockImplementation(() => { throw new RangeError('memory is full'); });
    const features = 1n << 524288n;   // the feature set needs more than one 64 KiB Wasm page
    for (let i = 0; i < 1400; i++) expect(() => fresh.newEngine({ features })).toThrow(expect.objectContaining(noMemory));
    fresh.newEngine().free();
  });

  function engines(n: number): void {
    for (let i = 0; i < n; i++) {
      const one = core.newEngine();
      one.mapDirect(CODE, 65536n, { read: true, execute: true });
      one.map(0x10000n, 8192n, { read: true });
      one.newCpu();
      one.free();
    }
  }

  test('is freed and reused: fifty engines made and freed in turn do not grow it', () => {
    engines(3);
    const settled = core.memory.buffer.byteLength;
    engines(50);
    expect(core.memory.buffer.byteLength).toBe(settled);
  });

  test('a direct region the core refuses gives its block back: a thousand refusals of 1 MiB do not grow it', () => {
    expect(() => engine.mapDirect(0x1000n, 0x100001n, { read: true })).toThrow(RangeError);
    const settled = core.memory.buffer.byteLength;
    for (let i = 0; i < 1000; i++) expect(() => engine.mapDirect(0x1000n, 0x100001n, { read: true })).toThrow(RangeError);
    expect(core.memory.buffer.byteLength).toBe(settled);
  });
});

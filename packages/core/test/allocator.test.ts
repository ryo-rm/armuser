// The calloc and free the loader gives the module: freed blocks serve later requests of any smaller size, and neighbours that are free serve a larger one.
import { afterEach, describe, expect, test, vi } from 'vitest';
import { loadCore, type Core } from '@armuser/core';
import { moduleBytes } from './module.ts';

type Calloc = (n: number, size: number) => number;
type Free = (p: number) => void;

// The core, with the calloc and free of the import object the loader instantiates the module with.
async function loadWithImports(): Promise<{ core: Core; calloc: Calloc; free: Free }> {
  const instantiate = WebAssembly.instantiate;
  let env: WebAssembly.ModuleImports | undefined;
  const spy = vi.spyOn(WebAssembly, 'instantiate').mockImplementation(((m: WebAssembly.Module, imports: WebAssembly.Imports) => {
    env = imports.env;
    return instantiate(m, imports);
  }) as typeof WebAssembly.instantiate);
  try {
    const core = await loadCore({ module: moduleBytes() });
    return { core, calloc: env!.calloc as Calloc, free: env!.free as Free };
  } finally {
    spy.mockRestore();
  }
}

afterEach(() => vi.restoreAllMocks());

describe('the allocator of the module', () => {
  // Each map takes the 4 KiB of its page and replaces the description of the address space with one a range larger. Measured on wasm32: 10,000 maps
  // grow the memory by 1,947 MiB when freed blocks are kept by exact size, and by 41 MiB (39 MiB of them the pages) when they are reused.
  test('10,000 single pages mapped at scattered addresses grow the memory by less than their pages and 8 MiB', { timeout: 60_000 }, async () => {
    const core = await loadCore({ module: moduleBytes() });
    const engine = core.newEngine(), before = core.memory.buffer.byteLength;
    for (let i = 0; i < 10_000; i++) engine.map(0x100000000n + BigInt(i) * 0x2000n, 4096n, { read: true, write: true });
    expect(core.memory.buffer.byteLength - before).toBeLessThan(10_000 * 4096 + 8 * 1048576);
    engine.free();
  });

  test('blocks are zeroed, aligned to 16, apart from each other and keep their contents while others are freed and taken again', { timeout: 60_000 }, async () => {
    const { core, calloc, free } = await loadWithImports();
    const live = new Map<number, { size: number; fill: number }>();
    const bytes = (p: number, n: number): Uint8Array => new Uint8Array(core.memory.buffer, p, n);
    let seed = 1;
    const random = (n: number): number => { seed = (seed * 1103515245 + 12345) >>> 0; return seed % n; };
    const zeros = new Uint8Array(20000);
    for (let round = 0; round < 3000; round++) {
      if (live.size > 0 && random(3) === 0) {
        const keys = [...live.keys()], p = keys[random(keys.length)];
        free(p);
        live.delete(p);
        continue;
      }
      const size = 1 + random(random(4) === 0 ? 20000 : 300), p = calloc(1, size) >>> 0;
      expect(p).not.toBe(0);
      expect(p % 16).toBe(0);
      expect(Buffer.compare(bytes(p, size), zeros.subarray(0, size))).toBe(0);
      const fill = 1 + random(255);
      bytes(p, size).fill(fill);
      live.set(p, { size, fill });
    }
    // Blocks apart from each other, each with the bytes written into it.
    const sorted = [...live].sort(([p], [q]) => p - q);
    sorted.forEach(([p, { size, fill }], i) => {
      if (i + 1 < sorted.length) expect(p + size).toBeLessThanOrEqual(sorted[i + 1][0]);
      expect(Buffer.compare(bytes(p, size), new Uint8Array(size).fill(fill))).toBe(0);
    });
  });

  test('a freed block serves a smaller request, and two freed neighbours serve one of their joint size, without growing the memory', async () => {
    const { core, calloc, free } = await loadWithImports();
    const a = calloc(1, 1 << 20), b = calloc(1, 1 << 20), keep = calloc(1, 16);
    const grown = core.memory.buffer.byteLength;
    free(a);
    const small = calloc(1, 1000);
    expect(small).toBe(a);
    free(small);
    free(b);
    expect(calloc(1, 2 << 20)).toBe(a);
    expect(core.memory.buffer.byteLength).toBe(grown);
    free(keep);
  });

  test('calloc of a product that is not a safe size is 0, and free of 0 or of a pointer it did not give does nothing', async () => {
    const { calloc, free } = await loadWithImports();
    expect(calloc(0x7fffffff, 0x7fffffff)).toBe(0);
    expect(() => { free(0); free(12345); }).not.toThrow();
  });
});

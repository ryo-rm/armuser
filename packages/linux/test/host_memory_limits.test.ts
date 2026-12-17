// The limits of the memory host: the size of a file, the range of its clocks and the work of a listing.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';

const EFBIG = 27;
const enc = (s: string) => new TextEncoder().encode(s);
const sizeOf = (h: ReturnType<typeof memoryHost>, fd: number) => {
  const out = new Uint8Array(64);
  expect(h.fstat(fd, out)).toBe(0);
  return new DataView(out.buffer).getBigUint64(8, true);
};

describe('the memory host', () => {
  describe('a file that would be too large', () => {
    const test = base.extend('file', () => {
      const h = memoryHost();
      return { h, fd: h.open(enc('/f'), 2 | 0o100, 0o644) };
    });

    test('ftruncate to a size it cannot allocate is EFBIG, not an exception', ({ file: { h, fd } }) => { expect(h.ftruncate(fd, 2n ** 31n)).toBe(-EFBIG); });
    test('a write that would grow the file past that size is EFBIG', ({ file: { h, fd } }) => {
      const past = (1n << 30n) + 4096n;
      expect(h.seek(fd, past, 0)).toBe(past);
      expect(h.write(fd, Buffer.from('X'))).toBe(-EFBIG);
    });
    test('a write that crosses the limit writes nothing and allocates nothing', ({ file: { h, fd } }) => {
      h.seek(fd, (1n << 30n) - 1n, 0);
      expect(h.write(fd, Buffer.from('XY'))).toBe(-EFBIG);
      expect(sizeOf(h, fd)).toBe(0n);
    });
  });

  describe('its clocks when a guest sleeps past the largest time', () => {
    const last = 2n ** 63n - 1n;
    const test = base.extend('h', () => {
      const h = memoryHost();
      for (let i = 0; i < 3; i++) expect(h.sleep!(last)).toBe(0);
      return h;
    });

    test('realtime stands at the largest time and never reads a negative one', ({ h }) => {
      const real = h.clock(0);
      expect(real > 0n && real <= last).toBe(true);
    });
    test('monotonic stands at the largest time and never reads a negative one', ({ h }) => {
      const mono = h.clock(1);
      expect(mono > 0n && mono <= last).toBe(true);
    });
    test('the clock does not go back', ({ h }) => {
      const mono = h.clock(1);
      expect(h.clock(1) >= mono).toBe(true);
    });
  });

  // Work is counted in steps over the entries of a directory, not in time: a listing walks them once, and a stat of the directory not at all. The steps are
  // counted by the iterators of Map that the file system walks, which are wrapped for the duration of one synchronous call.
  describe('a directory of 20000 entries', () => {
    const count = 20000;
    const keys = ['entries', 'keys', 'values', Symbol.iterator] as const;
    type Iterators = Record<PropertyKey, (this: Map<unknown, unknown>, ...a: unknown[]) => Iterator<unknown>>;
    const iterators = Map.prototype as unknown as Iterators;
    // The steps that `work` takes over the entries of any Map.
    const stepsOf = (work: () => void): number => {
      let steps = 0;
      const originals = keys.map((key) => iterators[key]!);
      keys.forEach((key, i) => {
        iterators[key] = function counted(this: Map<unknown, unknown>, ...a: unknown[]) {
          const it = originals[i]!.apply(this, a);
          return { next: () => { const r = it.next(); if (!r.done) steps++; return r; }, [Symbol.iterator]() { return this; } };
        };
      });
      try { work(); } finally { keys.forEach((key, i) => { iterators[key] = originals[i]!; }); }
      return steps;
    };
    const test = base.extend('h', () => {
      const mem = new MemoryFs();
      for (let i = 0; i < count; i++) mem.add(`/n${String(i).padStart(5, '0')}`, i % 100 === 0 ? 'dir' : 'file');
      return memoryHost({ fs: mem });
    });

    test('a stat of it does no work that grows with its size, and counts its subdirectories', ({ h }) => {
      const b = new Uint8Array(64);
      let answer = -1;
      const steps = stepsOf(() => { answer = h.stat(enc('/'), 0, b); });
      expect(answer).toBe(0);
      expect(new DataView(b.buffer).getUint32(44, true)).toBe(2 + count / 100);
      expect(steps).toBe(0);
    });
    test('a listing of it lists every entry, in work that grows with its size', ({ h }) => {
      const fd = h.open(enc('/'), 0o40000, 0), buffer = new Uint8Array(4096);
      let listed = 0;
      const steps = stepsOf(() => { for (let n; (n = h.readdir(fd, buffer)) > 0;) for (let at = 0; at < n; listed++) at += 11 + new DataView(buffer.buffer).getUint16(at + 8, true); });
      expect(listed).toBe(count);
      expect(steps).toBeGreaterThanOrEqual(count);   // the count sees the walk
      expect(steps).toBeLessThanOrEqual(2 * count);
    });
  });
});

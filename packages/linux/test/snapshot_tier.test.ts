// The codec of most tests stores a page as it is, so that the bytes held are exact.
import { describe, expect, test } from 'vitest';
import { drive, FETCH_FIRST, restore, start } from '@armuser/linux';
import { compactPageSource, pageTier, type PageCodec } from '@armuser/linux/snapshot';
import { linuxTest } from './fixtures.ts';
import { RESERVE, guestOptions, memoryHosts, sinks, stepUntil, text } from './snapshot_run.ts';

const PAGE = 4096;
// What a page held as it is counts against the budget: its bytes and the allowance for its index.
const HELD = PAGE + 384 + 64;
const plain: PageCodec = { compress: (page) => page, decompress: (bytes, into) => into.set(bytes) };
const filled = (byte: number): Uint8Array => new Uint8Array(PAGE).fill(byte);
/** Pseudo-random bytes from a seed: nothing for a compressor to find. */
function noise(seed: number, length = PAGE): Uint8Array {
  let x = seed | 1;
  return Uint8Array.from({ length }, () => { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; return x >>> 24; });
}
function numbered() {
  const asked: string[] = [];
  const source = (block: number, page: number, count: number) => {
    const out = new Uint8Array(count * PAGE);
    for (let k = 0; k < count; k++) {
      asked.push(`${block}:${page + k}`);
      out.fill((page + k + 1) & 255, k * PAGE, (k + 1) * PAGE);
    }
    return out;
  };
  return { source, asked };
}
function place() {
  const held = new Map<string, Uint8Array>(), written: string[] = [];
  return {
    held, written,
    write(block: number, page: number, bytes: Uint8Array) { written.push(`${block}:${page}`); held.set(`${block}:${page}`, bytes.slice()); return true; },
    read(block: number, page: number): Uint8Array | typeof FETCH_FIRST { return held.get(`${block}:${page}`)!; },
  };
}
// Pages of zeros but for their first bytes, all of one FNV-1a hash, which is what a guest can compute to fill one bucket of the index: blocks of
// 8 bytes that take the hash from one state to the same next one, found by search, then every choice of them.
function sameHash(count: number): Uint8Array[] {
  const step = (h: number, bytes: Uint8Array) => bytes.reduce((s, b) => Math.imul(s ^ b, 0x01000193) >>> 0, h);
  const pairs: [Uint8Array, Uint8Array][] = [];
  let state = 0x811c9dc5, seed = 1;
  while (1 << pairs.length < count) {
    const seen = new Map<number, Uint8Array>();
    for (;;) {
      const block = noise((seed += 2), 8), next = step(state, block), other = seen.get(next);
      if (other && !other.every((b, i) => b === block[i])) {
        pairs.push([other, block]);
        state = next;
        break;
      }
      seen.set(next, block);
    }
  }
  return Array.from({ length: count }, (_, n) => {
    const page = new Uint8Array(PAGE);
    pairs.forEach((pair, i) => page.set(pair[(n >> i) & 1], 8 * i));
    return page;
  });
}
const read = (tier: ReturnType<typeof pageTier>, block: number, page: number, count = 1) => (tier.pageSource(block, page, count) as Uint8Array).slice();

describe('pageTier', () => {
  test('gives a page it took back as it was, without asking the page source', () => {
    const { source, asked } = numbered();
    const tier = pageTier({ source, budgetBytes: 1 << 20 });
    const pages = [noise(1), filled(7), Uint8Array.from({ length: PAGE }, (_, i) => 'the quick brown fox '.charCodeAt(i % 20))];
    pages.forEach((bytes, i) => expect(tier.swapOut(3, i, 1, bytes)).toBe(true));
    expect(read(tier, 3, 0, 3)).toEqual(Uint8Array.from(pages.flatMap((p) => [...p])));
    expect(asked).toEqual([]);
  });

  test.each([
    ['literals and matches of every length', Uint8Array.from({ length: PAGE }, (_, i) => (i < 300 ? noise(5, 300)[i] : i < 900 ? 0 : noise(9, 20)[i % 20]))],
    ['a run that ends the page', Uint8Array.from({ length: PAGE }, (_, i) => (i < 8 ? i : 9))],
    ['noise', noise(11)],
    ['one byte that is not zero, the last', Uint8Array.from({ length: PAGE }, (_, i) => (i === PAGE - 1 ? 1 : 0))],
  ])('its own codec gives back a page of %s', (_, bytes) => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 1 << 20 });
    tier.swapOut(0, 0, 1, bytes);
    expect(read(tier, 0, 0)).toEqual(bytes);
  });

  test('its own codec holds a repetitive page in a fraction of its size', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 1 << 20 });
    tier.swapOut(0, 0, 1, filled(5));
    expect(tier.totals().bytes).toBeLessThan(384 + 64 + 64);
  });

  test('asks the page source for a page once, and holds its copy', () => {
    const { source, asked } = numbered();
    const tier = pageTier({ source, budgetBytes: 1 << 20, codec: plain });
    expect(read(tier, 0, 4, 2)).toEqual(Uint8Array.from([...filled(5), ...filled(6)]));
    expect(read(tier, 0, 4, 2)).toEqual(Uint8Array.from([...filled(5), ...filled(6)]));
    expect(asked).toEqual(['0:4', '0:5']);
  });

  test('passes on that the page source does not have a page at hand', () => {
    const tier = pageTier({ source: () => FETCH_FIRST, budgetBytes: 1 << 20 });
    expect(tier.pageSource(0, 0, 1)).toBe(FETCH_FIRST);
    expect(tier.totals().pages).toBe(0);
  });

  test('holds a page of zeros in no bytes but those of its index', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 64, codec: plain });
    expect(tier.swapOut(0, 0, 1, filled(0))).toBe(true);
    expect(tier.totals()).toMatchObject({ pages: 1, bytes: 64 });
    expect(read(tier, 0, 0)).toEqual(filled(0));
  });

  test('holds equal pages once, until none of them is left', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 1 << 20, codec: plain });
    for (const page of [0, 1, 2]) tier.swapOut(0, page, 1, filled(8));
    expect(tier.totals()).toMatchObject({ pages: 3, bytes: HELD + 2 * 64 });
    tier.swapOut(0, 0, 1, filled(9));
    tier.swapOut(0, 1, 1, filled(9));
    expect(tier.totals().bytes).toBe(2 * HELD + 64);
    expect(read(tier, 0, 2)).toEqual(filled(8));
    tier.swapOut(0, 2, 1, filled(9));
    expect(tier.totals().bytes).toBe(HELD + 2 * 64);
  });

  test('holds pages of one hash apart past a few, so that pages a guest chose cost no more than others', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 1 << 20, codec: plain });
    const pages = sameHash(10);
    pages.forEach((bytes, i) => expect(tier.swapOut(0, i, 1, bytes)).toBe(true));
    expect(tier.totals().bytes).toBe(10 * HELD);
    tier.swapOut(0, 10, 1, pages[0]);
    expect(tier.totals().bytes).toBe(10 * HELD + 64);
    tier.swapOut(0, 11, 1, pages[9]);
    expect(tier.totals().bytes).toBe(11 * HELD + 64);
    expect([...pages, pages[0], pages[9]].map((_, i) => read(tier, 0, i))).toEqual([...pages, pages[0], pages[9]]);
    for (let i = 0; i < 12; i++) tier.swapOut(0, i, 1, filled(0));
    expect(tier.totals()).toMatchObject({ pages: 12, bytes: 12 * 64 });
  });

  test('holds nothing of a page it refuses, an older one it took included', () => {
    const asked: string[] = [];
    const tier = pageTier({ source: (block, page) => { asked.push(`${block}:${page}`); return filled(0); }, budgetBytes: HELD, codec: { compress: (page) => (page[0] === 2 ? noise(1, 2 * PAGE) : page), decompress: plain.decompress } });
    expect(tier.swapOut(1, 5, 1, filled(3))).toBe(true);
    expect(tier.swapOut(1, 5, 1, filled(2))).toBe(false);
    expect(tier.totals()).toMatchObject({ pages: 0, bytes: 0 });
    read(tier, 1, 5);
    expect(asked).toEqual(['1:5']);
  });

  test('refuses a page it has no room for and no place outside, and keeps what it has', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 2 * HELD, codec: plain });
    expect([1, 2, 3].map((n) => tier.swapOut(0, n, 1, filled(n)))).toEqual([true, true, false]);
    expect(tier.totals()).toMatchObject({ pages: 2, bytes: 2 * HELD });
    expect([read(tier, 0, 1), read(tier, 0, 2)]).toEqual([filled(1), filled(2)]);
  });

  test('gives up copies of the page source, the least recently used first, before it writes outside', () => {
    const { source, asked } = numbered(), outside = place();
    const tier = pageTier({ source, budgetBytes: 3 * HELD, codec: plain, outside });
    read(tier, 0, 0);
    read(tier, 0, 1);
    read(tier, 0, 0);
    tier.swapOut(1, 0, 1, filled(100));
    tier.swapOut(1, 1, 1, filled(101));
    expect(outside.written).toEqual([]);
    asked.length = 0;
    read(tier, 0, 0);
    expect(asked).toEqual([]);
    read(tier, 0, 1);
    expect(asked).toEqual(['0:1']);
  });

  test('writes the pages it took outside, the oldest first, and reads them back from there', () => {
    const { source, asked } = numbered(), outside = place();
    const tier = pageTier({ source, budgetBytes: 2 * HELD, codec: plain, outside });
    for (const n of [1, 2, 3, 4]) expect(tier.swapOut(0, n, 1, filled(n))).toBe(true);
    expect(outside.written).toEqual(['0:1', '0:2']);
    expect([1, 2, 3, 4].map((n) => read(tier, 0, n))).toEqual([1, 2, 3, 4].map(filled));
    expect(asked).toEqual([]);
    expect(tier.totals().bytes).toBeLessThanOrEqual(2 * HELD);
    expect(tier.totals().outsideReads).toBeGreaterThanOrEqual(2);
  });

  test('gives the newer contents of a page whose older ones are outside', () => {
    const outside = place();
    const tier = pageTier({ source: numbered().source, budgetBytes: HELD, codec: plain, outside });
    tier.swapOut(0, 0, 1, filled(1));
    tier.swapOut(0, 1, 1, filled(2));
    tier.swapOut(0, 0, 1, filled(3));
    tier.swapOut(0, 2, 1, filled(4));
    expect(read(tier, 0, 0)).toEqual(filled(3));
  });

  test('writes a page outside when it cannot hold it at all', () => {
    const outside = place();
    const tier = pageTier({ source: numbered().source, budgetBytes: 0, codec: plain, outside });
    expect(tier.swapOut(0, 0, 1, filled(1))).toBe(true);
    expect(outside.written).toEqual(['0:0']);
    expect(read(tier, 0, 0)).toEqual(filled(1));
  });

  test('refuses a page when the place outside takes none, and keeps what it has', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: HELD, codec: plain, outside: { write: () => false, read: () => FETCH_FIRST } });
    expect([tier.swapOut(0, 0, 1, filled(1)), tier.swapOut(0, 1, 1, filled(2))]).toEqual([true, false]);
    expect(read(tier, 0, 0)).toEqual(filled(1));
  });

  test('passes on that the place outside does not have a page at hand', () => {
    const outside = place();
    let atHand = false;
    const tier = pageTier({ source: numbered().source, budgetBytes: 0, codec: plain, outside: { write: outside.write, read: (b, p) => (atHand ? outside.read(b, p) : FETCH_FIRST) } });
    tier.swapOut(0, 0, 1, filled(1));
    expect(tier.pageSource(0, 0, 1)).toBe(FETCH_FIRST);
    atHand = true;
    expect(read(tier, 0, 0)).toEqual(filled(1));
  });

  test('reads a budget that is a function at every page it takes, and spills what no longer fits', () => {
    const outside = place();
    let budget = 4 * HELD;
    const tier = pageTier({ source: numbered().source, budgetBytes: () => budget, codec: plain, outside });
    for (const n of [1, 2, 3, 4]) tier.swapOut(0, n, 1, filled(n));
    expect(outside.written).toEqual([]);
    budget = 2 * HELD;
    tier.swapOut(0, 5, 1, filled(5));
    expect(outside.written).toEqual(['0:1', '0:2', '0:3']);
    expect(tier.totals().bytes).toBe(2 * HELD);
  });

  test.each([
    ['cut short', (bytes: Uint8Array) => bytes.slice(0, bytes.length >> 1)],
    ['gone', () => new Uint8Array(0)],
    ['lost', () => undefined as never],
    ['changed', (bytes: Uint8Array) => bytes.map((b, i) => (i === 1 ? b ^ 1 : b))],
  ])('names the page whose bytes outside are %s', (_, damage) => {
    const outside = place();
    const tier = pageTier({ source: numbered().source, budgetBytes: 0, outside: { write: outside.write, read: (b, p) => damage(outside.held.get(`${b}:${p}`)!) } });
    tier.swapOut(2, 7, 1, noise(3));
    expect(() => tier.pageSource(2, 7, 1)).toThrow('block 2, page 7');
  });

  test('gives the place outside arrays that are its to keep', () => {
    const held = new Map<number, Uint8Array>();
    const tier = pageTier({ source: numbered().source, budgetBytes: 0, outside: { write: (_, page, bytes) => { held.set(page, bytes); return true; }, read: (_, page) => held.get(page)! } });
    tier.swapOut(0, 0, 1, noise(1));
    tier.swapOut(0, 1, 1, noise(2));
    expect(read(tier, 0, 0)).toEqual(noise(1));
    expect(read(tier, 0, 1)).toEqual(noise(2));
  });

  test('gives up what it holds when the budget shrinks below one page', () => {
    const outside = place();
    let budget = 4 * HELD;
    const tier = pageTier({ source: numbered().source, budgetBytes: () => budget, codec: plain, outside });
    for (const n of [1, 2, 3, 4]) tier.swapOut(0, n, 1, filled(n));
    budget = 0;
    tier.swapOut(0, 5, 1, filled(5));
    expect(tier.totals()).toMatchObject({ pages: 0, bytes: 0 });
    expect([1, 2, 3, 4, 5].map((n) => read(tier, 0, n))).toEqual([1, 2, 3, 4, 5].map(filled));
  });

  test('counts its index against the budget, so that pages which compress to little do not grow it without bound', () => {
    const tier = pageTier({ source: numbered().source, budgetBytes: 1 << 16 });
    const page = new Uint8Array(PAGE);
    let taken = 0;
    for (; taken < 1000; taken++) {
      new DataView(page.buffer).setUint32(0, taken + 1);
      if (!tier.swapOut(0, taken, 1, page)) break;
    }
    expect(taken).toBeLessThan((1 << 16) / 300);
    expect(tier.totals().bytes).toBeLessThanOrEqual(1 << 16);
  });

  // The layer asks its page source for written pages only: the recipe of README.md for a snapshot of a run with a tier.
  test('takes back in a new tier the pages that were read from another', () => {
    const outside = place(), first = pageTier({ source: numbered().source, budgetBytes: 2 * HELD, codec: plain, outside });
    for (const n of [1, 2, 3, 4]) first.swapOut(9, n, 1, filled(n));
    const stored = [1, 2, 3, 4].map((n) => [n, read(first, 9, n)] as const);
    const second = pageTier({ source: () => { throw new RangeError('not a block of the source'); }, budgetBytes: 2 * HELD, codec: plain, outside: place() });
    for (const [n, bytes] of stored) expect(second.swapOut(9, n, 1, bytes)).toBe(true);
    expect([1, 2, 3, 4].map((n) => read(second, 9, n))).toEqual([1, 2, 3, 4].map(filled));
  });

  test('refuses options it cannot use', () => {
    const source = numbered().source;
    expect(() => pageTier({ source: undefined as never, budgetBytes: 0 })).toThrow(TypeError);
    expect(() => pageTier({ source, budgetBytes: -1 })).toThrow(RangeError);
    expect(() => pageTier({ source, budgetBytes: 0, codec: {} as never })).toThrow(TypeError);
    expect(() => pageTier({ source, budgetBytes: 0, outside: {} as never })).toThrow(TypeError);
  });
});

// `store` of guests/snapshot.c stores to 768 pages, 3 MiB, and reads them back: three times the resident limit here. The pages hold 100 different
// bytes, so that equal ones are held once.
linuxTest('a run under a resident limit writes its pages to the tier and reads them back, and spills what the budget does not hold', async ({ loaded, snapshotElf }) => {
  const first = sinks();
  using live = await start(guestOptions(loaded, snapshotElf, memoryHosts()(first.io), 'store', { compactReserveBytes: RESERVE }));
  expect(live.step(2).kind).toBe('yield');
  const compact = live.compactSnapshot();
  const outside = place(), budget = 1 << 10;
  const tier = pageTier({ source: compactPageSource(compact), budgetBytes: budget, outside });
  const after = sinks();
  using resumed = await restore({ ...loaded, host: memoryHosts()(after.io), snapshot: { format: compact.format, head: compact.head }, pageSource: tier.pageSource, swapOut: tier.swapOut, residentLimitBytes: 1 << 20 });
  expect(await drive(resumed)).toEqual({ kind: 'exit', code: 0 });
  expect(text(after.out)).toContain('sum 37696\n');
  expect(tier.totals().bytes).toBeLessThanOrEqual(budget);
  expect(tier.totals().outsideWrites).toBeGreaterThan(0);
  expect(resumed.pageSourceTotals()).toMatchObject({ swapOutFailures: 0 });
  expect(resumed.pageSourceTotals()!.residentPeakBytes).toBeLessThan(2 << 20);
});

linuxTest('a yield for a write that failed is charged what the step ran, so a budget still lasts to the end of the run', async ({ loaded, snapshotElf }) => {
  using live = await start(guestOptions(loaded, snapshotElf, memoryHosts()(sinks().io), 'store', { compactReserveBytes: RESERVE }));
  expect(live.step(2).kind).toBe('yield');
  const compact = live.compactSnapshot(), after = sinks();
  using resumed = await restore({ ...loaded, host: memoryHosts()(after.io), snapshot: { format: compact.format, head: compact.head }, pageSource: compactPageSource(compact), swapOut: () => false, residentLimitBytes: 1 << 20 });
  expect(await drive(resumed, { budget: 1 << 25 })).toEqual({ kind: 'exit', code: 0 });
  expect(resumed.pageSourceTotals()!.swapOutFailures).toBeGreaterThan(0);
  expect(text(after.out)).toContain('sum 37696\n');
});

// `reread` of guests/snapshot.c changes one page, then twelve times stores to 768 other pages and changes the first again: it is written out and
// read back in every round, more rounds than drive lets a run ask for the same pages without progress.
linuxTest('a page written again after fetchPages brought it is fetched again, not answered with what was brought before', async ({ loaded, snapshotElf }) => {
  const first = sinks();
  using live = await start(guestOptions(loaded, snapshotElf, memoryHosts()(first.io), 'reread', { compactReserveBytes: RESERVE }));
  stepUntil(live, first.out, 'start\n');
  const compact = live.compactSnapshot();
  // What read answers from at once is only what fetchPages brought last.
  const far = place(), near = new Map<string, Uint8Array>();
  const outside = {
    write: (block: number, page: number, bytes: Uint8Array) => { near.delete(`${block}:${page}`); return far.write(block, page, bytes); },
    read: (block: number, page: number) => near.get(`${block}:${page}`) ?? FETCH_FIRST,
  };
  const tier = pageTier({ source: compactPageSource(compact), budgetBytes: 0, outside }), after = sinks();
  using resumed = await restore({
    ...loaded, host: memoryHosts()(after.io), snapshot: { format: compact.format, head: compact.head }, pageSource: tier.pageSource, swapOut: tier.swapOut, residentLimitBytes: 1 << 20,
    fetchPages: async (block, page, count) => {
      near.clear();
      for (let i = 0; i < count; i++) {
        const bytes = far.held.get(`${block}:${page + i}`);
        if (bytes) near.set(`${block}:${page + i}`, bytes);
      }
      return tier.pageSource(block, page, count) as Uint8Array;
    },
  });
  expect(await drive(resumed)).toEqual({ kind: 'exit', code: 0 });
  expect(text(after.out)).toBe('value 13\n');
});

linuxTest('a fetchPages may answer a round with what the tier gives', async ({ loaded, snapshotElf }) => {
  const first = sinks();
  using live = await start(guestOptions(loaded, snapshotElf, memoryHosts()(first.io), 'gather', { compactReserveBytes: RESERVE }));
  stepUntil(live, first.out, 'start\n');
  const compact = live.compactSnapshot(), tier = pageTier({ source: compactPageSource(compact), budgetBytes: 0 }), after = sinks();
  using resumed = await restore({
    ...loaded, host: memoryHosts()(after.io), snapshot: { format: compact.format, head: compact.head },
    fetchPages: async (block, page, count) => tier.pageSource(block, page, count) as Uint8Array,
  });
  expect(await drive(resumed)).toEqual({ kind: 'exit', code: 0 });
  expect(text(after.out)).toBe('abcdefgh');
});

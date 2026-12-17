// The guest pages of a compact snapshot read asynchronously (compactFetchPages), and stored as files whose parts a reader fetches by name into a bounded
// cache (writeSnapshotParts, readSnapshotParts), over synthetic heads: no module, no runtime.
import { deflateRawSync, inflateRawSync } from 'node:zlib';
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import type { CompactSnapshot } from '@armuser/linux';
import { COMPACT_FORMAT, compactFetchPages, compactPageSource, readSnapshotParts, writeSnapshotParts, type WritePartsOptions } from '@armuser/linux/snapshot';

const PAGE = 4096, GROUP_PAGES = 4, GROUP_BYTES = GROUP_PAGES * PAGE;
const signal = new AbortController().signal;
const values = (bytes: Uint8Array): number[] => [...new Set(bytes)];
const deferred = <T>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => { resolve = res; });
  return { promise, resolve };
};

// A compact head of one block of 64 pages in groups of 4, listing the groups `listed` with the bytes of `stored[i]` each (coding 0 when it is the 4
// pages, 1 when it is a raw deflate stream of them). Every byte of the pages of the i-th listed group is i + 1, so a page says which group it came from.
function snapshot(listed = [0, 5, 9], { deflated = [] }: { deflated?: number[] } = {}): CompactSnapshot {
  const pages = listed.map((_, i) => new Uint8Array(GROUP_BYTES).fill(i + 1));
  const stored = pages.map((p, i) => (deflated.includes(i) ? deflateRawSync(p) : p));
  const B = 1, N = listed.length, size = 96 + 4 * B + 24 * N, head = new Uint8Array(size), v = new DataView(head.buffer);
  head.set(new TextEncoder().encode(COMPACT_FORMAT));
  v.setBigUint64(48, 4096n, true);
  v.setBigUint64(56, 65536n, true);
  v.setBigUint64(64, BigInt(size), true);
  v.setBigUint64(72, BigInt(stored.reduce((a, s) => a + s.length, 0)), true);
  [GROUP_PAGES, B, 0, N].forEach((x, i) => v.setUint32(80 + 4 * i, x, true));
  v.setUint32(96, 64, true);
  let offset = 0;
  listed.forEach((group, i) => {
    const at = 96 + 4 + 24 * i;
    v.setUint32(at + 4, group, true);
    v.setBigUint64(at + 8, BigInt(offset), true);
    v.setUint32(at + 16, stored[i].length, true);
    v.setUint32(at + 20, deflated.includes(i) ? 1 : 0, true);
    offset += stored[i].length;
  });
  const groups = new Uint8Array(offset);
  stored.reduce((at, s) => { groups.set(s, at); return at + s.length; }, 0);
  return { format: COMPACT_FORMAT, head, groups };
}

describe('compactFetchPages', () => {
  const sTest = test
    .extend('s', () => snapshot())
    .extend('asked', () => [] as [number, number][])
    .extend('read', ({ asked, s }) => async (offset: number, length: number) => { asked.push([offset, length]); return s.groups.slice(offset, offset + length); });

  sTest('reads the group that the pages lie in', async ({ s, read, asked }) => {
    const fetchPages = compactFetchPages({ head: s.head, groups: read });
    expect(values(await fetchPages(0, 21, 2, signal))).toEqual([2]);
    expect(asked).toEqual([[GROUP_BYTES, GROUP_BYTES]]);
  });

  sTest('reads nothing for a page in no group, which is zero', async ({ s, read, asked }) => {
    const fetchPages = compactFetchPages({ head: s.head, groups: read });
    expect(values(await fetchPages(0, 40, 1, signal))).toEqual([0]);
    expect(asked).toEqual([]);
  });

  sTest('reads the groups of a range across groups, and leaves the pages of no group zero', async ({ s, read, asked }) => {
    const across = await compactFetchPages({ head: s.head, groups: read })(0, 22, 16, signal);
    expect([across[0], across[2 * PAGE], across[15 * PAGE]]).toEqual([2, 0, 3]);   // pages 22 and 37 are of two groups, page 24 of none
    expect(asked).toHaveLength(2);
  });

  sTest('gives the pages that the synchronous page source gives, for every page', async ({ s, read }) => {
    const fetchPages = compactFetchPages({ head: s.head, groups: read }), source = compactPageSource(s);
    for (let page = 0; page < 64; page += 16) expect(await fetchPages(0, page, 16, signal)).toEqual((source(0, page, 16) as Uint8Array).slice());
  });

  sTest('rejects with the rejection of groups', async ({ s }) => {
    await expect(compactFetchPages({ head: s.head, groups: async () => { throw new Error('the store said 500'); } })(0, 0, 1, signal)).rejects.toThrow('the store said 500');
  });

  sTest('rejects with a TypeError when groups returns the wrong length', async ({ s }) => {
    await expect(compactFetchPages({ head: s.head, groups: async () => new Uint8Array(3) })(0, 0, 1, signal)).rejects.toThrow(TypeError);
  });

  sTest('rejects with a RangeError for a page outside the block', async ({ s }) => {
    await expect(compactFetchPages({ head: s.head, groups: async () => new Uint8Array(0) })(0, 63, 2, signal)).rejects.toThrow(RangeError);
  });

  sTest('refuses a head that is too short with ERR_ARMUSER_FORMAT', ({ s }) => {
    expect(() => compactFetchPages({ head: s.head.subarray(0, 50), groups: async () => new Uint8Array(0) })).toThrow(expect.objectContaining({ name: 'ArmuserError', code: 'ERR_ARMUSER_FORMAT' }));
  });

  sTest('refuses groups that is not a function with a TypeError', ({ s }) => {
    expect(() => compactFetchPages({ head: s.head, groups: s.groups as never })).toThrow(TypeError);
  });

  describe('over a snapshot with a deflated group', () => {
    const deflatedTest = sTest.extend('s', () => snapshot([0, 5, 9], { deflated: [1] }));

    deflatedTest('refuses it by name without inflate', ({ s, read }) => {
      expect(() => compactFetchPages({ head: s.head, groups: read })).toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/inflate/) }));
    });

    deflatedTest('inflates it with inflate, which may return a promise', async ({ s, read }) => {
      const fetchPages = compactFetchPages({ head: s.head, groups: read }, { inflate: async (bytes, size) => inflateRawSync(bytes, { maxOutputLength: size }) });
      expect(values(await fetchPages(0, 20, 4, signal))).toEqual([2]);
      expect(values(await fetchPages(0, 36, 1, signal))).toEqual([3]);
    });
  });
});

// The files of a stored snapshot in memory, and a fetchFile over them that records what it was asked.
async function stored(s: CompactSnapshot, options?: WritePartsOptions) {
  const files = new Map<string, Uint8Array>();
  await writeSnapshotParts(s, (name, bytes) => { files.set(name, bytes.slice()); }, options);
  const asked: string[] = [];
  const fetchFile = async (name: string): Promise<Uint8Array> => {
    asked.push(name);
    const file = files.get(name);
    if (!file) throw new Error(`${name}: 404`);
    return file.slice();
  };
  return { files, asked, fetchFile };
}

describe('writeSnapshotParts', () => {
  const sTest = test.extend('s', () => snapshot());

  sTest('writes the head, the order and the groups in parts of partBytes', async ({ s }) => {
    const { files } = await stored(s, { partBytes: 10000 });
    expect([...files.keys()]).toEqual(['head.bin', 'order.bin', 'part-0.bin', 'part-1.bin', 'part-2.bin', 'part-3.bin', 'part-4.bin']);
    expect(files.get('head.bin')).toEqual(s.head);
    expect([...files.values()].slice(2).map((p) => p.length)).toEqual([10000, 10000, 10000, 10000, 3 * GROUP_BYTES - 40000]);
  });

  sTest('stores first the groups a run touched first, in that order', async ({ s }) => {
    // The run read the third group, then the first: given as their offsets in the groups, as the groups function of compactPageSource is called with them.
    const { files } = await stored(s, { partBytes: GROUP_BYTES, firstTouched: [2 * GROUP_BYTES, 0, 2 * GROUP_BYTES] });
    expect([files.get('part-0.bin')![0], files.get('part-1.bin')![0], files.get('part-2.bin')![0]]).toEqual([3, 1, 2]);
  });

  sTest('rejects with a RangeError for a first-touched offset that begins no group', async ({ s }) => {
    await expect(writeSnapshotParts(s, () => {}, { firstTouched: [5] })).rejects.toThrow(RangeError);
  });

  sTest('rejects with a RangeError for a partBytes of 0', async ({ s }) => {
    await expect(writeSnapshotParts(s, () => {}, { partBytes: 0 })).rejects.toThrow(RangeError);
  });
});

describe('readSnapshotParts', () => {
  const sTest = test.extend('s', () => snapshot());

  sTest('fetches only the head and the order, and gives the head of the snapshot', async ({ s }) => {
    const { asked, fetchFile } = await stored(s, { partBytes: 10000 });
    const r = await readSnapshotParts(fetchFile);
    expect(asked).toEqual(['head.bin', 'order.bin']);
    expect(r.snapshot.format).toBe(COMPACT_FORMAT);
    expect(r.snapshot.head).toEqual(s.head);
  });

  sTest('reads back the pages that compactPageSource gives', async ({ s }) => {
    const { fetchFile } = await stored(s, { partBytes: 10000 });
    const r = await readSnapshotParts(fetchFile), source = compactPageSource(s);
    for (let page = 0; page < 64; page += 4) expect(await r.fetchPages(0, page, 4, signal), `pages from ${page}`).toEqual((source(0, page, 4) as Uint8Array).slice());
  });

  sTest('fetches the parts in the order the groups were stored in', async ({ s }) => {
    const { asked, fetchFile } = await stored(s, { partBytes: GROUP_BYTES, firstTouched: [2 * GROUP_BYTES, 0, 2 * GROUP_BYTES] });
    const r = await readSnapshotParts(fetchFile);
    expect(values(await r.fetchPages(0, 36, 1, signal))).toEqual([3]);
    expect(asked.at(-1)).toBe('part-0.bin');
    expect(values(await r.fetchPages(0, 0, 1, signal))).toEqual([1]);
    expect(asked.at(-1)).toBe('part-1.bin');
  });

  sTest('makes one fetch for a part asked twice at once', async ({ s }) => {
    const { asked, fetchFile } = await stored(s, { partBytes: GROUP_BYTES });
    const gate = deferred<void>();
    const r = await readSnapshotParts(async (name) => { if (name.startsWith('part-')) await gate.promise; return fetchFile(name); });
    const both = Promise.all([r.fetchPages(0, 0, 1, signal), r.fetchPages(0, 1, 1, signal)]);
    gate.resolve();
    await both;
    expect(asked.filter((n) => n.startsWith('part-'))).toEqual(['part-0.bin']);
  });

  sTest('keeps cachedParts parts, the least recently used given up first', async ({ s }) => {
    const { asked, fetchFile } = await stored(s, { partBytes: GROUP_BYTES });
    const r = await readSnapshotParts(fetchFile, { cachedParts: 2 });
    const parts = () => asked.filter((n) => n.startsWith('part-'));
    await r.fetchPages(0, 0, 1, signal);    // 0
    await r.fetchPages(0, 20, 1, signal);   // 0 1
    await r.fetchPages(0, 2, 1, signal);    // 1 0
    await r.fetchPages(0, 36, 1, signal);   // 0 2: part 1 is given up
    await r.fetchPages(0, 3, 1, signal);
    expect(parts()).toEqual(['part-0.bin', 'part-1.bin', 'part-2.bin']);
    await r.fetchPages(0, 21, 1, signal);
    expect(parts()).toEqual(['part-0.bin', 'part-1.bin', 'part-2.bin', 'part-1.bin']);
  });

  sTest('rejects with a RangeError for cachedParts of 0', async ({ s }) => {
    const { fetchFile } = await stored(s);
    await expect(readSnapshotParts(fetchFile, { cachedParts: 0 })).rejects.toThrow(RangeError);
  });

  describe('a part that fails', () => {
    const storedPartsTest = sTest.extend('storedParts', async ({ s }) => {
      const { files, asked, fetchFile } = await stored(s, { partBytes: GROUP_BYTES });
      const good = files.get('part-1.bin')!;
      return { files, asked, fetchFile, good };
    });

    storedPartsTest('fails the pages with its rejection', async ({ storedParts: { files, fetchFile } }) => {
      files.delete('part-1.bin');
      const r = await readSnapshotParts(fetchFile);
      await expect(r.fetchPages(0, 20, 1, signal)).rejects.toThrow(/part-1\.bin: 404/);
    });

    storedPartsTest('with the wrong length fails the pages with ERR_ARMUSER_FORMAT', async ({ storedParts: { files, good, fetchFile } }) => {
      files.set('part-1.bin', good.subarray(1));
      const r = await readSnapshotParts(fetchFile);
      await expect(r.fetchPages(0, 20, 1, signal)).rejects.toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(/part-1\.bin holds 16383 bytes/) }));
    });

    storedPartsTest.for([
      ['missing', /404/],
      ['of the wrong length', /part-1\.bin/],
    ] as const)('%s is not held: the next read fetches it again', async ([damage, failure], { storedParts: { fetchFile, files, good, asked } }) => {
      if (damage === 'missing') files.delete('part-1.bin');
      else files.set('part-1.bin', good.subarray(1));
      const r = await readSnapshotParts(fetchFile);
      await expect(r.fetchPages(0, 20, 1, signal)).rejects.toThrow(failure);
      files.set('part-1.bin', good);
      expect(values(await r.fetchPages(0, 20, 1, signal))).toEqual([2]);
      expect(asked.filter((n) => n === 'part-1.bin')).toHaveLength(2);
    });
  });

  describe('an order file that is not of the head', () => {
    sTest.for([
      ['cut short', (order: Uint8Array) => order.subarray(0, order.length - 4)],
      ['with its first bytes zeroed', (order: Uint8Array) => Uint8Array.from(order).fill(0, 0, 8)],
      ['with an entry repeated', (order: Uint8Array) => { const o = order.slice(); o.set(o.subarray(24, 28), 28); return o; }],
    ] as const)('is refused by name when it is %s', async ([_, damage], { s }) => {
      const { files, fetchFile } = await stored(s);
      files.set('order.bin', damage(files.get('order.bin')!));
      await expect(readSnapshotParts(fetchFile)).rejects.toThrow(expect.objectContaining({ name: 'ArmuserError', code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(/order/) }));
    });
  });
});

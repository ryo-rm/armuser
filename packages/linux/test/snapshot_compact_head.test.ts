// The compact snapshot of a run in the format 'compact-1' (include/armuser/linux.h, "Compact snapshot and the page source"): the head that a restore needs at
// once, the groups that only the page source reads, and what compactPageSource and restore do with a head that is not one. Both snapshots are taken from
// the run of guests/snapshot.c with the writer of the session, and the fields are read from them as `compactSnapshot` of @armuser/linux documents them.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { restore, start, type CompactSnapshot } from '@armuser/linux';
import { compactPageSource } from '@armuser/linux/snapshot';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { PAGE, RESERVE, compactOptions, guestOptions, HEADER, fields, hex, indexOf, memoryHosts, sinks, stepUntil } from './snapshot_run.ts';

const { inflate } = compactOptions;
// What a page source answers when it has the pages: the bytes (it answers FETCH_FIRST only for a source that holds a part).
const bytesOf = (answer: ReturnType<ReturnType<typeof compactPageSource>>): Uint8Array => answer as Uint8Array;

const test = base
  .extend('compactOf', ({ loaded, snapshotElf: elf }) => async function (options: Parameters<import('@armuser/linux').Session['compactSnapshot']>[0]) {
    const first = sinks();
    using session = await start(guestOptions(loaded, elf, memoryHosts()(first.io), 'lines', { compactReserveBytes: RESERVE }));
    stepUntil(session, first.out, 'got two\n');
    return { whole: session.snapshot(), compact: session.compactSnapshot(options) };
  })
  .extend('snapshotPair', async ({ compactOf }) => {
    const { compact: deflated, whole: wholeOfDeflated } = await compactOf(compactOptions);
    return { deflated, wholeOfDeflated };
  })
  .extend('plain', async ({ compactOf }) => (await compactOf({ groupPages: 16 })).compact);

describe('the head of a compact snapshot with deflated groups of four pages', () => {
  test('is of the format compact-1, named in its first 16 bytes padded with zeros', ({ snapshotPair: { deflated } }) => {
    expect(deflated.format).toBe('compact-1');
    expect(new TextDecoder().decode(deflated.head.subarray(0, 16))).toBe('compact-1\0\0\0\0\0\0\0');
  });

  test('holds the fingerprint of the build in bytes 16 to 48', ({ snapshotPair: { deflated }, loaded }) => {
    expect(hex(deflated.head.subarray(16, 48))).toBe(loaded.fingerprint);
  });

  test('holds the handle of the run', ({ snapshotPair: { deflated, wholeOfDeflated } }) => {
    expect(fields(deflated).handle).toBe(BigInt(wholeOfDeflated.handle));
  });

  test('holds its own length and the length of the groups', ({ snapshotPair: { deflated } }) => {
    const f = fields(deflated);
    expect(f.headBytes).toBe(BigInt(deflated.head.length));
    expect(f.groupsBytes).toBe(BigInt(deflated.groups.length));
  });

  test('holds the size of a group in pages as it was asked for', ({ snapshotPair: { deflated } }) => {
    expect(fields(deflated).groupPages).toBe(4);
  });

  test('has the length that its counts make', ({ snapshotPair: { deflated } }) => {
    const f = fields(deflated);
    expect(deflated.head.length).toBe(HEADER + 4 * f.blocks + 4 * f.kept + 24 * f.entries + PAGE * f.kept);
  });

  test('keeps whole pages of the wasm memory, as many as its kept pages say', ({ snapshotPair: { deflated } }) => {
    const f = fields(deflated);
    expect(f.keptBytes % 65536n).toBe(0n);
    expect(f.kept).toBeGreaterThan(0);
  });

  test('lists its kept pages in ascending order inside the kept memory', ({ snapshotPair: { deflated } }) => {
    const f = fields(deflated);
    expect(f.keptPages).toEqual([...f.keptPages].sort((a, b) => a - b));
    expect(new Set(f.keptPages).size).toBe(f.kept);
    expect(f.keptPages.at(-1)).toBeLessThan(Number(f.keptBytes) / PAGE);
  });

  test('indexes its groups in ascending order by block and group, each inside its block', ({ snapshotPair: { deflated } }) => {
    const f = fields(deflated), index = indexOf(deflated);
    expect(index.length).toBeGreaterThan(1);
    const key = (e: { block: number; group: number }) => e.block * 2 ** 32 + e.group;
    for (const e of index) {
      expect(e.block).toBeLessThan(f.blocks);
      expect(e.group * 4).toBeLessThan(f.blockPages[e.block]);
    }
    index.slice(1).forEach((e, i) => expect(key(e)).toBeGreaterThan(key(index[i])));
  });

  test('indexes groups that follow each other in the groups string and end where it ends', ({ snapshotPair: { deflated } }) => {
    const index = indexOf(deflated);
    expect(index[0].offset).toBe(0);
    index.slice(1).forEach((e, i) => expect(e.offset).toBe(index[i].offset + index[i].length));
    const last = index.at(-1)!;
    expect(last.offset + last.length).toBe(deflated.groups.length);
  });

  test('codes a group as its pages (0) or as a raw deflate stream (1) that is shorter than its pages', ({ snapshotPair: { deflated } }) => {
    const index = indexOf(deflated);
    expect(new Set(index.map((e) => e.coding))).toContain(1);
    expect(index.every((e) => e.coding === 0 || e.coding === 1)).toBe(true);
    expect(index.filter((e) => e.coding === 1).every((e) => e.length < 4 * PAGE)).toBe(true);
    expect(index.filter((e) => e.coding === 0).every((e) => e.length % PAGE === 0)).toBe(true);
  });
});

describe('the head of a compact snapshot without deflate, in groups of 16 pages', () => {
  test('codes every group as its pages', ({ plain }) => {
    const index = indexOf(plain);
    expect(index.map((e) => e.coding)).toEqual(index.map(() => 0));
  });

  test('stores each group as whole pages, at most 16, and all of them in the groups string', ({ plain }) => {
    const index = indexOf(plain);
    for (const e of index) {
      expect(e.length % PAGE).toBe(0);
      expect(e.length).toBeLessThanOrEqual(16 * PAGE);
    }
    expect(index.reduce((sum, e) => sum + e.length, 0)).toBe(plain.groups.length);
  });

  test('is read by compactPageSource without an inflate option', ({ plain }) => {
    const e = indexOf(plain)[0], read = compactPageSource(plain);
    expect(Buffer.from(bytesOf(read(e.block, e.group * 16, 1)))).toEqual(Buffer.from(plain.groups.subarray(e.offset, e.offset + PAGE)));
  });
});

describe('the page source of a compact snapshot', () => {
  const sourceTest = test
    .extend('source', ({ snapshotPair: { deflated } }) => (snapshot: CompactSnapshot = deflated) => { const read = compactPageSource(snapshot, { inflate }); return (block: number, page: number, count: number) => bytesOf(read(block, page, count)); })
    .extend('first', ({ snapshotPair: { deflated } }) => (coding: number, snapshot: CompactSnapshot = deflated) => indexOf(snapshot).find((e) => e.coding === coding)!);

  sourceTest('answers a page of a group stored as its pages with the bytes of the groups string', ({ first, plain, source }) => {
    const e = first(0, plain);
    expect(Buffer.from(source(plain)(e.block, e.group * 16, 1))).toEqual(Buffer.from(plain.groups.subarray(e.offset, e.offset + PAGE)));
  });

  sourceTest('answers a page of a deflated group with the bytes the group inflates to', ({ first, snapshotPair: { deflated }, source }) => {
    const e = first(1);
    const pages = inflate(deflated.groups.subarray(e.offset, e.offset + e.length), 4 * PAGE);
    expect(Buffer.from(source()(e.block, e.group * 4, 1))).toEqual(Buffer.from(pages.subarray(0, PAGE)));
  });

  sourceTest('answers the same pages whether the groups are given as bytes or as a function', ({ snapshotPair: { deflated }, source }) => {
    const asFunction = { head: deflated.head, groups: (offset: number, length: number) => deflated.groups.subarray(offset, offset + length) };
    const fromBytes = source(), read = compactPageSource(asFunction, { inflate }), fromFunction = (b: number, p: number, c: number) => bytesOf(read(b, p, c));
    for (const e of indexOf(deflated)) expect(Buffer.from(fromFunction(e.block, e.group * 4, 4))).toEqual(Buffer.from(fromBytes(e.block, e.group * 4, 4)));
  });

  sourceTest('answers 16 neighbouring pages across groups in one call', ({ first, source }) => {
    const e = first(1), read = source(), answer = read(e.block, e.group * 4, 16);
    const singly = Array.from({ length: 16 }, (_, i) => read(e.block, e.group * 4 + i, 1));
    expect(Buffer.from(answer)).toEqual(Buffer.concat(singly));
  });

  sourceTest('answers a page in no group with zeros', ({ snapshotPair: { deflated }, source }) => {
    const f = fields(deflated), covered = new Set(indexOf(deflated).filter((e) => e.block === 0).map((e) => e.group));
    const uncovered = Array.from({ length: Math.ceil(f.blockPages[0] / 4) }, (_, g) => g).find((g) => !covered.has(g))!;
    expect(Array.from(source()(0, uncovered * 4, 1)).every((b) => b === 0)).toBe(true);
  });

  sourceTest.for([
    ['pages past the block', (f: ReturnType<typeof fields>) => [0, f.blockPages[0] - 1, 8]],
    ['a block that is not', (f: ReturnType<typeof fields>) => [f.blocks, 0, 1]],
    ['more than 16 pages', () => [0, 0, 17]],
  ] as const)('refuses %s with a RangeError', ([_, args], { snapshotPair: { deflated }, source }) => {
    const [block, page, count] = args(fields(deflated));
    expect(() => source()(block, page, count)).toThrow(RangeError);
  });

  sourceTest('is a TypeError when the groups function gives fewer bytes than it was asked for', ({ first, snapshotPair: { deflated } }) => {
    const e = first(1);
    const lying = compactPageSource({ head: deflated.head, groups: () => new Uint8Array(1) }, { inflate });
    expect(() => lying(e.block, e.group * 4, 1)).toThrow(TypeError);
  });

  sourceTest('is an error that names the size when inflate returns another size', ({ first, snapshotPair: { deflated } }) => {
    const e = first(1);
    const wrong = compactPageSource(deflated, { inflate: () => new Uint8Array(1) });
    expect(() => wrong(e.block, e.group * 4, 1)).toThrow(/inflate returned 1 bytes/);
  });

  sourceTest('is a TypeError without the inflate option when a group is deflated, naming the option', ({ snapshotPair: { deflated } }) => {
    expect(() => compactPageSource(deflated)).toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/give the inflate option/) }));
  });

  sourceTest('is a TypeError when inflate is no function', ({ snapshotPair: { deflated } }) => {
    expect(() => compactPageSource(deflated, { inflate: 1 as unknown as typeof inflate })).toThrow(TypeError);
  });

  sourceTest('is an ArmuserError of format when the groups are not the bytes of its head', ({ snapshotPair: { deflated } }) => {
    expect(() => compactPageSource({ head: deflated.head, groups: deflated.groups.slice(1) }, { inflate })).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(/groups are not the \d+ bytes of its head/) }));
  });
});

// Every malformed shape of a head is an ArmuserError that names it, from compactPageSource and from restore.
type Edit = (head: Uint8Array, v: DataView, f: ReturnType<typeof fields>) => void;
const edited = (snapshot: CompactSnapshot, edit: Edit): Uint8Array => {
  const head = snapshot.head.slice();
  edit(head, new DataView(head.buffer), fields(snapshot));
  return head;
};
type Owner = 'deflated' | 'plain';
const MALFORMED: [string, Owner, (s: CompactSnapshot, p: CompactSnapshot) => Uint8Array | null, RegExp][] = [
  ['a head that is no Uint8Array', 'deflated', () => null, /its head is no Uint8Array/],
  ['a head shorter than its header', 'deflated', (s) => s.head.slice(0, 95), /shorter than its 96-byte header/],
  ['another name', 'deflated', (s) => edited(s, (h) => h.set(new TextEncoder().encode('compact-2'))), /not of the format compact-1/],
  ['garbage after the name', 'deflated', (s) => edited(s, (h) => { h[12] = 1; }), /not of the format compact-1/],
  ['a head that was cut', 'deflated', (s) => s.head.slice(0, s.head.length - 1), /says it is \d+ bytes and it is \d+/],
  ['a head that has more', 'deflated', (s) => { const h = new Uint8Array(s.head.length + 1); h.set(s.head); return h; }, /says it is/],
  ['a group size that is not a power of two up to 16', 'deflated', (s) => edited(s, (h, v) => v.setUint32(80, 3, true)), /groupPages is not 1, 2, 4, 8 or 16/],
  ['no block', 'deflated', (s) => edited(s, (h, v) => v.setUint32(84, 0, true)), /no block|make a head of/],
  ['counts that do not make the length', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(92, f.entries + 1, true)), /make a head of \d+ bytes/],
  ['counts that claim a gigabyte of kept pages', 'deflated', (s) => edited(s, (h, v) => v.setUint32(88, 0xffffffff, true)), /make a head of \d+ bytes/],
  ['a kept size that is no whole number of wasm pages', 'deflated', (s) => edited(s, (h, v) => v.setBigUint64(56, 65537n, true)), /no whole number of 65536-byte pages/],
  ['a handle past the kept memory', 'deflated', (s) => edited(s, (h, v, f) => v.setBigUint64(48, f.keptBytes, true)), /handle is no address/],
  ['a handle of 0', 'deflated', (s) => edited(s, (h, v) => v.setBigUint64(48, 0n, true)), /handle is no address/],
  ['a size that is no number', 'deflated', (s) => edited(s, (h, v) => v.setBigUint64(72, 0xffffffffffffffffn, true)), /more than a number holds/],
  ['a block of no page', 'deflated', (s) => edited(s, (h, v) => v.setUint32(HEADER, 0, true)), /a block has no page/],
  ['kept pages that do not ascend', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(HEADER + 4 * f.blocks + 4, f.keptPages[0], true)), /not ascending numbers/],
  ['a kept page past the kept memory', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(HEADER + 4 * f.blocks + 4 * (f.kept - 1), Number(f.keptBytes) / PAGE, true)), /not ascending numbers/],
  ['a group of a block that is not', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(f.at, f.blocks, true)), /outside its block/],
  ['a group past its block', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(f.at + 4, 2 ** 20, true)), /outside its block/],
  ['groups out of order', 'deflated', (s) => edited(s, (h, v, f) => { v.setUint32(f.at + 24, 0, true); v.setUint32(f.at + 24 + 4, 0, true); }), /not ascending by block and group/],
  ['a gap between groups', 'deflated', (s) => edited(s, (h, v, f) => v.setBigUint64(f.at + 24 + 8, 1n << 20n, true)), /does not begin where the one before it ends/],
  ['a coding this reader does not know', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(f.at + 20, 2, true)), /coding 2, which this reader does not know/],
  ['a raw group that is not its pages', 'plain', (s, p) => edited(p, (h, v, f) => v.setUint32(f.at + 16, 5000, true)), /a length that its coding cannot have/],
  ['a deflated group of no byte', 'deflated', (s) => edited(s, (h, v, f) => v.setUint32(f.at + 16, 0, true)), /a length that its coding cannot have/],
  ['groups that end elsewhere than the head says', 'deflated', (s) => edited(s, (h, v) => v.setBigUint64(72, BigInt(s.groups.length + 1), true)), /groups end at \d+ and it says/],
];
// The column Owner names the snapshot whose groups the edited head is read with: the one without deflate for the row with a raw group, the other for the rest.

describe('a malformed head', () => {
  test.for(MALFORMED)('%s is refused by compactPageSource with ERR_ARMUSER_FORMAT', ([_, which, make, pattern], { plain, snapshotPair: { deflated } }) => {
    const owner = which === 'plain' ? plain : deflated;
    const head = make(deflated, plain) as Uint8Array;
    expect(() => compactPageSource({ head, groups: owner.groups }, { inflate })).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(pattern) }));
  });

  test.for(MALFORMED)('%s is refused by restore with ERR_ARMUSER_FORMAT', async ([_, __, make, pattern], { snapshotPair: { deflated }, plain, loaded }) => {
    const head = make(deflated, plain) as Uint8Array;
    await expect(restore({ ...loaded, host: hostFactory('memory')(), snapshot: { format: 'compact-1', head }, pageSource: () => new Uint8Array(PAGE) }))
      .rejects.toThrow(expect.objectContaining({ name: 'ArmuserError', code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(pattern) }));
  });
});

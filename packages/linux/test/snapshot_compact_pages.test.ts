// What the writer of a compact snapshot lists, with a guest that writes known bytes to known pages: the program `store` of guests/snapshot.c maps 768 pages and
// stores the byte i % 100 + 1 at the start of page i. A restore reads the pages through the page source of the snapshot, so these are the facts of the format
// that it depends on: every page that holds something is answered as it was, in every group size and both codings, and every group that holds something is listed.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { start } from '@armuser/linux';
import { compactPageSource } from '@armuser/linux/snapshot';
import { PAGE, RESERVE, compactOptions, fields, guestOptions, indexOf, memoryHosts, sinks, stepUntil } from './snapshot_run.ts';

const { inflate } = compactOptions;
const STORED = 768;

/** The compact snapshot of `store` after it printed the sum of what it stored, and the pages of every block as its page source answers them. */
const test = base.extend('stored', ({ loaded, snapshotElf: elf }) => async function (options: Parameters<import('@armuser/linux').Session['compactSnapshot']>[0]) {
  const first = sinks();
  using session = await start(guestOptions(loaded, elf, memoryHosts()(first.io), 'store', { compactReserveBytes: RESERVE }));
  stepUntil(session, first.out, 'sum 37696\n');
  const snapshot = session.compactSnapshot(options);
  session.free();
  const { groupPages, blockPages } = fields(snapshot);
  const listed = new Set(indexOf(snapshot).map((entry) => `${entry.block}:${entry.group}`));
  const source = compactPageSource(snapshot, { inflate });
  const pages = blockPages.map((count, b) => Array.from({ length: count }, (_, page) => (source(b, page, 1) as Uint8Array).slice()));
  return { groupPages, blockPages, listed, pages };
});
const isZero = (bytes: Uint8Array) => bytes.every((byte) => byte === 0);
// The first bytes of the pages that hold one byte that is not zero, at their start, in the order of the pages.
const singles = (pages: Uint8Array[]): number[] => pages.filter((page) => page[0] !== 0 && isZero(page.subarray(1))).map((page) => page[0]);

describe.each([1, 4, 16] as const)('the compact snapshot of what `store` wrote, in groups of %i pages', (groupPages) => {
  const variants = [['stored as its pages', { groupPages }], ['deflated', { ...compactOptions, groupPages }]] as const;
  describe.each(variants)('%s', (_, options) => {
    const snapshotTest = test.extend('snapshot', ({ stored }) => stored(options));

    snapshotTest('answers the 768 pages that the guest wrote as it wrote them: the bytes 1 to 100 in order, seven times and then 1 to 68', ({ snapshot }) => {
      const expected = Array.from({ length: STORED }, (_, i) => (i % 100) + 1);
      expect(snapshot.pages.map(singles).filter((bytes) => bytes.length > 0)).toEqual([expected]);
    });

    snapshotTest('lists every group of a page that holds something that is not zero', ({ snapshot }) => {
      snapshot.pages.forEach((pages, b) => pages.forEach((page, p) => {
        if (!isZero(page)) expect(snapshot.listed.has(`${b}:${Math.floor(p / groupPages)}`), `block ${b} page ${p}`).toBe(true);
      }));
    });

    snapshotTest('has the sizes of the blocks that the guest has, whatever the groups are', ({ snapshot }) => {
      expect(snapshot.groupPages).toBe(groupPages);
      expect(snapshot.pages.map((pages) => pages.length)).toEqual(snapshot.blockPages);
      expect(snapshot.pages.every((pages) => pages.every((page) => page.length === PAGE))).toBe(true);
    });
  });
});

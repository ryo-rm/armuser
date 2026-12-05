// What the writer of a compact snapshot lists, with a guest that writes known bytes to known pages: the program `store` of guests/snapshot.c maps 768 pages and
// stores the byte i % 100 + 1 at the start of page i. A restore reads the pages through the page source of the snapshot, so these are the facts of the format
// that it depends on: every page that holds something is answered as it was, in every group size and both codings, and every group that holds something is listed.
import { beforeAll, describe, expect, test } from 'vitest';
import { start } from '@armuser/linux';
import { compactPageSource } from '@armuser/linux/snapshot';
import { PAGE, RESERVE, buildGuest, compactOptions, fields, guestOptions, indexOf, loadShipped, memoryHosts, sinks, stepUntil, type Loaded } from './snapshot_run.ts';

const { inflate } = compactOptions;
const STORED = 768;

let loaded: Loaded;
let elf: Buffer;
beforeAll(async () => {
  loaded = await loadShipped();
  elf = buildGuest();
});

/** The compact snapshot of `store` after it printed the sum of what it stored, and the pages of every block as its page source answers them. */
async function stored(options: Parameters<import('@armuser/linux').Session['compactSnapshot']>[0]) {
  const first = sinks();
  const session = await start(guestOptions(loaded, elf, memoryHosts()(first.io), 'store', { compactReserveBytes: RESERVE }));
  stepUntil(session, first.out, 'sum 37696\n');
  const snapshot = session.compactSnapshot(options);
  session.free();
  const { groupPages, blockPages } = fields(snapshot);
  const listed = new Set(indexOf(snapshot).map((entry) => `${entry.block}:${entry.group}`));
  const source = compactPageSource(snapshot, { inflate });
  const pages = blockPages.map((count, b) => Array.from({ length: count }, (_, page) => (source(b, page, 1) as Uint8Array).slice()));
  return { groupPages, blockPages, listed, pages };
}
const isZero = (bytes: Uint8Array) => bytes.every((byte) => byte === 0);
// The first bytes of the pages that hold one byte that is not zero, at their start, in the order of the pages.
const singles = (pages: Uint8Array[]): number[] => pages.filter((page) => page[0] !== 0 && isZero(page.subarray(1))).map((page) => page[0]);

describe.each([1, 4, 16] as const)('the compact snapshot of what `store` wrote, in groups of %i pages', (groupPages) => {
  const variants = [['stored as its pages', { groupPages }], ['deflated', { ...compactOptions, groupPages }]] as const;
  describe.each(variants)('%s', (_, options) => {
    let snapshot: Awaited<ReturnType<typeof stored>>;
    beforeAll(async () => { snapshot = await stored(options); });

    test('answers the 768 pages that the guest wrote as it wrote them: the bytes 1 to 100 in order, seven times and then 1 to 68', () => {
      const expected = Array.from({ length: STORED }, (_, i) => (i % 100) + 1);
      expect(snapshot.pages.map(singles).filter((bytes) => bytes.length > 0)).toEqual([expected]);
    });

    test('lists every group of a page that holds something that is not zero', () => {
      snapshot.pages.forEach((pages, b) => pages.forEach((page, p) => {
        if (!isZero(page)) expect(snapshot.listed.has(`${b}:${Math.floor(p / groupPages)}`), `block ${b} page ${p}`).toBe(true);
      }));
    });

    test('has the sizes of the blocks that the guest has, whatever the groups are', () => {
      expect(snapshot.groupPages).toBe(groupPages);
      expect(snapshot.pages.map((pages) => pages.length)).toEqual(snapshot.blockPages);
      expect(snapshot.pages.every((pages) => pages.every((page) => page.length === PAGE))).toBe(true);
    });
  });
});

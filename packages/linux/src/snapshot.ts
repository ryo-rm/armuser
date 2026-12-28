import type { CompactSnapshot, FetchPages, PageSource, Snapshot, SparseSnapshot } from './armuser.js';
import { COMPACT_FORMAT, PAGE, checkPages, findGroup, groupSource, isZero, parseHead } from './compact.js';
import { ArmuserError } from './error.js';
export type { ArrivingSnapshot, CompactOptions, CompactSnapshot, FetchPages, FetchRequest, PageSource, PageSourceTotals, Snapshot, SnapshotOptions, SparseSnapshot, SwapOut } from './armuser.js';
export { SNAPSHOT_FORMAT, COMPACT_FORMAT } from './compact.js';
export { pageTier } from './tier.js';
export type { OutsideStore, PageCodec, PageTier, PageTierOptions, PageTierTotals } from './tier.js';

/** What `writeSnapshotParts` takes. */
export interface WritePartsOptions {
  /** The bytes of every part but the last, 1 to 4294967295. Default 2 MiB: a fetch from the static assets of a worker costs 10 to 20 ms, so a part holds many pages. */
  partBytes?: number;
  /**
   * The offsets in `groups` of the groups to store first, in this order: those a restored run read first, as the `groups` function of
   * `compactPageSource` is called with them, so that the parts its first steps fetch are few. Default: none, the order of the index.
   */
  firstTouched?: Iterable<number>;
}

/** What `readSnapshotParts` takes. */
export interface ReadPartsOptions {
  /** The most parts held at a time, the least recently used given up first. Default 4. */
  cachedParts?: number;
  /** As for `compactFetchPages`. */
  inflate?: (bytes: Uint8Array, size: number) => Uint8Array | Promise<Uint8Array>;
}

/**
 * The stored forms of a snapshot and their page supply: `@armuser/linux/snapshot`.
 *
 * The page source over the groups of a compact snapshot. `groups` is the bytes themselves, or a function that returns the `length` bytes at `offset`
 * of them, synchronously, for an embedder that holds them in parts. `inflate` is `CompactOptions.inflate`: a snapshot that has a deflated group is
 * refused by name without it.
 */
// The page source over the groups of a compact snapshot: snapshot is { head, groups }, with groups the bytes or a function (offset, length) that returns
// that part of them, synchronously. inflate(bytes, size) returns the size bytes a raw deflate stream inflates to; a snapshot with a group of coding 1
// needs it and is refused by name without it. A snapshot whose head is malformed, or whose groups are not the length it says, is an ArmuserError (ERR_ARMUSER_FORMAT).
export function compactPageSource(snapshot: { head: Uint8Array; groups: Uint8Array | ((offset: number, length: number) => Uint8Array) }, options: { inflate?: (bytes: Uint8Array, size: number) => Uint8Array } = {}): PageSource {
  const { inflate } = options;
  const parsed = parseHead(snapshot?.head);
  if (inflate !== undefined && typeof inflate !== 'function') throw new TypeError('inflate is a function (bytes, size) => Uint8Array');
  const { groups } = snapshot;
  if (typeof groups !== 'function' && !(groups instanceof Uint8Array && groups.length === parsed.groupsBytes)) {
    throw new ArmuserError('ERR_ARMUSER_FORMAT', `the compact snapshot is malformed: its groups are not the ${parsed.groupsBytes} bytes of its head, or a function`);
  }
  if (inflate === undefined && parsed.entries.coding.includes(1)) throw new TypeError('the compact snapshot has deflated groups: give the inflate option');
  return groupSource({ groupPages: parsed.groupPages, blockPages: parsed.blockPages, entries: parsed.entries, groups, inflate });
}

/**
 * The `fetchPages` of `restore` over the groups of a compact snapshot that are read asynchronously: `groups` resolves to the `length` bytes at
 * `offset` of them, and is asked for the whole groups that hold the pages of a request, all together, with the signal of the request. `inflate` is
 * `CompactOptions.inflate`, and may return a promise (a DecompressionStream of "deflate-raw"): a snapshot that has a deflated group is refused by name
 * without it.
 */
// The fetchPages of restore over the groups of a compact snapshot that are read asynchronously: groups(offset, length, signal) resolves to the length
// bytes at offset of them, and is asked for whole groups only, those that hold the pages, all together. inflate may return a promise, since nothing
// here is inside a step: a runtime of the web can inflate with a DecompressionStream.
export function compactFetchPages(snapshot: { head: Uint8Array; groups: (offset: number, length: number, signal: AbortSignal) => Promise<Uint8Array> }, options: { inflate?: (bytes: Uint8Array, size: number) => Uint8Array | Promise<Uint8Array> } = {}): FetchPages {
  const { inflate } = options;
  const { groupPages, blockPages, entries } = parseHead(snapshot?.head);
  const { groups } = snapshot;
  if (typeof groups !== 'function') throw new TypeError('groups is a function (offset, length, signal) => Promise<Uint8Array>');
  if (inflate !== undefined && typeof inflate !== 'function') throw new TypeError('inflate is a function (bytes, size) => Uint8Array or a promise of one');
  if (inflate === undefined && entries.coding.includes(1)) throw new TypeError('the compact snapshot has deflated groups: give the inflate option');
  return async (block, page, count, signal) => {
    checkPages(blockPages, block, page, count);
    const out = new Uint8Array(count * PAGE), wanted = new Map<number, number[]>();   // entry -> the pages of the request in its group
    for (let k = 0; k < count; k++) {
      const i = findGroup(entries, block, Math.floor((page + k) / groupPages));
      if (i >= 0) wanted.set(i, [...(wanted.get(i) ?? []), page + k]);
    }
    await Promise.all([...wanted].map(async ([i, pages]) => {
      const length = entries.length[i], size = Math.min(groupPages, blockPages[block] - entries.group[i] * groupPages) * PAGE;
      let bytes = await groups(entries.offset[i], length, signal);
      if (!(bytes instanceof Uint8Array) || bytes.length !== length) throw new TypeError(`the groups gave ${bytes?.length} bytes for the ${length} of a group`);
      if (entries.coding[i] === 1) {
        bytes = await inflate!(bytes, size);
        if (!(bytes instanceof Uint8Array) || bytes.length !== size) throw new TypeError(`inflate returned ${bytes?.length} bytes for a group of ${size}`);
      }
      for (const n of pages) {
        const first = (n - entries.group[i] * groupPages) * PAGE;
        out.set(bytes.subarray(first, first + PAGE), (n - page) * PAGE);
      }
    }));
    return out;
  };
}

// A compact snapshot stored as files that a reader fetches by name, for a store where one fetch costs more than its bytes (the static assets of a
// worker): what a restore fetches is whole parts, and a cache of them serves the pages that lie together. The files:
//   head.bin      the head, as it is
//   order.bin     where the groups are stored. Every number is little-endian and unsigned.
//                   0    16   the ASCII characters "compact-1-parts", then a byte of 0
//                   16   4    partBytes: the bytes of every part but the last
//                   20   4    N: the groups of the head
//                   24   4 N  the entries of the index of the head, by number, in the order their bytes are stored: each once
//   part-K.bin    the bytes [K partBytes, (K + 1) partBytes) of the groups so ordered, K from 0; the last part holds what is left
const PARTS_MAGIC = 'compact-1-parts';
const PART_BYTES = 2 << 20;   // a fetch of the assets of a worker costs 10 to 20 ms: a part holds many pages
const partName = (k: number): string => `part-${k}.bin`;

/**
 * Writes a compact snapshot as files, through `writeFile` (awaited, one file at a time): `head.bin` (the head), `order.bin` (where each group lies in
 * the parts) and `part-0.bin`, `part-1.bin`, ... (the groups, ordered, cut into parts of `partBytes`). `@armuser/linux/snapshot` gives the layout of `order.bin`.
 * `readSnapshotParts` reads them back.
 */
// Stores a compact snapshot by writeFile(name, bytes) (awaited, one file at a time). firstTouched lists the offsets in the groups of the groups to store
// first, in that order: those a restored run read first (the offsets that the groups function of compactPageSource is called with), so that the parts
// its first steps fetch are few. Default: none, and the groups are stored in the order of the index.
export async function writeSnapshotParts(snapshot: CompactSnapshot, writeFile: (name: string, bytes: Uint8Array) => void | Promise<void>, options: WritePartsOptions = {}): Promise<void> {
  const { partBytes = PART_BYTES, firstTouched = [] } = options;
  const { groupsBytes, entries } = parseHead(snapshot?.head);
  const { head, groups } = snapshot;
  if (!(groups instanceof Uint8Array && groups.length === groupsBytes)) throw new ArmuserError('ERR_ARMUSER_FORMAT', `the compact snapshot is malformed: its groups are not the ${groupsBytes} bytes of its head`);
  if (typeof writeFile !== 'function') throw new TypeError('writeFile is a function (name, bytes) => void or a promise');
  if (!Number.isInteger(partBytes) || partBytes < 1 || partBytes > 0xffffffff) throw new RangeError('partBytes is a whole number of bytes from 1 to 4294967295');
  const n = entries.offset.length, order: number[] = [], placed = new Uint8Array(n);
  for (const offset of firstTouched) {
    const i = binarySearch(entries.offset, offset);
    if (i < 0) throw new RangeError(`firstTouched names the offset ${offset}, where no group of the snapshot begins`);
    if (!placed[i]) { placed[i] = 1; order.push(i); }
  }
  for (let i = 0; i < n; i++) if (!placed[i]) order.push(i);
  const orderFile = new Uint8Array(24 + 4 * n), v = new DataView(orderFile.buffer);
  orderFile.set(new TextEncoder().encode(PARTS_MAGIC));
  v.setUint32(16, partBytes, true);
  v.setUint32(20, n, true);
  order.forEach((i, k) => v.setUint32(24 + 4 * k, i, true));
  await writeFile('head.bin', head);
  await writeFile('order.bin', orderFile);
  // The parts are cut from the groups as ordered, a part at a time, so that the groups are not held twice.
  let k = 0, part = new Uint8Array(Math.min(partBytes, groupsBytes)), at = 0;
  for (const i of order) {
    for (let from = entries.offset[i], end = from + entries.length[i]; from < end;) {
      const take = Math.min(end - from, part.length - at);
      part.set(groups.subarray(from, from + take), at);
      from += take;
      at += take;
      if (at === part.length) {
        await writeFile(partName(k), part);
        k++;
        part = new Uint8Array(Math.max(0, Math.min(partBytes, groupsBytes - k * partBytes)));
        at = 0;
      }
    }
  }
}

// The index of value in an ascending array of numbers, or -1.
function binarySearch(sorted: number[], value: number): number {
  let low = 0, high = sorted.length - 1;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (sorted[mid] === value) return mid;
    if (sorted[mid] < value) low = mid + 1; else high = mid - 1;
  }
  return -1;
}

/**
 * The options of `restore` for a snapshot that `writeSnapshotParts` wrote, which `fetchFile(name)` fetches: it fetches `head.bin` and `order.bin` at
 * once, and a part when a page in it is wanted. Two pages of a part on its way wait for the same fetch; a part that fails or has another length than
 * `order.bin` says is not held, and the next page in it fetches it again. `fetchFile` gets no signal: a part on its way is fetched to its end, for
 * the next page that wants it. A malformed head or order is an ArmuserError (ERR_ARMUSER_FORMAT).
 */
// What restore takes to restore a snapshot that writeSnapshotParts wrote: { snapshot, fetchPages }. fetchFile(name) resolves to the bytes of a file.
// The parts are fetched when a page in them is wanted and held in a cache of at most cachedParts of them, the least recently used given up first; two
// pages of a part that is on its way wait for the same fetch, and a part that fails or has another length than order.bin says is not held, so the
// next page of it fetches it again. inflate is that of compactFetchPages.
export async function readSnapshotParts(fetchFile: (name: string) => Promise<Uint8Array>, options: ReadPartsOptions = {}): Promise<{ snapshot: Pick<CompactSnapshot, 'format' | 'head'>; fetchPages: FetchPages }> {
  const { cachedParts = 4, inflate } = options;
  if (typeof fetchFile !== 'function') throw new TypeError('fetchFile is a function (name) => Promise<Uint8Array>');
  if (!Number.isInteger(cachedParts) || cachedParts < 1) throw new RangeError('cachedParts is a whole number of parts from 1');
  const [head, orderFile] = await Promise.all([fetchFile('head.bin'), fetchFile('order.bin')]);
  const { groupsBytes, entries } = parseHead(head);
  const malformed = (what: string): ArmuserError => new ArmuserError('ERR_ARMUSER_FORMAT', `the stored compact snapshot is malformed: order.bin ${what}`);
  if (!(orderFile instanceof Uint8Array) || orderFile.length < 24) throw malformed('is shorter than its 24-byte header');
  if (new TextDecoder().decode(orderFile.subarray(0, 15)) !== PARTS_MAGIC || orderFile[15] !== 0) throw malformed(`does not begin with "${PARTS_MAGIC}"`);
  const v = new DataView(orderFile.buffer, orderFile.byteOffset, orderFile.length), partBytes = v.getUint32(16, true), n = v.getUint32(20, true);
  if (partBytes === 0) throw malformed('has parts of 0 bytes');
  if (n !== entries.offset.length || orderFile.length !== 24 + 4 * n) throw malformed(`lists ${n} groups in ${orderFile.length} bytes and the head has ${entries.offset.length}`);
  const storedAt = new Float64Array(n).fill(-1);
  for (let k = 0, at = 0; k < n; k++) {
    const i = v.getUint32(24 + 4 * k, true);
    if (i >= n || storedAt[i] !== -1) throw malformed('does not list every group of the head once');
    storedAt[i] = at;
    at += entries.length[i];
  }
  const parts = new Map<number, Promise<Uint8Array>>();   // part -> the promise of its bytes, the least recently used first
  const part = (k: number): Promise<Uint8Array> => {
    let p = parts.get(k);
    if (p) parts.delete(k);
    else {
      const size = Math.min(partBytes, groupsBytes - k * partBytes);
      const fetching = p = (async () => {
        const bytes = await fetchFile(partName(k));
        if (!(bytes instanceof Uint8Array) || bytes.length !== size) throw new ArmuserError('ERR_ARMUSER_FORMAT', `the stored compact snapshot is damaged: ${partName(k)} holds ${bytes?.length} bytes and order.bin says ${size}`);
        return bytes;
      })();
      fetching.catch(() => { if (parts.get(k) === fetching) parts.delete(k); });
    }
    parts.set(k, p);
    if (parts.size > cachedParts) parts.delete(parts.keys().next().value!);
    return p;
  };
  // compactFetchPages asks for whole groups, by their offset in the index.
  const groups = async (offset: number, length: number): Promise<Uint8Array> => {
    const at = storedAt[binarySearch(entries.offset, offset)], out = new Uint8Array(length), first = Math.floor(at / partBytes);
    await Promise.all(Array.from({ length: Math.ceil((at + length) / partBytes) - first }, async (_, j) => {
      const k = first + j, bytes = await part(k), from = Math.max(at, k * partBytes), to = Math.min(at + length, (k + 1) * partBytes);
      out.set(bytes.subarray(from - k * partBytes, to - k * partBytes), from - at);
    }));
    return out;
  };
  return { snapshot: { format: COMPACT_FORMAT, head }, fetchPages: compactFetchPages({ head, groups }, { inflate }) };
}

/** The snapshot without its zero pages. */
// The snapshot with its zero pages left out: the size, then the 4096-byte pages that are not all zero with their numbers. A restore of it is the
// same memory, since the pages that are left out are zero.
export function sparse(snapshot: Snapshot): SparseSnapshot {
  const page = 4096, pages: [number, Uint8Array][] = [];
  for (let at = 0; at < snapshot.memory.length; at += page) {
    const bytes = snapshot.memory.subarray(at, at + page);
    // A copy, not the view: a view would keep the whole memory alive through the pages that are kept.
    if (!isZero(snapshot.memory, at, page)) pages.push([at / page, bytes.slice()]);
  }
  return { format: snapshot.format, fingerprint: snapshot.fingerprint, globals: snapshot.globals, handle: snapshot.handle, size: snapshot.memory.length, pages, bytes: pages.length * page };
}
/** The inverse of `sparse`. */
export function dense(sparse: SparseSnapshot): Snapshot {
  const memory = new Uint8Array(sparse.size);
  for (const [n, bytes] of sparse.pages) memory.set(bytes, n * 4096);
  return { format: sparse.format, fingerprint: sparse.fingerprint, memory, globals: sparse.globals, handle: sparse.handle };
}

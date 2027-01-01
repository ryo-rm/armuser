// The stored format compact-1 as the loader and `@armuser/linux/snapshot` both read it: internal, in no exports key.
import { ArmuserError } from './error.js';

const PAGE_SOURCE_COUNT_MAX = 16;
export const PAGE = 4096, GROUP_PAGES: number[] = [1, 2, 4, 8, 16];
/** The name of this one format, for good: a later format has a constant of its own. */
export const SNAPSHOT_FORMAT = 1;

// The index of the groups of a head, one array for each member of an entry.
export interface Entries { block: number[]; group: number[]; offset: number[]; length: number[]; coding: number[] }
// A head as parseHead reads it.
export interface Head { fingerprint: string; handle: number; keptBytes: number; groupsBytes: number; groupPages: number; blockPages: number[]; kept: number[]; keptAt: number; entries: Entries }
// A page source: the pages [page, page + count) of a block, as they were stored.
export type Pages = (block: number, page: number, count: number) => Uint8Array;

// The head of a compact snapshot, read and held to its format (Session.compactSnapshot has it byte for byte). Every shape that is not the format is an
// ArmuserError (ERR_ARMUSER_FORMAT) that says which: the sizes the head claims are compared with its length before anything is allocated for them, so a head that was cut
// or made up cannot ask for memory. Its contents (the pages) are trusted as a Snapshot's are.
export function parseHead(head: Uint8Array): Head {
  const malformed = (what: string) => new ArmuserError('ERR_ARMUSER_FORMAT', `the compact snapshot is malformed: ${what}`);
  if (!(head instanceof Uint8Array)) throw malformed('its head is no Uint8Array');
  if (head.length < 96) throw malformed('its head is shorter than its 96-byte header');
  const v = new DataView(head.buffer, head.byteOffset, head.length);
  const magic = new TextDecoder().decode(head.subarray(0, 9));
  if (magic !== COMPACT_FORMAT || head.subarray(9, 16).some((b) => b !== 0)) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the head is not of the format compact-1 (its first 16 bytes name another)');
  const big = (at: number) => { const x = v.getBigUint64(at, true); if (x > BigInt(Number.MAX_SAFE_INTEGER)) throw malformed('a size is more than a number holds'); return Number(x); };
  const handle = big(48), keptBytes = big(56), headBytes = big(64), groupsBytes = big(72);
  const groupPages = v.getUint32(80, true), B = v.getUint32(84, true), K = v.getUint32(88, true), N = v.getUint32(92, true);
  if (!GROUP_PAGES.includes(groupPages)) throw malformed('groupPages is not 1, 2, 4, 8 or 16');
  if (B === 0) throw malformed('it has no block');
  const wanted = 96 + 4 * B + 4 * K + 24 * N + PAGE * K;
  if (headBytes !== head.length) throw malformed(`its head says it is ${headBytes} bytes and it is ${head.length}`);
  if (wanted !== head.length) throw malformed(`its counts (${B} blocks, ${K} kept pages, ${N} groups) make a head of ${wanted} bytes and it is ${head.length}`);
  if (keptBytes === 0 || keptBytes % 65536 !== 0) throw malformed('its kept memory is no whole number of 65536-byte pages');
  if (!(handle > 0 && handle < keptBytes)) throw malformed('its handle is no address of its kept memory');
  const blockPages: number[] = [];
  let at = 96;
  for (let b = 0; b < B; b++, at += 4) {
    const pages = v.getUint32(at, true);
    if (pages === 0) throw malformed('a block has no page');
    blockPages.push(pages);
  }
  const kept: number[] = [];
  for (let i = 0; i < K; i++, at += 4) {
    const page = v.getUint32(at, true);
    if (page >= keptBytes / PAGE || (i > 0 && page <= kept[i - 1])) throw malformed('the kept pages are not ascending numbers below its kept memory');
    kept.push(page);
  }
  const entries: Entries = { block: [], group: [], offset: [], length: [], coding: [] };
  let next = 0;
  for (let i = 0; i < N; i++, at += 24) {
    const block = v.getUint32(at, true), group = v.getUint32(at + 4, true), offset = big(at + 8), length = v.getUint32(at + 16, true), coding = v.getUint32(at + 20, true);
    if (block >= B || group * groupPages >= blockPages[block]) throw malformed('a group lies outside its block');
    if (i > 0 && (block < entries.block[i - 1] || (block === entries.block[i - 1] && group <= entries.group[i - 1]))) throw malformed('the groups are not ascending by block and group');
    if (offset !== next) throw malformed('a group does not begin where the one before it ends');
    const raw = Math.min(groupPages, blockPages[block] - group * groupPages) * PAGE;
    if (coding === 0 ? length !== raw : coding === 1 ? length === 0 || length > raw + 1024 : true) throw malformed(coding === 0 || coding === 1 ? 'a group has a length that its coding cannot have' : `a group has the coding ${coding}, which this reader does not know`);
    entries.block.push(block); entries.group.push(group); entries.offset.push(offset); entries.length.push(length); entries.coding.push(coding);
    next = offset + length;
  }
  if (next !== groupsBytes) throw malformed(`its groups end at ${next} and it says they are ${groupsBytes} bytes`);
  let hex = '';
  for (let i = 16; i < 48; i++) hex += head[i].toString(16).padStart(2, '0');
  return { fingerprint: hex, handle, keptBytes, groupsBytes, groupPages, blockPages, kept, keptAt: at, entries };
}

// The entry of the index that lists the group of a block, or -1: the index is ascending by block and then by group.
export function findGroup(entries: Entries, block: number, group: number): number {
  let low = 0, high = entries.block.length - 1;
  while (low <= high) {
    const mid = (low + high) >> 1, b = entries.block[mid], g = entries.group[mid];
    if (b === block && g === group) return mid;
    if (b < block || (b === block && g < group)) low = mid + 1; else high = mid - 1;
  }
  return -1;
}
export function checkPages(blockPages: number[], block: number, page: number, count: number): void {
  if (!Number.isInteger(block) || block < 0 || block >= blockPages.length || !Number.isInteger(page) || page < 0 || !Number.isInteger(count) || count < 1 || count > PAGE_SOURCE_COUNT_MAX || page + count > blockPages[block]) {
    throw new RangeError(`the page source was asked for the pages ${page} to ${page + count - 1} of block ${block}, which are not in a block`);
  }
}
// The page source over groups: a function (block, page, count) that returns the pages as they were stored. A group that no entry lists is zero. The
// result is a view of a buffer that the next call writes again, as armuser.ts allows. Of the groups of coding 1 it inflates the last one it was asked
// for, so that the pages of a group asked for one after the other cost one inflate.
export function groupSource(options: Pick<Head, 'groupPages' | 'blockPages' | 'entries'> & { groups: Uint8Array | ((offset: number, length: number) => Uint8Array); inflate?: (bytes: Uint8Array, size: number) => Uint8Array }): Pages {
  const { groupPages, blockPages, entries, groups, inflate } = options;
  const fetch = typeof groups === 'function' ? groups : (offset: number, length: number) => groups.subarray(offset, offset + length);
  const out = new Uint8Array(PAGE_SOURCE_COUNT_MAX * PAGE);
  const find = (block: number, group: number) => findGroup(entries, block, group);
  let cached = -1, cachedBytes: Uint8Array | null = null;
  const read = (i: number, block: number, group: number): Uint8Array => {
    if (i === cached) return cachedBytes!;
    const length = entries.length[i], bytes = fetch(entries.offset[i], length);
    if (!(bytes instanceof Uint8Array) || bytes.length !== length) throw new TypeError(`the groups gave ${bytes?.length} bytes for the ${length} of a group`);
    if (entries.coding[i] === 0) return bytes;
    const size = Math.min(groupPages, blockPages[block] - group * groupPages) * PAGE, pages = inflate!(bytes, size);
    if (!(pages instanceof Uint8Array) || pages.length !== size) throw new TypeError(`inflate returned ${pages?.length} bytes for a group of ${size}`);
    cached = i;
    cachedBytes = pages;
    return pages;
  };
  return (block, page, count) => {
    checkPages(blockPages, block, page, count);
    const bytes = out.subarray(0, count * PAGE);
    bytes.fill(0);
    for (let k = 0; k < count; k++) {
      const n = page + k, group = Math.floor(n / groupPages), i = find(block, group);
      if (i < 0) continue;
      const first = (n - group * groupPages) * PAGE;
      bytes.set(read(i, block, group).subarray(first, first + PAGE), k * PAGE);
    }
    return bytes;
  };
}

/** The name of this one format, for good: a later format has a constant of its own. */
export const COMPACT_FORMAT = 'compact-1';

// Whether the bytes [at, at + size) are all zero, read a 32-bit word at a time where the memory is aligned for it (a closure call for each byte is 37 times slower).
export function isZero(memory: Uint8Array, at: number, size: number): boolean {
  if (memory.byteOffset % 4 === 0 && at % 4 === 0 && size % 4 === 0 && at + size <= memory.length) {
    const words = new Uint32Array(memory.buffer, memory.byteOffset + at, size / 4);
    let any = 0;
    for (let i = 0; i < words.length; i++) any |= words[i];
    return any === 0;
  }
  return !memory.subarray(at, at + size).some((b) => b !== 0);
}

// Each kept page owns its bytes. A view would keep the entire instance alive.
export function copyPages(memory: Uint8Array, unchanged: (at: number) => boolean): [number, Uint8Array][] {
  const pages: [number, Uint8Array][] = [];
  for (let at = 0; at < memory.length; at += PAGE) {
    if (!unchanged(at)) pages.push([at / PAGE, new Uint8Array(memory.subarray(at, at + PAGE))]);
  }
  return pages;
}

// Missing pages keep their bytes in the base snapshot, or zero in a fresh memory.
export function writePages(memory: Uint8Array, pages: [number, Uint8Array][], base?: Uint8Array): void {
  if (base) memory.set(base.subarray(0, memory.length));
  for (const [n, bytes] of pages) memory.set(bytes, n * PAGE);
}

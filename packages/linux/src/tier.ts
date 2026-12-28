// Synchronous throughout: the layer calls the tier inside a step (include/armuser/paging.h).
import type { PageSource, SwapOut } from './armuser.js';
import { ArmuserError } from './error.js';

const PAGE = 4096;
// What the index costs beside the compressed bytes, rounded up from the heap of Node: for each distinct page held and for each page.
const BLOB_COST = 384, KEY_COST = 64;
// The most pages of one hash the index looks among for an equal one. A guest can choose pages that share a hash; the ones past this are held apart,
// so that a page costs no more than this many comparisons.
const CHAIN = 8;

/** How a `pageTier` compresses a page. Both functions are synchronous. */
export interface PageCodec {
  /** The compressed form of a page of 4096 bytes, at least one byte long. The tier copies it before the next call. */
  compress(page: Uint8Array): Uint8Array;
  /** Writes into `into` (4096 bytes) the page that `compress` made `bytes` from. */
  decompress(bytes: Uint8Array, into: Uint8Array): void;
}

/** Where a `pageTier` puts the pages it took that its budget does not hold. The bytes are compressed by the codec of the tier; none of them for a page of zeros. */
export interface OutsideStore {
  /** Keeps the bytes of the page and returns true; the array is the store's to keep. Anything else is a failure. */
  write(block: number, page: number, bytes: Uint8Array): boolean;
  /**
   * The bytes last written for the page, or `FETCH_FIRST` where they are not at hand, which the tier's page source then answers. Other bytes make
   * the page source throw an ArmuserError (ERR_ARMUSER_FORMAT). A guest that forks while pages are outside needs them at once: a fork cannot be
   * made again, so `FETCH_FIRST` there stops the run.
   */
  read(block: number, page: number): Uint8Array | -65536;
}

export interface PageTierOptions {
  /** The page source of the pages the tier did not take: the stored pages of a snapshot (`compactPageSource`). */
  source: PageSource;
  /**
   * The most the tier holds: the compressed bytes, plus 384 for each distinct page and 64 for each page as the cost of its index. The record of
   * the pages outside is not counted. A function is read at every page the tier takes, and a result below 0 counts as 0. It is called inside a
   * step, where the session takes no call.
   */
  budgetBytes: number | (() => number);
  /** Default: the block format of LZ4, in JavaScript. */
  codec?: PageCodec;
  /** Without one, the tier refuses a page that it has no room for, and the page stays resident. */
  outside?: OutsideStore;
}

export interface PageTierTotals {
  /** The pages held in the instance. */
  pages: number;
  /** What counts against `budgetBytes`; equal pages are held once and pages of zeros take no bytes but those of the index. */
  bytes: number;
  /** Pages written to and read from the place outside. */
  outsideWrites: number;
  outsideReads: number;
}

/**
 * The two functions to give `restore` (`pageSource`, `swapOut`), and the counts. The layer does not say when a process ends, so its pages count
 * against the budget until another writes over them. The pages a run wrote out are part of its snapshot: to restore one, note the block and page
 * of each page `swapOut` took, forgetting the pages of a call that returned false (they are resident, and the tier holds nothing of the one it
 * refused), store what `pageSource` gives for the others, and give those to the `swapOut` of the new tier before `restore`.
 */
export interface PageTier {
  pageSource: PageSource;
  swapOut: SwapOut;
  totals(): PageTierTotals;
}

interface Blob {
  bytes: Uint8Array;
  hash: number;
  refs: number;
}

const ZEROS = new Uint8Array(0);

// The LZ4 block format for one page: sequences of literals and a match of at least 4 bytes at most 65535 back; the last 5 bytes are literals
// and no match begins in the last 12.
function lz4(): PageCodec {
  const table = new Int32Array(1 << 12), out = new Uint8Array(PAGE + 64);
  return {
    compress(page) {
      table.fill(-1);
      let at = 0, anchor = 0, o = 0;
      const length = (rest: number): void => {
        for (; rest >= 255; rest -= 255) out[o++] = 255;
        out[o++] = rest;
      };
      const literals = (to: number, match: number): void => {
        const n = to - anchor;
        out[o++] = (Math.min(n, 15) << 4) | Math.min(match, 15);
        if (n >= 15) length(n - 15);
        out.set(page.subarray(anchor, to), o);
        o += n;
      };
      while (at < PAGE - 12) {
        const word = page[at] | (page[at + 1] << 8) | (page[at + 2] << 16) | (page[at + 3] << 24), h = Math.imul(word, 2654435761) >>> 20, from = table[h];
        table[h] = at;
        if (from < 0 || page[from] !== page[at] || page[from + 1] !== page[at + 1] || page[from + 2] !== page[at + 2] || page[from + 3] !== page[at + 3]) {
          at++;
          continue;
        }
        let n = 4;
        while (at + n < PAGE - 5 && page[from + n] === page[at + n]) n++;
        literals(at, n - 4);
        out[o++] = (at - from) & 255;
        out[o++] = (at - from) >> 8;
        if (n - 4 >= 15) length(n - 4 - 15);
        at += n;
        anchor = at;
      }
      literals(PAGE, 0);
      return out.subarray(0, o);
    },
    decompress(bytes, into) {
      let i = 0, o = 0;
      const length = (start: number): number => {
        let n = start, more = start === 15 ? 255 : 0;
        while (more === 255) n += more = bytes[i++];
        return n;
      };
      while (i < bytes.length) {
        const token = bytes[i++], n = length(token >> 4);
        into.set(bytes.subarray(i, i + n), o);
        i += n;
        o += n;
        if (i >= bytes.length) break;
        const back = bytes[i] | (bytes[i + 1] << 8);
        i += 2;
        // Byte by byte: a match may overlap what it writes.
        for (let k = length(token & 15) + 4; k > 0; k--, o++) into[o] = into[o - back];
      }
    },
  };
}

function hashOf(bytes: Uint8Array): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i], 0x01000193);
  return h >>> 0;
}

const equal = (a: Uint8Array, b: Uint8Array): boolean => a.length === b.length && a.every((byte, i) => byte === b[i]);

/**
 * Holds guest pages compressed in the instance, under a budget: the pages the run writes out (`swapOut`) and copies of the pages `source` gave.
 * Over the budget it gives up copies, the least recently used first, and then writes the pages it took to `outside`, the oldest first.
 * `pageSource` answers from what it holds, then from `outside`, then from `source`.
 */
export function pageTier(options: PageTierOptions): PageTier {
  const { source, budgetBytes, codec = lz4(), outside } = options;
  if (typeof source !== 'function') throw new TypeError('source is a page source (block, page, count) => Uint8Array');
  if (typeof budgetBytes !== 'function' && !(typeof budgetBytes === 'number' && budgetBytes >= 0)) throw new RangeError('budgetBytes is a number of bytes from 0, or a function that returns one');
  if (typeof codec?.compress !== 'function' || typeof codec.decompress !== 'function') throw new TypeError('codec is { compress(page), decompress(bytes, into) }');
  if (outside !== undefined && (typeof outside.write !== 'function' || typeof outside.read !== 'function')) throw new TypeError('outside is { write(block, page, bytes), read(block, page) }');
  const budget = typeof budgetBytes === 'function' ? () => Math.max(0, budgetBytes()) || 0 : () => budgetBytes;
  // A page is held as a copy of what `source` or `outside` still has, or as the only one (taken); each map has its oldest first.
  const copies = new Map<number, Blob>(), taken = new Map<number, Blob>();
  const written = new Map<number, number>();   // for each page outside, checkOf the bytes written
  const blobs = new Map<number, Blob[]>();
  const zeros: Blob = { bytes: ZEROS, hash: 0, refs: 0 };
  let held = 0, outsideWrites = 0, outsideReads = 0;
  const keyOf = (block: number, page: number): number => block * 0x100000000 + page;

  const retain = (bytes: Uint8Array): Blob => {
    if (bytes.length === 0) return zeros;
    const hash = hashOf(bytes), same = blobs.get(hash);
    let blob = same?.find((b) => equal(b.bytes, bytes));
    if (!blob) {
      blob = { bytes: new Uint8Array(bytes), hash, refs: 0 };
      if (!same) blobs.set(hash, [blob]);
      else if (same.length < CHAIN) same.push(blob);
      held += blob.bytes.length + BLOB_COST;
    }
    blob.refs++;
    return blob;
  };
  const release = (blob: Blob): void => {
    if (blob === zeros || --blob.refs > 0) return;
    held -= blob.bytes.length + BLOB_COST;
    const rest = blobs.get(blob.hash)?.filter((b) => b !== blob) ?? [];
    if (rest.length === 0) blobs.delete(blob.hash);
    else blobs.set(blob.hash, rest);
  };
  const keep = (map: Map<number, Blob>, key: number, blob: Blob): void => {
    map.set(key, blob);
    held += KEY_COST;
  };
  const drop = (map: Map<number, Blob>, key: number): void => {
    const blob = map.get(key);
    if (!blob) return;
    map.delete(key);
    held -= KEY_COST;
    release(blob);
  };
  const compress = (page: Uint8Array): Uint8Array => (page.every((byte) => byte === 0) ? ZEROS : codec.compress(page));
  const expand = (bytes: Uint8Array, into: Uint8Array): void => {
    if (bytes.length === 0) into.fill(0);
    else codec.decompress(bytes, into);
  };
  const checkOf = (bytes: Uint8Array): number => bytes.length * 0x100000000 + hashOf(bytes);
  const send = (key: number, bytes: Uint8Array): boolean => {
    const check = checkOf(bytes);
    if (!outside || outside.write(Math.floor(key / 0x100000000), key % 0x100000000, new Uint8Array(bytes)) !== true) return false;
    written.set(key, check);
    outsideWrites++;
    return true;
  };
  const dropCopy = (): boolean => {
    for (const key of copies.keys()) {
      drop(copies, key);
      return true;
    }
    return false;
  };
  const spill = (): boolean => {
    for (const [key, blob] of taken) {
      if (!send(key, blob.bytes)) return false;
      drop(taken, key);
      return true;
    }
    return false;
  };
  const shrink = (room: number): void => {
    const limit = budget();
    while (held + room > limit && (dropCopy() || spill()));
  };
  const keepCopy = (key: number, bytes: Uint8Array): void => {
    const blob = retain(bytes), limit = budget();
    while (held + KEY_COST > limit && dropCopy());
    if (held + KEY_COST > limit) release(blob);
    else keep(copies, key, blob);
  };
  const take = (key: number, page: Uint8Array): boolean => {
    drop(copies, key);
    drop(taken, key);
    written.delete(key);   // what is outside is older than this page
    const bytes = compress(page);
    // A page that does not fit even alone goes outside, and the tier still comes down to its budget.
    if (KEY_COST + (bytes.length && BLOB_COST + bytes.length) > budget()) {
      shrink(0);
      return send(key, bytes);
    }
    const blob = retain(bytes);
    shrink(KEY_COST);
    if (held + KEY_COST > budget()) {
      const sent = send(key, blob.bytes);
      release(blob);
      return sent;
    }
    keep(taken, key, blob);
    return true;
  };

  // Whether a copy has no place: compressing it would be work for nothing.
  const full = (): boolean => copies.size === 0 && held >= budget();

  const pageSource: PageSource = (block, page, count) => {
    const out = new Uint8Array(count * PAGE);   // of its own: what a fetchPages answers with is kept
    const here = (k: number): boolean => {
      const key = keyOf(block, page + k);
      return copies.has(key) || taken.has(key) || written.has(key);
    };
    for (let k = 0; k < count;) {
      const key = keyOf(block, page + k), into = out.subarray(k * PAGE, (k + 1) * PAGE);
      const own = taken.get(key), copy = copies.get(key);
      if (own) {
        expand(own.bytes, into);
        taken.delete(key);
        taken.set(key, own);
        k++;
      } else if (copy) {
        expand(copy.bytes, into);
        copies.delete(key);
        copies.set(key, copy);
        k++;
      } else if (written.has(key)) {
        const bytes = outside!.read(block, page + k);
        if (typeof bytes === 'number') return bytes;
        if (!(bytes instanceof Uint8Array) || checkOf(bytes) !== written.get(key)) throw new ArmuserError('ERR_ARMUSER_FORMAT', `the place outside gave other bytes than were written for block ${block}, page ${page + k}`);
        outsideReads++;
        expand(bytes, into);
        if (!full()) keepCopy(key, bytes);
        k++;
      } else {
        let n = 1;
        while (k + n < count && !here(k + n)) n++;
        const pages = source(block, page + k, n);
        if (typeof pages === 'number') return pages;
        out.set(pages.subarray(0, n * PAGE), k * PAGE);
        for (let i = 0; i < n && !full(); i++) keepCopy(keyOf(block, page + k + i), compress(out.subarray((k + i) * PAGE, (k + i + 1) * PAGE)));
        k += n;
      }
    }
    return out;
  };
  const swapOut: SwapOut = (block, page, count, bytes) => {
    for (let k = 0; k < count; k++) if (!take(keyOf(block, page + k), bytes.subarray(k * PAGE, (k + 1) * PAGE))) return false;
    return true;
  };
  return { pageSource, swapOut, totals: () => ({ pages: copies.size + taken.size, bytes: held, outsideWrites, outsideReads }) };
}

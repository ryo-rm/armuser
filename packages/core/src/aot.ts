// Code compiled ahead of time as self-describing WebAssembly modules (include/armuser/jit.h, "Ahead of time" in crates/core/src/jit/mod.rs): packAot
// puts the pages an engine recorded into bundle modules, and readAot reads the index a bundle carries in its custom section. Both are pure: bytes in,
// bytes out, no compile, no Node API.
import { ArmuserError } from './error.js';

/**
 * What the key of a page's code holds besides its words and the frame region (armu_aot_header, include/armuser/jit.h): the build and the settings of
 * the engine the code was made for. `pointerWidth` is 4 for wasm32 and 8 for memory64, `wasmFloat` the feature wasm-float of the core, `version` the
 * version of the code its compiler generates, `features` the instruction features the engine leaves out, `layout` a hash of the layouts compiled
 * code addresses. Bit 63 of `features` is no feature: ARMU_AOT_RELAXED_MADD, set by a core built with wasm-relaxed-simd whose engine fuses relaxed SIMD.
 */
export type AotHeader = { pointerWidth: number; wasmFloat: boolean; version: bigint; features: bigint; layout: bigint };
/**
 * A page an engine compiled while it records (armu_jit_recorded): the key of its words (32 hexadecimal digits), its guest address, its module, its
 * 1024 words (4096 bytes, little-endian) and the header of the engine. `packAot` takes these.
 */
export type AotPage = { key: string; base: bigint; code: Uint8Array; words: Uint8Array; header: AotHeader };
/** The index of a bundle module (`readAot`): its header and, in increasing order of key, each page's key, the place of its function in the module's element segment and its words. */
export type AotIndex = { header: AotHeader; pages: { key: string; fn: number; words: Uint8Array }[] };

const SECTION = 'armuser.aot';
const FORMAT = 1;
const HEAD = 40, PAGE_BYTES = 4096, RECORD = 24 + PAGE_BYTES;
const KEY = /^[0-9a-f]{32}$/;
const MAGIC = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
const encoder = new TextEncoder();

const leb = (v: number): number[] => {
  const o: number[] = [];
  do {
    let b = v & 0x7f;
    v = Math.floor(v / 128);
    if (v) b |= 0x80;
    o.push(b);
  } while (v);
  return o;
};
const lebLength = (v: number): number => leb(v).length;
const str = (s: string): number[] => {
  const b = encoder.encode(s);
  return [...leb(b.length), ...b];
};
const section = (id: number, length: number): number[] => [id, ...leb(length)];
const sectionLength = (length: number): number => 1 + lebLength(length) + length;
const same = (a: Uint8Array, b: Uint8Array): boolean => a.length === b.length && a.every((x, i) => x === b[i]);
const compare = (a: Uint8Array, b: Uint8Array): number => {
  for (let i = 0; i < Math.min(a.length, b.length); i++) if (a[i] !== b[i]) return a[i] - b[i];
  return a.length - b.length;
};

// What every page module of one build shares (crates/core/src/jit/container.rs, SECTIONS32 and SECTIONS64): the type and import sections, the
// shared functions with their types, and the type of the page's function, which comes last.
type Shared = { types: Uint8Array; imports: Uint8Array; ftypes: number[]; bodies: Uint8Array[]; page: number };

function readLeb(b: Uint8Array, at: number): [number, number] {
  let v = 0, scale = 1, x;
  do {
    if (at >= b.length) throw new RangeError('a page module ends inside a number');
    x = b[at++];
    v += (x & 0x7f) * scale;
    scale *= 128;
  } while (x & 0x80);
  return [v, at];
}

// The parts of a page module: what it shares with the other pages of its build and the body of its page's function.
function parse(code: Uint8Array): { shared: Shared; body: Uint8Array } {
  if (!same(code.subarray(0, 8), new Uint8Array(MAGIC))) throw new RangeError('a page has no WebAssembly module as its code');
  const sec: Record<number, Uint8Array> = {};
  for (let at = 8; at < code.length;) {
    const id = code[at];
    const [size, p] = readLeb(code, at + 1);
    sec[id] = code.subarray(p, p + size);
    at = p + size;
  }
  if (!sec[1] || !sec[2] || !sec[3] || !sec[10]) throw new RangeError('a page module lacks a section a compiled page has');
  const bodies: Uint8Array[] = [];
  let [n, at] = readLeb(sec[10], 0);
  for (let i = 0; i < n; i++) {
    let size;
    [size, at] = readLeb(sec[10], at);
    bodies.push(sec[10].subarray(at, at + size));
    at += size;
  }
  const [nf, fat] = readLeb(sec[3], 0);
  const ftypes = [...sec[3].subarray(fat, fat + nf)];
  if (nf !== bodies.length || nf < 1 || ftypes.some((t) => t > 127)) throw new RangeError('a page module has functions a compiled page does not have');
  return { shared: { types: sec[1], imports: sec[2], ftypes: ftypes.slice(0, -1), bodies: bodies.slice(0, -1), page: ftypes[nf - 1] }, body: bodies[nf - 1] };
}

const sameShared = (a: Shared, b: Shared): boolean => same(a.types, b.types) && same(a.imports, b.imports) && a.page === b.page
  && a.ftypes.length === b.ftypes.length && a.ftypes.every((t, i) => t === b.ftypes[i]) && a.bodies.length === b.bodies.length && a.bodies.every((x, i) => same(x, b.bodies[i]));

// The fields of a header in the order a refusal names the first that differs.
const FIELDS = ['pointerWidth', 'wasmFloat', 'version', 'features', 'layout'] as const;
const differs = (a: AotHeader, b: AotHeader): (typeof FIELDS)[number] | null => FIELDS.find((f) => a[f] !== b[f]) ?? null;
// ARMU_AOT_RELAXED_MADD (jit.h): code made with it needs an engine that has it; code made without it runs on any engine of the same header otherwise.
const RELAXED_MADD = 1n << 63n;
const unfit = (bundle: AotHeader, engine: AotHeader): (typeof FIELDS)[number] | null =>
  FIELDS.find((f) => (f === 'features' ? (bundle.features & ~(engine.features & RELAXED_MADD)) !== (engine.features & ~RELAXED_MADD) : bundle[f] !== engine[f])) ?? null;

function checkPage(p: AotPage, i: number): void {
  const h = p?.header;
  if (typeof p?.key !== 'string' || !KEY.test(p.key) || !(p.code instanceof Uint8Array) || !(p.words instanceof Uint8Array) || p.words.length !== PAGE_BYTES
    || typeof h !== 'object' || h === null || (h.pointerWidth !== 4 && h.pointerWidth !== 8) || typeof h.wasmFloat !== 'boolean'
    || typeof h.version !== 'bigint' || typeof h.features !== 'bigint' || typeof h.layout !== 'bigint') {
    throw new TypeError(`page ${i} is not a page aotRecord handed out: { key (32 lowercase hexadecimal digits), base, code, words (4096 bytes), header }`);
  }
}

// The page of each key, of pages that all have one header: of the pages recorded for a key (a page compiled again with more entries is recorded
// again), the one with the longest code, then the lowest bytes, in increasing order of key. Two pages with one key and other words are refused.
function chosen(pages: AotPage[]): AotPage[] {
  const byKey = new Map<string, AotPage>();
  pages.forEach((p, i) => {
    checkPage(p, i);
    const field = differs(p.header, pages[0].header);
    if (field !== null) throw new RangeError(`page ${i} was recorded by another build than page 0: its ${field} differs`);
    const had = byKey.get(p.key);
    if (had !== undefined && !same(had.words, p.words)) throw new RangeError(`two pages with the key ${p.key} have other words`);
    if (had === undefined || p.code.length > had.code.length || (p.code.length === had.code.length && compare(p.code, had.code) < 0)) byKey.set(p.key, p);
  });
  return [...byKey.values()].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}

// The import section of a bundle: the page module's, with env.tbase, the global its element segment puts its first function at, an i64 for a
// page module whose env.mem is a memory64 (the limits flag 4).
function bundleImports(s: Shared, wide: boolean): number[] {
  const [n, at] = readLeb(s.imports, 0);
  return [...leb(n + 1), ...s.imports.subarray(at), ...str('env'), ...str('tbase'), 3, wide ? 0x7e : 0x7f, 0];
}
function memory64(s: Shared): boolean {
  const mem = new Uint8Array([...str('env'), ...str('mem'), 2]);
  for (let i = 0; i + mem.length < s.imports.length; i++) if (same(s.imports.subarray(i, i + mem.length), mem)) return (s.imports[i + mem.length] & 4) !== 0;
  throw new RangeError('a page module imports no env.mem');
}

function header(h: AotHeader, n: number): Uint8Array {
  const out = new Uint8Array(HEAD), v = new DataView(out.buffer);
  v.setUint32(0, FORMAT, true);
  v.setUint32(4, n, true);
  v.setUint32(8, h.pointerWidth, true);
  v.setUint32(12, Number(h.wasmFloat), true);
  v.setBigUint64(16, BigInt.asUintN(64, h.version), true);
  v.setBigUint64(24, BigInt.asUintN(64, h.features), true);
  v.setBigUint64(32, BigInt.asUintN(64, h.layout), true);
  return out;
}

// The bytes of the bundle of pages, whose bodies are the functions of their code.
function assemble(s: Shared, imports: number[], pages: AotPage[], bodies: Uint8Array[]): Uint8Array {
  const ns = s.bodies.length, k = pages.length;
  const funcs = [...leb(ns + k), ...s.ftypes, ...pages.map(() => s.page)];
  // One active segment of table 0 at env.tbase (the one global the bundle imports, number 0): the page functions, after env.step (function 0) and
  // the shared ones.
  const elems = [1, 0, 0x23, 0, 0x0b, ...leb(k), ...pages.flatMap((_, i) => leb(1 + ns + i))];
  const all = [...s.bodies, ...bodies];
  const codeLength = lebLength(all.length) + all.reduce((n, b) => n + lebLength(b.length) + b.length, 0);
  const name = str(SECTION);
  const custom = name.length + HEAD + k * RECORD;
  const parts: (Uint8Array | number[])[] = [MAGIC, section(1, s.types.length), s.types, section(2, imports.length), imports, section(3, funcs.length), funcs,
    section(9, elems.length), elems, section(10, codeLength), leb(all.length)];
  for (const b of all) parts.push(leb(b.length), b);
  parts.push(section(0, custom), name, header(pages[0].header, k));
  pages.forEach((p, i) => {
    const r = new Uint8Array(24), v = new DataView(r.buffer);
    v.setBigUint64(0, BigInt('0x' + p.key.slice(0, 16)), true);
    v.setBigUint64(8, BigInt('0x' + p.key.slice(16)), true);
    v.setUint32(16, i, true);
    parts.push(r, p.words);
  });
  const out = new Uint8Array(parts.reduce((n, x) => n + x.length, 0));
  let at = 0;
  for (const x of parts) {
    out.set(x, at);
    at += x.length;
  }
  return out;
}

/**
 * The pages an engine recorded (`aotRecord`, of one build and one header) as bundle modules, each the bytes of one WebAssembly module that the program
 * compiles and gives to a later engine (`EngineOptions.aot`, and the `aot` of `@armuser/linux`). Pure: it compiles nothing and runs anywhere. The same set
 * of pages gives the same bytes in whatever order they were recorded: of the pages recorded for one key (a page compiled again with more entries is
 * recorded again) the one with the longest code is kept, then the one with the lowest bytes, and the pages are in increasing order of key, filled into a
 * module until `maxPages` pages or `maxBytes` bytes (each default no bound), so that a module stays under a platform's limit. A page whose module alone
 * would pass `maxBytes`, a bound below 1, pages of other headers, and two pages with one key and other words are a RangeError; no page gives no module.
 *
 * A bundle imports env.step, env.mem and env.tab as the module of a page does (include/armuser/jit.h, armu_jit_load) and env.tbase, the first of its slots
 * (an i64 on memory64), where its element segment puts its page functions; it holds the types and the shared functions of its pages once. It carries its
 * index in one custom section named "armuser.aot", in little-endian numbers: a header of 40 bytes, the format (u32, 1), the count of pages n (u32) and
 * then armu_aot_header of jit.h as it lays it out (pointer_width u32, wasm_float u32, version u64, features u64, layout u64); then n records of 4120 bytes
 * in increasing order of key: key0 (u64), key1 (u64), the place of the page's function in the element segment (u32), 0 (u32) and the page's 1024 words.
 */
export function packAot(pages: AotPage[], options: { maxPages?: number; maxBytes?: number } = {}): Uint8Array[] {
  if (!Array.isArray(pages)) throw new TypeError('pages is a list of the pages aotRecord handed out');
  const { maxPages = Infinity, maxBytes = Infinity } = options;
  if (!(maxPages >= 1) || !(maxBytes >= 1)) throw new RangeError('maxPages and maxBytes are at least 1');
  const list = chosen(pages);
  if (list.length === 0) return [];
  let shared: Shared | null = null;
  const bodies = list.map((p) => {
    const r = parse(p.code);
    if (shared !== null && !sameShared(shared, r.shared)) throw new RangeError(`the page ${p.key} has other types or shared functions than the others`);
    shared ??= r.shared;
    return r.body;
  });
  const s = shared as unknown as Shared;
  const imports = bundleImports(s, memory64(s));
  const ns = s.bodies.length;
  // The size of a bundle of k pages whose bodies, with their lengths, take body bytes and whose element indices take elem bytes.
  const fixed = MAGIC.length + sectionLength(s.types.length) + sectionLength(imports.length);
  const shareBytes = s.bodies.reduce((n, b) => n + lebLength(b.length) + b.length, 0);
  const size = (k: number, body: number, elem: number): number => fixed + sectionLength(lebLength(ns + k) + ns + k) + sectionLength(5 + lebLength(k) + elem)
    + sectionLength(lebLength(ns + k) + shareBytes + body) + sectionLength(str(SECTION).length + HEAD + k * RECORD);
  const out: Uint8Array[] = [];
  let from = 0, body = 0, elem = 0;
  for (let i = 0; i <= list.length; i++) {
    const b = i < list.length ? lebLength(bodies[i].length) + bodies[i].length : 0, e = i < list.length ? lebLength(1 + ns + (i - from)) : 0;
    const k = i - from;
    if (i === list.length || k + 1 > maxPages || size(k + 1, body + b, elem + e) > maxBytes) {
      if (k === 0) throw new RangeError(`the page ${list[i].key} alone makes a module of more than ${maxBytes} bytes`);
      out.push(assemble(s, imports, list.slice(from, i), bodies.slice(from, i)));
      if (i === list.length) break;
      from = i;
      body = lebLength(bodies[i].length) + bodies[i].length;
      elem = lebLength(1 + ns);
      if (size(1, body, elem) > maxBytes) throw new RangeError(`the page ${list[i].key} alone makes a module of more than ${maxBytes} bytes`);
      continue;
    }
    body += b;
    elem += e;
  }
  return out;
}

const refuse = (what: string, why: string): never => {
  throw new ArmuserError('ERR_ARMUSER_MODULE', `${what} ${why}`);
};

/**
 * The index a bundle module carries (`packAot`), read with WebAssembly.Module.customSections. With `expected`, the header of the engine it is for
 * (`Engine.aotHeader`), a module made for another build or settings is refused by the first member that differs; a module without ARMU_AOT_RELAXED_MADD
 * in its features fits an engine with it. A module without the section "armuser.aot"
 * or with two, of another format, or whose section is damaged, is refused too: each an ArmuserError with code ERR_ARMUSER_MODULE whose message names
 * what differs (`what` begins it).
 */
export function readAot(module: WebAssembly.Module, expected?: AotHeader, what = 'the module'): AotIndex {
  if (!(module instanceof WebAssembly.Module)) throw new TypeError('module is a WebAssembly.Module');
  const sections = WebAssembly.Module.customSections(module, SECTION);
  if (sections.length !== 1) refuse(what, `has ${sections.length === 0 ? 'no' : sections.length} custom section ${SECTION}: it is not a bundle that packAot made`);
  const buf = sections[0];
  if (buf.byteLength < HEAD) refuse(what, `has a section ${SECTION} too short for its header`);
  const v = new DataView(buf);
  const format = v.getUint32(0, true), n = v.getUint32(4, true);
  if (format !== FORMAT) refuse(what, `has the format ${format} of the section ${SECTION}; this library reads the format ${FORMAT}`);
  if (buf.byteLength !== HEAD + n * RECORD) refuse(what, `has a damaged section ${SECTION}: ${buf.byteLength} bytes for ${n} pages`);
  const header: AotHeader = { pointerWidth: v.getUint32(8, true), wasmFloat: v.getUint32(12, true) !== 0, version: v.getBigUint64(16, true), features: v.getBigUint64(24, true),
    layout: v.getBigUint64(32, true) };
  if (expected !== undefined) {
    const field = unfit(header, expected);
    if (field !== null) refuse(what, `was made for another build: its ${field} is ${String(header[field])}, the engine's ${String(expected[field])}`);
  }
  const hex = (x: bigint): string => x.toString(16).padStart(16, '0');
  const pages: AotIndex['pages'] = [], used = new Set<number>();
  for (let i = 0; i < n; i++) {
    const at = HEAD + i * RECORD;
    const key = hex(v.getBigUint64(at, true)) + hex(v.getBigUint64(at + 8, true)), fn = v.getUint32(at + 16, true);
    if (fn >= n || used.has(fn) || (i > 0 && key <= pages[i - 1].key)) refuse(what, `has a damaged section ${SECTION}: its record ${i} is out of order or names no function of its own`);
    used.add(fn);
    pages.push({ key, fn, words: new Uint8Array(buf, at + 24, PAGE_BYTES) });
  }
  return { header, pages };
}

/**
 * The entries of armu_aot_install (include/armuser/jit.h) for the bundle modules, in increasing order of key, in the layout of armu_aot_entry (24 bytes
 * each, little-endian: key0, key1, the number of the module in `modules`, the place of the function), and, by module and function, the words each page
 * was recorded for, which the program's armu_aot_compare compares. Each module is read as `readAot` reads it, against `header` (`Engine.aotHeader`), and
 * refused as it refuses. A key in two modules is entered for each, and the engine runs the code of the first: the pages of programs recorded apart share
 * most of their code, and the words compared are the same. Every page of a module is entered, so that the slots the core gives a module are those its
 * element segment fills.
 */
export function aotEntries(modules: WebAssembly.Module[], header: AotHeader): { entries: Uint8Array; words: Uint8Array[][] } {
  const order: [string, number, number][] = [];
  const words = modules.map((m, i) => {
    const mine: Uint8Array[] = [];
    for (const { key, fn, words: w } of readAot(m, header, `aot module ${i}`).pages) {
      mine[fn] = w;
      order.push([key, i, fn]);
    }
    return mine;
  });
  order.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : a[1] - b[1]));
  const entries = new Uint8Array(24 * order.length), v = new DataView(entries.buffer);
  order.forEach(([key, module, fn], j) => {
    v.setBigUint64(24 * j, BigInt('0x' + key.slice(0, 16)), true);
    v.setBigUint64(24 * j + 8, BigInt('0x' + key.slice(16)), true);
    v.setUint32(24 * j + 16, module, true);
    v.setUint32(24 * j + 20, fn, true);
  });
  return { entries, words };
}

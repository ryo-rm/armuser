export const SYMBOL_FILE_BYTES_MAX: number = 1 << 30;
const SYMBOL_RECORDS_MAX: number = 1 << 23;
const SYMBOL_NAME_MAX: number = 1 << 16;
const SYMBOL_NAME_BYTES_MAX: number = 256 << 20;

const SYMBOLS_BEFORE = 32;
const SEGMENT_BYTES = 56, SECTION_BYTES = 64, SYMBOL_BYTES = 24;
const SHT_SYMTAB = 2, SHT_DYNSYM = 11, PT_LOAD = 1, PT_INTERP = 3, PT_NOTE = 4, NT_GNU_BUILD_ID = 3, GNU = 0x00554e47, BUILD_ID_MAX = 64;
// STT_NOTYPE (a label of assembly, such as _start), STT_FUNC, STT_GNU_IFUNC.
const CODE_TYPES = new Set([0, 2, 10]);

const DECODER = new TextDecoder();

const u16 = (b: Uint8Array, at: number): number => b[at]! | (b[at + 1]! << 8);
const u32 = (b: Uint8Array, at: number): number => (b[at]! | (b[at + 1]! << 8) | (b[at + 2]! << 16) | (b[at + 3]! << 24)) >>> 0;
const u64 = (b: Uint8Array, at: number): number => u32(b, at) + u32(b, at + 4) * 2 ** 32;

export function interpreterPath(bytes: Uint8Array): string | undefined {
  if (bytes.length < 64 || u32(bytes, 0) !== 0x464c457f || bytes[4] !== 2 || bytes[5] !== 1 || u16(bytes, 18) !== 183 || u16(bytes, 54) !== SEGMENT_BYTES) return;
  const count = u16(bytes, 56);
  let at = u64(bytes, 32);
  for (let i = 0; i < count && at + SEGMENT_BYTES <= bytes.length; i++, at += SEGMENT_BYTES) {
    if (u32(bytes, at) !== PT_INTERP) continue;
    const offset = u64(bytes, at + 8), size = u64(bytes, at + 32);
    if (size < 2 || size > 4096 || offset + size > bytes.length || bytes[offset] !== 47 || bytes[offset + size - 1] !== 0) return;
    const path = bytes.subarray(offset, offset + size - 1);
    if (path.includes(0)) return;
    return DECODER.decode(path);
  }
}

export type Load = { offset: number; vaddr: number; filesz: number };
export type SymbolTable = { bytes: Uint8Array; loads: Load[]; count: number; value: Float64Array; size: Uint32Array; name: Uint32Array; strings: Uint32Array };

class Symbols {
  count = 0;
  value = new Float64Array(1024);
  size = new Uint32Array(1024);
  name = new Uint32Array(1024);
  strings = new Uint32Array(1024);
  push(value: number, size: number, name: number, strings: number): void {
    if (this.count === this.value.length) {
      const grow = <T extends Float64Array | Uint32Array>(a: T, make: (n: number) => T): T => { const b = make(a.length * 2); b.set(a); return b; };
      this.value = grow(this.value, (n) => new Float64Array(n));
      this.size = grow(this.size, (n) => new Uint32Array(n));
      this.name = grow(this.name, (n) => new Uint32Array(n));
      this.strings = grow(this.strings, (n) => new Uint32Array(n));
    }
    const i = this.count++;
    this.value[i] = value;
    this.size[i] = Math.min(size, 0xffffffff);
    this.name[i] = name;
    this.strings[i] = strings;
  }
  sorted(bytes: Uint8Array, loads: Load[]): SymbolTable {
    const n = this.count, v = this.value;
    let inOrder = true;
    for (let i = 1; i < n && inOrder; i++) inOrder = v[i - 1]! <= v[i]!;
    const order = new Uint32Array(n);
    for (let i = 0; i < n; i++) order[i] = i;
    if (!inOrder) order.sort((a, b) => v[a]! - v[b]! || a - b);
    const t: SymbolTable = { bytes, loads, count: n, value: new Float64Array(n), size: new Uint32Array(n), name: new Uint32Array(n), strings: new Uint32Array(n) };
    for (let i = 0; i < n; i++) {
      const k = order[i]!;
      t.value[i] = v[k]!;
      t.size[i] = this.size[k]!;
      t.name[i] = this.name[k]!;
      t.strings[i] = this.strings[k]!;
    }
    return t;
  }
}

function readSymbols(bytes: Uint8Array): SymbolTable | null {
  if (bytes.length < 64 || bytes[0] !== 0x7f || bytes[1] !== 0x45 || bytes[2] !== 0x4c || bytes[3] !== 0x46 || bytes[4] !== 2 || bytes[5] !== 1) return null;
  const phoff = u64(bytes, 32), shoff = u64(bytes, 40), phentsize = u16(bytes, 54), phnum = u16(bytes, 56), shentsize = u16(bytes, 58), shnum = u16(bytes, 60);
  const loads: Load[] = [];
  for (let i = 0; phentsize >= SEGMENT_BYTES && i < phnum && phoff + (i + 1) * phentsize <= bytes.length; i++) {
    const at = phoff + i * phentsize;
    if (u32(bytes, at) === PT_LOAD) loads.push({ offset: u64(bytes, at + 8), vaddr: u64(bytes, at + 16), filesz: u64(bytes, at + 32) });
  }
  const symbols = new Symbols();
  if (bytes.length > SYMBOL_FILE_BYTES_MAX || shentsize < SECTION_BYTES) return symbols.sorted(bytes, loads);
  const section = (i: number): number | null => (i < shnum && shoff + (i + 1) * shentsize <= bytes.length ? shoff + i * shentsize : null);
  // The first table of each type: a file has one of each (gABI), and other headers of the type, which only a crafted file has, are not read.
  const first = (type: number): number | null => {
    for (let i = 0; i < shnum; i++) {
      const at = section(i);
      if (at === null) return null;
      if (u32(bytes, at + 4) === type) return at;
    }
    return null;
  };
  let records = 0;
  for (const at of [first(SHT_DYNSYM), first(SHT_SYMTAB)]) {
    if (at === null) continue;
    const offset = u64(bytes, at + 24), end = Math.min(offset + u64(bytes, at + 32), bytes.length), entsize = u64(bytes, at + 56) || SYMBOL_BYTES;
    const str = section(u32(bytes, at + 40));
    if (entsize < SYMBOL_BYTES || str === null) continue;
    const strtab = u64(bytes, str + 24), strings = Math.min(strtab + u64(bytes, str + 32), bytes.length);
    for (let s = offset; s + SYMBOL_BYTES <= end; s += entsize) {
      if (++records > SYMBOL_RECORDS_MAX) return symbols.sorted(bytes, loads);
      const shndx = u16(bytes, s + 6), value = u64(bytes, s + 8);
      if (!CODE_TYPES.has(bytes[s + 4]! & 15) || shndx === 0 || shndx >= 0xff00 || value === 0) continue;
      const name = strtab + u32(bytes, s);
      if (name < strings) symbols.push(value, u64(bytes, s + 16), name, strings);
    }
  }
  return symbols.sorted(bytes, loads);
}

export function buildId(bytes: Uint8Array): string {
  if (bytes.length < 64) return '';
  const phoff = u64(bytes, 32), phentsize = u16(bytes, 54), phnum = u16(bytes, 56);
  for (let i = 0; phentsize >= SEGMENT_BYTES && i < phnum && phoff + (i + 1) * phentsize <= bytes.length; i++) {
    const ph = phoff + i * phentsize;
    if (u32(bytes, ph) !== PT_NOTE) continue;
    const end = Math.min(u64(bytes, ph + 8) + u64(bytes, ph + 32), bytes.length);
    for (let at = u64(bytes, ph + 8); at + 12 <= end;) {
      const namesz = u32(bytes, at), descsz = u32(bytes, at + 4), name = at + 12, desc = name + Math.ceil(namesz / 4) * 4, next = desc + Math.ceil(descsz / 4) * 4;
      if (next > end) break;
      if (u32(bytes, at + 8) === NT_GNU_BUILD_ID && namesz === 4 && u32(bytes, name) === GNU && descsz >= 1 && descsz <= BUILD_ID_MAX) {
        return Array.from(bytes.subarray(desc, desc + descsz), (b) => b.toString(16).padStart(2, '0')).join('');
      }
      at = next;
    }
  }
  return '';
}

// Whether the name at `at` is an AArch64 mapping symbol ($x, $d, and $x.<any>, $d.<any>), which marks code or data and names no function.
function mappingSymbol(b: Uint8Array, at: number, strings: number): boolean {
  const next = at + 2 < strings ? b[at + 2] : 0;
  return at + 1 < strings && b[at] === 0x24 && (b[at + 1] === 0x78 || b[at + 1] === 0x64) && (next === 0 || next === 0x2e);
}

function nameOf(t: SymbolTable, i: number): [string | null, number] {
  const at = t.name[i]!, last = Math.min(t.strings[i]!, at + SYMBOL_NAME_MAX + 1);
  const end = t.bytes.subarray(at, last).indexOf(0);
  if (end < 0) return [null, last - at];
  return [DECODER.decode(t.bytes.subarray(at, at + end)), end + 1];
}

export function symbolAt(t: SymbolTable, vaddr: number): string | null {
  let lo = 0, hi = t.count;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (t.value[mid]! <= vaddr) lo = mid + 1;
    else hi = mid;
  }
  let label: string | null = null;
  for (let i = lo - 1; i >= 0 && i >= lo - SYMBOLS_BEFORE; i--) {
    const value = t.value[i]!, size = t.size[i]!;
    if (value < vaddr - (1 << 20)) break;
    if (size !== 0 ? vaddr >= value + size : label !== null || vaddr - value >= 64) continue;
    if (mappingSymbol(t.bytes, t.name[i]!, t.strings[i]!)) continue;
    const name = nameOf(t, i)[0] || null;
    if (name !== null && size !== 0) return name;
    label ??= name;
  }
  return label;
}

/**
 * The function symbols of an ELF64 little-endian file (its full table and its dynamic one) and its loadable segments; null for another file. The reader is
 * bounded for files a guest may have crafted: a file larger than a library of several hundred MiB gives no symbols, one with more symbol records than
 * several million, or more bytes of names than several hundred MiB, gives those read before (the dynamic table first), and a name that does not end
 * within its string table or within 64 KiB is left out.
 */
export function elfSymbols(bytes: Uint8Array): { loads: { offset: number; vaddr: number; filesz: number }[]; symbols: [number, number, string][] } | null {
  const t = readSymbols(bytes);
  if (t === null) return null;
  const symbols: [number, number, string][] = [];
  let looked = 0;
  for (let i = 0; i < t.count; i++) {
    const [name, bytes] = nameOf(t, i);
    looked += bytes;
    if (looked > SYMBOL_NAME_BYTES_MAX) break;
    if (name !== null) symbols.push([t.value[i]!, t.size[i]!, name]);
  }
  return { loads: t.loads, symbols };
}

export function symbolTables(readFile: (path: string, buildId: string) => Uint8Array | null): (path: string, buildId: string) => SymbolTable | null {
  const tables = new Map<string, SymbolTable | null>();
  return (path, buildId) => {
    const key = `${buildId}\0${path}`;
    if (!tables.has(key)) {
      let bytes: Uint8Array | null = null;
      try { bytes = readFile(path, buildId); } catch { bytes = null; }
      tables.set(key, bytes ? readSymbols(bytes) : null);
    }
    return tables.get(key) ?? null;
  };
}

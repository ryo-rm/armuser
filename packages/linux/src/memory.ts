// What a run's memory is made of: the text forms of the memory report and of the record of first touches (include/armuser/linux.h, "Memory report" and
// "First touch"). Plain ESM with no dependency and no host API: the embedder passes the contents of the ELF files that it wants names from.

import type { FirstTouch, MemoryReport, ProcessMemory, TouchChain } from './armuser.js';
export type { FirstTouch, MemoryReport, ProcessMemory, TouchChain } from './armuser.js';

const KB = 1024;

/**
 * The text and symbol tools over a memory report and a record of first touches of `@armuser/linux`.
 *
 * The mappings of a process in the layout of /proc/PID/smaps (Size, KernelPageSize, MMUPageSize, Rss, and Private_Dirty where it is known).
 */
// The words of /proc/PID/smaps for a mapping, whose layout a reader (and a script that parses smaps) already knows. dev and inode are what the layer does
// not have: 00:00 and 0. Private_Dirty is left out where the layer does not know it, not made up.
export function smapsText(process: ProcessMemory): string {
  const lines: string[] = [];
  const field = (name: string, bytes: number): string => `${`${name}:`.padEnd(16)}${String(Math.round(bytes / KB)).padStart(8)} kB`;
  for (const m of process.mappings) {
    const perms = (m.prot.read ? 'r' : '-') + (m.prot.write ? 'w' : '-') + (m.prot.execute ? 'x' : '-') + (m.shared ? 's' : 'p');
    const head = `${m.start.toString(16).padStart(8, '0')}-${m.end.toString(16).padStart(8, '0')} ${perms} ${m.offset.toString(16).padStart(8, '0')} 00:00 0`;
    lines.push(m.name === '' ? head : `${head.padEnd(72)} ${m.name}`);
    lines.push(field('Size', m.sizeBytes), field('KernelPageSize', 4096), field('MMUPageSize', 4096), field('Rss', m.rssBytes));
    if (m.privateDirtyBytes !== null) lines.push(field('Private_Dirty', m.privateDirtyBytes));
  }
  return lines.length === 0 ? '' : `${lines.join('\n')}\n`;
}

/** The whole report as text: each process in the layout of smaps, with its totals, and the totals of the run. */
// The report of the whole run as text: for each process its mappings in the layout of smaps, then its totals, then the totals of the run.
export function memoryReportText(report: MemoryReport): string {
  const mib = (n: number): string => `${(n / (1 << 20)).toFixed(1)} MiB`;
  const out: string[] = [];
  for (const p of report.processes) {
    out.push(`==> process ${p.pid} <==`, smapsText(p).trimEnd());
    out.push(`mappings ${p.mappings.length}, size ${mib(p.mappedBytes)}, rss ${mib(p.rssBytes)}; held ${mib(p.heldBytes)} of ${mib(p.memoryBytes)}, peak ${mib(p.peakBytes)}, free ${mib(p.freeBytes)}; decoded code ${mib(p.codeCacheBytes)}`);
  }
  const r = report.run;
  out.push(`==> run <==`);
  out.push(`${r.processes} processes, ${r.mappings} mappings; memory ${mib(r.memoryBytes)} each, held ${mib(r.heldBytes)}, peak ${mib(r.peakBytes)}, free ${mib(r.freeBytes)}; decoded code ${mib(r.codeCacheBytes)}${r.wasmMemoryBytes ? `; WebAssembly memory ${mib(r.wasmMemoryBytes)}` : ''}`);
  return `${out.join('\n')}\n`;
}

const u16 = (b: Uint8Array, at: number): number => b[at] | (b[at + 1] << 8);
const u32 = (b: Uint8Array, at: number): number => (b[at] | (b[at + 1] << 8) | (b[at + 2] << 16) | (b[at + 3] << 24)) >>> 0;
const u64 = (b: Uint8Array, at: number): number => u32(b, at) + u32(b, at + 4) * 2 ** 32;
const cstr = (b: Uint8Array, at: number): string => {
  let end = at;
  while (end < b.length && b[end] !== 0) end++;
  return new TextDecoder().decode(b.subarray(at, end));
};

/** The function symbols of an ELF64 little-endian file (its full table and its dynamic one) and its loadable segments; null for another file. */
// The loadable segments and the function symbols of an ELF64 file, from its program and section headers: the full table when the file has one, and the
// dynamic one. Null for a file that is not ELF64 little-endian. Each symbol is [value, size, name] with the value as the file states it.
export function elfSymbols(bytes: Uint8Array): { loads: { offset: number; vaddr: number; filesz: number }[]; symbols: [number, number, string][] } | null {
  if (bytes.length < 64 || bytes[0] !== 0x7f || bytes[1] !== 0x45 || bytes[4] !== 2 || bytes[5] !== 1) return null;
  const phoff = u64(bytes, 32), shoff = u64(bytes, 40), phentsize = u16(bytes, 54), phnum = u16(bytes, 56), shentsize = u16(bytes, 58), shnum = u16(bytes, 60);
  const loads: { offset: number; vaddr: number; filesz: number }[] = [];
  for (let i = 0; i < phnum && phoff + (i + 1) * phentsize <= bytes.length; i++) {
    const at = phoff + i * phentsize;
    if (u32(bytes, at) === 1) loads.push({ offset: u64(bytes, at + 8), vaddr: u64(bytes, at + 16), filesz: u64(bytes, at + 32) });
  }
  const symbols: [number, number, string][] = [];
  const wanted = new Set([0, 2, 10]);   // STT_NOTYPE (a label of assembly, such as _start), STT_FUNC, STT_GNU_IFUNC
  for (let i = 0; i < shnum && shoff + (i + 1) * shentsize <= bytes.length; i++) {
    const at = shoff + i * shentsize, type = u32(bytes, at + 4);
    if (type !== 2 && type !== 11) continue;   // SHT_SYMTAB, SHT_DYNSYM
    const offset = u64(bytes, at + 24), size = u64(bytes, at + 32), link = u32(bytes, at + 40), entsize = u64(bytes, at + 56) || 24;
    const str = shoff + link * shentsize;
    if (link >= shnum || str + shentsize > bytes.length) continue;
    const strtab = u64(bytes, str + 24);
    for (let s = offset; s + entsize <= offset + size && s + 24 <= bytes.length; s += entsize) {
      if (!wanted.has(bytes[s + 4] & 15) || u16(bytes, s + 6) === 0 || u16(bytes, s + 6) >= 0xff00 || u64(bytes, s + 8) === 0) continue;   // not code, undefined, absolute or common
      symbols.push([u64(bytes, s + 8), u64(bytes, s + 16), cstr(bytes, strtab + u32(bytes, s))]);
    }
  }
  symbols.sort((a, b) => a[0] - b[0]);
  return { loads, symbols };
}

// The name of the function that holds vaddr: the last symbol that starts at or before it, if it has no size or the address is inside it.
function symbolAt(table: NonNullable<ReturnType<typeof elfSymbols>>, vaddr: number): string | null {
  let lo = 0, hi = table.symbols.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (table.symbols[mid][0] <= vaddr) lo = mid + 1;
    else hi = mid;
  }
  // Of several symbols at one address (aliases), the sized one nearest to the address wins.
  for (let i = lo - 1; i >= 0 && i >= lo - 8; i--) {
    const [value, size, name] = table.symbols[i];
    if (size === 0 ? vaddr - value < 64 : vaddr < value + size) return name;
    if (value < vaddr - (1 << 20)) break;
  }
  return null;
}

/**
 * A function that names an address of the guest from the mappings of a report: the symbol of the ELF file the mapping holds (`readFile(path)` returns its bytes, or
 * null), else the file name and the offset in it, else the address in hex. With `after` the address is a return address: the call is the byte before it.
 * `processIndex` is the index of the process in `report.processes`, not its pid (default 0); a RangeError if the report has no process at that index.
 */
// A function that names an address of the guest: from the mappings of the report (the process at index `processIndex` of report.processes), and the ELF files they map, whose bytes
// readFile(path) returns (a Uint8Array, or null for a file it does not have). The name of a mapping is the path the guest mapped; an address that no symbol names
// is the mapping's file name and the offset in it, and one that no mapping holds is its hex value. With `after` the address is a return address: the
// call is the byte before it.
export function symbolizer(report: MemoryReport, readFile: (path: string) => Uint8Array | null, options: { processIndex?: number } = {}): (address: number, options?: { after?: boolean }) => string {
  const { processIndex } = options;
  if (processIndex !== undefined && !(Number.isInteger(processIndex) && processIndex >= 0 && processIndex < report.processes.length)) {
    throw new RangeError(`processIndex ${processIndex} names no process of the report (it has ${report.processes.length})`);
  }
  const maps = report.processes[processIndex ?? 0]?.mappings ?? [];
  const tables = new Map<string, ReturnType<typeof elfSymbols>>();
  const table = (path: string): ReturnType<typeof elfSymbols> => {
    if (!tables.has(path)) {
      let bytes = null;
      try { bytes = readFile(path); } catch { bytes = null; }
      tables.set(path, bytes ? elfSymbols(bytes) : null);
    }
    return tables.get(path)!;
  };
  return (address: number, { after = false }: { after?: boolean } = {}): string => {
    const at = after ? address - 1 : address;
    let lo = 0, hi = maps.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (maps[mid].start <= at) lo = mid + 1;
      else hi = mid;
    }
    const m = lo > 0 ? maps[lo - 1] : null;
    if (!m || at >= m.end) return `0x${address.toString(16)}`;
    if (m.name === '' || m.name.startsWith('[')) return `${m.name || '[anon]'}+0x${(at - m.start).toString(16)}`;
    const file = at - m.start + m.offset;
    const t = table(m.name);
    const segment = t?.loads.find((s) => s.offset <= file && file < s.offset + s.filesz);
    const name = t && segment ? symbolAt(t, file - segment.offset + segment.vaddr) : null;
    return name ?? `${m.name}+0x${file.toString(16)}`;
  };
}

/**
 * The first touches as folded stacks: one line per distinct chain of names, frames joined by ';' outermost first, a space and the bytes (pages times 4096),
 * which flame-graph viewers read. `kinds` says which records (default the touched pages). A chain with no frame is the loader, "(loader)".
 */
// The record of first touches as folded stacks, which flame-graph viewers read: one line per distinct chain of names, the frames joined by semicolons,
// outermost first, a space, and the bytes (the pages times 4096). Chains that name the same way are one line. kinds says which records: the default is
// the pages that were touched. A chain with no frame is the loader, and its line is "(loader)".
export function foldedStacks(touch: FirstTouch, symbolize: (address: number, options?: { after?: boolean }) => string, options: { kinds?: TouchChain['kind'][] } = {}): string {
  const { kinds = ['instruction', 'call'] } = options;
  const lines = new Map<string, number>();
  for (const c of touch.chains) {
    if (!kinds.includes(c.kind)) continue;
    // The first address of a chain that a system call made is the return address of the call, like the others.
    const names = c.addresses.map((a, i) => symbolize(a, { after: i > 0 || c.kind !== 'instruction' }));
    const line = names.length === 0 ? '(loader)' : names.reverse().join(';');
    lines.set(line, (lines.get(line) ?? 0) + c.bytes);
  }
  const text = [...lines].map(([k, v]) => `${k} ${v}`).join('\n');
  return text === '' ? '' : `${text}\n`;
}

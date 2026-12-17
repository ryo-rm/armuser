import type { FirstTouch, MemoryReport, ProcessMemory, TouchChain } from './armuser.js';
import { symbolAt, symbolTables } from './elf_symbols.js';
import { nameProfile } from './profile_symbols.js';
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

export { elfSymbols } from './elf_symbols.js';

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
  const table = symbolTables((path) => readFile(path));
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
    const t = table(m.name, '');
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

/**
 * Names the functions of a profile in pprof's format (`Session.profile`, or a profile a core-only embedder wrote with armu_profile_write): each location
 * that has no name yet and lies in a mapping of a file gets the function symbol of that ELF file (its full table, else its dynamic one), or, where the file
 * names none or `readFile(path, buildId)` gives no bytes, the file name and the offset in it. `buildId` is the build id the mapping carries, as hexadecimal
 * text ('' for none): the Linux layer gives one to the files execve mapped that have a GNU build id, so two files at one path can be told apart. The addresses, the mappings and everything else stay, so a symbolizer
 * that reads debug information can still name the profile again: `has_functions` is set on a mapping only when a symbol named every location of it.
 * Viewers that read names from the profile itself (`go tool pprof` with no tool installed, Perfetto) then show them. Each file is subject to the caps of
 * `elfSymbols`. One call also limits the total file bytes it accepts. Files beyond that budget use the file name and offset.
 * Each function carries the path of its file, so the same name in two files is two functions. The names come from the files as `readFile` gives them when the profile is named: a file that was replaced or deleted since the
 * guest mapped it gives other names, or none.
 */
export function symbolizeProfile(profile: Uint8Array, readFile: (path: string, buildId: string) => Uint8Array | null): Uint8Array {
  return nameProfile(profile, (path, id, take) => {
    const bytes = readFile(path, id);
    if (!bytes || !take(bytes.byteLength)) return null;
    // A short view may otherwise keep a much larger backing buffer alive in the cache.
    return bytes.byteLength === bytes.buffer.byteLength ? bytes : new Uint8Array(bytes);
  });
}

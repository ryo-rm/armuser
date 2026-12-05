// The libraries an add-on needs, read from the ELF bytes before a guest starts: DT_NEEDED of its dynamic section and, through the libraries the root holds, of theirs.
// Only little-endian ELF64 is read, and only what DT_NEEDED takes: the program headers, PT_DYNAMIC and the string table that DT_STRTAB names, found through PT_LOAD.
import { ArmuserError } from '@armuser/linux';

const PT_LOAD = 1, PT_DYNAMIC = 2, DT_NULL = 0, DT_NEEDED = 1, DT_STRTAB = 5, DT_RPATH = 15, DT_RUNPATH = 29;

/** The directories where the dynamic linker of the root looks for a library by name, in its order (musl's default path, since the root has no /etc/ld-musl-aarch64.path). */
const LIBRARY_DIRECTORIES = '/lib:/usr/local/lib:/usr/lib';

const ROOT_FILES: ReadonlySet<string> = new Set(['/addon.node', '/lib/libc.musl-aarch64.so.1', '/lib/ld-musl-aarch64.so.1', '/usr/lib/libnode_api.so']);
const decoder = new TextDecoder('utf-8', { ignoreBOM: true });
const encoder = new TextEncoder();

const isElf64 = (bytes: Uint8Array): boolean => bytes.length >= 64 && bytes[0] === 0x7f && bytes[1] === 0x45 && bytes[2] === 0x4c && bytes[3] === 0x46 && bytes[4] === 2 && bytes[5] === 1;

/** What the dynamic section of an ELF64 file names: the libraries it needs, in order, and its own search path (DT_RUNPATH in preference to DT_RPATH). Throws ArmuserError (ERR_ARMUSER_FORMAT) for a malformed one. */
function dynamicNeeds(bytes: Uint8Array, what: string): { needed: string[]; rpath: string } {
  const bad = (why: string): ArmuserError => new ArmuserError('ERR_ARMUSER_FORMAT', `loadAddon(): ${what}: the dynamic section is malformed (${why})`);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  // Every value of the file is a guest-controlled number: one that a double cannot hold exactly is refused, and each use checks its own bounds against the file.
  const u64 = (at: number): number => {
    const value = view.getBigUint64(at, true);
    if (value > 0xffffffffffffn) throw bad(`the value at ${at} is out of range`);
    return Number(value);
  };
  const within = (at: number, size: number, why: string): void => { if (at + size > bytes.length) throw bad(why); };
  const phoff = u64(32), phentsize = view.getUint16(54, true), phnum = view.getUint16(56, true);
  if (phnum > 0) {
    if (phentsize < 56) throw bad('a program header is shorter than 56 bytes');
    within(phoff, phnum * phentsize, 'the program headers are beyond the file');
  }
  const loads: { offset: number; vaddr: number; filesz: number }[] = [];
  let dynamic: { offset: number; filesz: number } | undefined;
  for (let i = 0; i < phnum; i++) {
    const at = phoff + i * phentsize, type = view.getUint32(at, true);
    if (type === PT_LOAD) loads.push({ offset: u64(at + 8), vaddr: u64(at + 16), filesz: u64(at + 32) });
    else if (type === PT_DYNAMIC && dynamic === undefined) dynamic = { offset: u64(at + 8), filesz: u64(at + 32) };
  }
  if (dynamic === undefined) return { needed: [], rpath: '' };
  within(dynamic.offset, dynamic.filesz, 'PT_DYNAMIC is beyond the file');
  const names: number[] = [];
  let strtab: number | undefined, rpath: number | undefined, runpath: number | undefined;
  for (let at = dynamic.offset; at + 16 <= dynamic.offset + dynamic.filesz; at += 16) {
    const tag = view.getBigInt64(at, true);
    if (tag === BigInt(DT_NULL)) break;
    if (tag === BigInt(DT_NEEDED)) names.push(u64(at + 8));
    else if (tag === BigInt(DT_STRTAB)) strtab = u64(at + 8);
    else if (tag === BigInt(DT_RPATH)) rpath = u64(at + 8);
    else if (tag === BigInt(DT_RUNPATH)) runpath = u64(at + 8);
  }
  const search = runpath ?? rpath;
  if (names.length === 0 && search === undefined) return { needed: [], rpath: '' };
  if (strtab === undefined) throw bad('a dynamic string has no DT_STRTAB');
  const segment = loads.find((l) => strtab! >= l.vaddr && strtab! - l.vaddr < l.filesz);
  if (segment === undefined) throw bad('DT_STRTAB is in no loadable segment');
  const table = segment.offset + (strtab - segment.vaddr), end = Math.min(segment.offset + segment.filesz, bytes.length);
  const stringAt = (name: number): string => {
    const from = table + name;
    if (from >= end) throw bad('a name is beyond the string table');
    const stop = bytes.indexOf(0, from);
    if (stop < 0 || stop >= end) throw bad('a name has no end');
    return decoder.decode(bytes.subarray(from, stop));
  };
  return { needed: names.map(stringAt), rpath: search === undefined ? '' : stringAt(search) };
}

interface Library {
  path: string;
  bytes: Uint8Array;
  parent?: Library;
  rpath: string;
}

// The stand-in starts at /. The paths that rootOf accepts as keys of files are absolute and canonical.
function absolute(path: string, directories: ReadonlySet<string>): string | undefined {
  const names: string[] = [];
  for (const part of path.split('/')) {
    if (part === '..') {
      if (names.length && !directories.has('/' + names.join('/'))) return undefined;
      names.pop();
    } else if (part && part !== '.') names.push(part);
  }
  return '/' + names.join('/');
}

/** The add-on's absent DT_NEEDED entries, in breadth-first load order with the path of the object that first needed each one. */
export function missingLibraries(addon: Uint8Array, files: ReadonlyMap<string, Uint8Array>, env: readonly string[] = []): { path: string; by: string }[] {
  const environment = (key: string): string => env.find((entry) => entry.startsWith(key + '='))?.slice(key.length + 1) ?? '';
  const envPath = environment('LD_LIBRARY_PATH'), config = files.get('/etc/ld-musl-aarch64.path');
  const systemPath = config === undefined ? LIBRARY_DIRECTORIES : decoder.decode(config).split('\0', 1)[0];
  const queue: Library[] = [], paths = new Set<string>(), shortNames = new Set<string>(), missing = new Map<string, string>();
  const directories = new Set<string>();
  const present = (path: string): boolean => files.has(path) || ROOT_FILES.has(path);
  for (const file of [...ROOT_FILES, ...files.keys()]) {
    let end = file.lastIndexOf('/');
    while (end > 0) {
      const dir = file.slice(0, end);
      if (directories.has(dir)) break;
      directories.add(dir);
      end = dir.lastIndexOf('/');
    }
  }
  const search = (name: string, list: string): string | undefined => {
    for (const dir of list.split(/[:\n]/)) {
      if (!dir) continue;
      const candidate = dir + '/' + name;
      const path = absolute(candidate, directories);
      // path_open writes a candidate into a buffer of 2 * NAME_MAX + 2 bytes, including the terminating NUL.
      if (path !== undefined && present(path) && encoder.encode(candidate).length < 512) return path;
    }
    return undefined;
  };
  const load = (name: string, parent?: Library): void => {
    // musl's load_library resolves these prefixes to itself before looking at any file.
    if (/^lib(?:c|pthread|rt|m|dl|util|xnet)\./.test(name) || shortNames.has(name)) return;
    const explicit = name.includes('/');
    let path: string | undefined;
    if (explicit) path = absolute(name, directories);
    else if (encoder.encode(name).length <= 255) {
      path = search(name, envPath);
      for (let p = parent; p && path === undefined; p = p.parent) path = search(name, p.rpath);
      path ??= search(name, systemPath);
    }
    if (path === undefined || !present(path)) {
      const target = explicit ? (path ?? (name.startsWith('/') ? name : '/' + name)) : '/usr/lib/' + name;
      if (parent && !missing.has(target)) missing.set(target, parent.path);
      return;
    }
    // musl reuses the first object loaded by this short name. A pathname load has no short name until a search by name finds the same file.
    if (!explicit) shortNames.add(name);
    const bytes = files.get(path);
    if (bytes && !paths.has(path)) {
      paths.add(path);
      queue.push({ path, bytes, parent, rpath: '' });
    }
  };
  const scan = (first: number): void => {
    for (let i = first; i < queue.length; i++) {
      const library = queue[i];
      if (!isElf64(library.bytes)) continue; // The linker diagnoses a file of another kind.
      const { needed, rpath } = dynamicNeeds(library.bytes, library.path);
      // musl ignores the entire RPATH when it contains a substitution other than ORIGIN.
      if (!/\$(?!ORIGIN|\{ORIGIN\})/.test(rpath)) library.rpath = rpath.replace(/\$(?:ORIGIN|\{ORIGIN\})/g, () => library.path.slice(0, library.path.lastIndexOf('/')));
      for (const name of needed) load(name, library);
    }
  };
  if (!isElf64(addon)) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'loadAddon(): the add-on is not a little-endian 64-bit ELF file');
  for (const name of environment('LD_PRELOAD').split(/[: \t\n\v\f\r]+/)) if (name) load(name);
  scan(0);
  const first = queue.length;
  queue.push({ path: '/addon.node', bytes: addon, rpath: '' });
  scan(first);
  return Array.from(missing, ([path, by]) => ({ path, by }));
}

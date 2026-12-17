import { Profile, StringTable } from 'pprof-format';
import { describe, expect, test } from 'vitest';
import { elfSymbols, symbolizeProfile } from '@armuser/linux/diagnostics';
import { nameProfile } from '../dist/profile_symbols.js';

const BASE = 0x400000;
type Sym = { value: number; size?: number; name: number; type?: number };
type Table = { at: number; size: number; entsize: number; link?: number };

function elf(symbols: Sym[], strtab: Uint8Array, options: { pad?: number; entsize?: number; headers?: (symtab: Table) => Table[]; length?: number } = {}): Uint8Array {
  const symtabAt = 64 + 56 + (options.pad ?? 0), strtabAt = symtabAt + 24 * symbols.length, shoffAt = strtabAt + strtab.length;
  const symtab: Table = { at: symtabAt, size: 24 * symbols.length, entsize: options.entsize ?? 24, link: 2 };
  const tables = [symtab, ...(options.headers?.(symtab) ?? [])];
  const shnum = 2 + tables.length;
  const size = Math.max(shoffAt + 64 * shnum, options.length ?? 0);
  const b = new Uint8Array(size), v = new DataView(b.buffer);
  const u64 = (at: number, x: number): void => v.setBigUint64(at, BigInt(x), true);
  b.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  v.setUint16(16, 3, true); v.setUint16(18, 183, true);
  u64(32, 64); u64(40, shoffAt);
  v.setUint16(54, 56, true); v.setUint16(56, 1, true); v.setUint16(58, 64, true); v.setUint16(60, shnum, true);
  v.setUint32(64, 1, true); v.setUint32(68, 5, true); u64(72, 0); u64(80, BASE); u64(96, size); u64(104, size);
  symbols.forEach((s, i) => {
    const at = symtabAt + 24 * i;
    v.setUint32(at, s.name, true); b[at + 4] = (1 << 4) | (s.type ?? 2); v.setUint16(at + 6, 1, true); u64(at + 8, s.value); u64(at + 16, s.size ?? 0);
  });
  b.set(strtab, strtabAt);
  const header = (i: number, type: number, at: number, bytes: number, link: number, entsize: number): void => {
    const h = shoffAt + 64 * i;
    v.setUint32(h + 4, type, true); u64(h + 24, at); u64(h + 32, bytes); v.setUint32(h + 40, link, true); u64(h + 56, entsize);
  };
  header(1, 2, symtab.at, symtab.size, 2, symtab.entsize);
  header(2, 3, strtabAt, strtab.length, 0, 0);
  tables.slice(1).forEach((t, i) => header(3 + i, 2, t.at, t.size, t.link ?? 2, t.entsize));
  return b;
}

const text = (s: string): Uint8Array => new TextEncoder().encode(s);

function named(files: [string, Uint8Array, string?][], addresses: number[], symbolize = symbolizeProfile): { name: string; file: string }[] {
  const stringTable = new StringTable();
  const profile = new Profile({
    stringTable,
    mapping: files.map(([path, bytes, id], i) => {
      const memoryStart = BASE + i * 2 ** 28;
      return { id: i + 1, memoryStart, memoryLimit: memoryStart + bytes.length, filename: stringTable.dedup(path), buildId: stringTable.dedup(id ?? '') };
    }),
    location: addresses.map((address, i) => ({ id: i + 1, mappingId: Math.floor((address - BASE) / 2 ** 28) + 1, address })),
  });
  const result = Profile.decode(symbolize(profile.encode(), (p, id) => files.find(([path, , i]) => path === p && (i ?? '') === id)?.[1] ?? null));
  const functions = new Map(result.function.map((fn) => [BigInt(fn.id), fn]));
  return result.location.map(({ line }) => {
    if (!line.length) return { name: '(none)', file: '' };
    const fn = functions.get(BigInt(line[0]!.functionId))!;
    return { name: result.stringTable.strings[Number(fn.name)]!, file: result.stringTable.strings[Number(fn.filename)]! };
  });
}
const profileAt = (file: Uint8Array, addresses: number[]): string[] => named([['/f', file]], addresses).map((x) => x.name);

describe('the symbol reader on a crafted file', () => {
  test('names a well-formed table, with a record size of 0 read as that of Elf64_Sym', () => {
    const file = elf([{ value: BASE + 0x100, size: 16, name: 1 }, { value: BASE + 0x200, size: 16, name: 6 }], text('\0main\0work\0'), { entsize: 0, pad: 0x1000 });
    expect(elfSymbols(file)!.symbols).toEqual([[BASE + 0x100, 16, 'main'], [BASE + 0x200, 16, 'work']]);
    expect(profileAt(file, [BASE + 0x104, BASE + 0x208])).toEqual(['main', 'work']);
  });

  test('reads no table whose records are shorter than Elf64_Sym', () => {
    const file = elf([{ value: BASE + 0x100, size: 16, name: 1 }], text('\0main\0'), { entsize: 1, pad: 8 << 20 });
    expect(elfSymbols(file)!.symbols).toEqual([]);
    expect(profileAt(file, [BASE + 0x104])).toEqual(['/f+0x104']);
  });

  test('leaves out a name past its string table, one with no NUL in it and one longer than 64 KiB, and keeps an empty one and one of 64 KiB', () => {
    const long = 'x'.repeat(65537), most = 'y'.repeat(65536);
    const strtab = text(`\0${long}\0${most}\0ok`);
    const file = elf([
      { value: BASE + 0x100, size: 16, name: strtab.length + 5 },
      { value: BASE + 0x200, size: 16, name: 0 },
      { value: BASE + 0x300, size: 16, name: 1 },
      { value: BASE + 0x400, size: 16, name: 2 + long.length },
      { value: BASE + 0x500, size: 16, name: strtab.length - 2 },
    ], strtab);
    expect(elfSymbols(file)!.symbols).toEqual([[BASE + 0x200, 16, ''], [BASE + 0x400, 16, most]]);
    expect(profileAt(file, [BASE + 0x104, BASE + 0x204, BASE + 0x304, BASE + 0x404, BASE + 0x504])).toEqual(['/f+0x104', '/f+0x204', '/f+0x304', most, '/f+0x504']);
  });

  test('scans a string table with no NUL a bounded number of bytes', () => {
    const strtab = new Uint8Array(8 << 20).fill(0x61);
    const symbols = Array.from({ length: 200000 }, (_, i) => ({ value: BASE + 0x100 + 4 * i, size: 4, name: 40 * i }));
    const file = elf(symbols, strtab);
    expect(elfSymbols(file)!.symbols).toEqual([]);
    expect(profileAt(file, [BASE + 0x100])).toEqual(['/f+0x100']);
  });

  test('reads the first table of each type, however many headers there are', () => {
    const symbols = Array.from({ length: 50000 }, (_, i) => ({ value: BASE + 0x100 + 4 * i, size: 4, name: 1 }));
    const file = elf(symbols, text('\0f\0'), { headers: (t) => Array.from({ length: 65000 }, (_, i) => ({ ...t, at: t.at + 24 * (i % 49000 + 1), size: t.size - 24 * (i % 49000 + 1) })) });
    expect(elfSymbols(file)!.symbols.length).toBe(50000);
    expect(profileAt(file, [BASE + 0x104])).toEqual(['f']);
  });

  test('names the functions of a file of a million and a half symbols, unsorted as a linker leaves them', { timeout: 20000 }, () => {
    const strtab = text(`\0${Array.from({ length: 1000 }, (_, i) => `_ZN6Engine4Tick${String(i).padStart(4, '0')}Ev`).join('\0')}\0`);
    const symbols = Array.from({ length: 3 << 19 }, (_, i) => ({ value: BASE + 0x100 + 16 * ((i * 7919) % (3 << 19)), size: 16, name: 1 + 22 * (i % 1000) }));
    const file = elf(symbols, strtab);
    const all = elfSymbols(file)!.symbols;
    expect(all.length).toBe(3 << 19);
    expect(all[1]![0]).toBe(BASE + 0x110);
    expect(profileAt(file, [BASE + 0x104, BASE + 0x100 + 16 * 7919 + 8])).toEqual(['_ZN6Engine4Tick0000Ev', '_ZN6Engine4Tick0001Ev']);
  });

  test('names by the dynamic table and the records before the cap a file of more than 2^23 symbol records', () => {
    const n = (1 << 23) + 1, dynAt = 64 + 56, symAt = dynAt + 24, strAt = symAt + 24 * n, names = text('\0dyn\0late\0'), shAt = strAt + names.length;
    const b = new Uint8Array(shAt + 64 * 4), v = new DataView(b.buffer);
    const u64 = (at: number, x: number): void => v.setBigUint64(at, BigInt(x), true);
    b.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
    u64(32, 64); u64(40, shAt);
    v.setUint16(54, 56, true); v.setUint16(56, 1, true); v.setUint16(58, 64, true); v.setUint16(60, 4, true);
    v.setUint32(64, 1, true); u64(80, BASE); u64(96, b.length); u64(104, b.length);
    const record = (at: number, name: number, type: number, value: number): void => {
      v.setUint32(at, name, true); b[at + 4] = (1 << 4) | type; v.setUint16(at + 6, 1, true); u64(at + 8, value); u64(at + 16, 16);
    };
    record(dynAt, 1, 2, BASE + 0x100);
    record(symAt, 1, 1, BASE + 0x800);
    for (let filled = 1; filled < n - 1; filled *= 2) b.copyWithin(symAt + 24 * filled, symAt, symAt + 24 * Math.min(filled, n - 1 - filled));
    record(symAt + 24 * (n - 1), 5, 2, BASE + 0x200);
    b.set(names, strAt);
    const header = (i: number, type: number, at: number, bytes: number, link: number): void => {
      const h = shAt + 64 * i;
      v.setUint32(h + 4, type, true); u64(h + 24, at); u64(h + 32, bytes); v.setUint32(h + 40, link, true); u64(h + 56, type === 3 ? 0 : 24);
    };
    header(1, 11, dynAt, 24, 3);
    header(2, 2, symAt, 24 * n, 3);
    header(3, 3, strAt, names.length, 0);
    expect(elfSymbols(b)!.symbols).toEqual([[BASE + 0x100, 16, 'dyn']]);
    expect(profileAt(b, [BASE + 0x104, BASE + 0x204])).toEqual(['dyn', '/f+0x204']);
  });

  test('names nothing in a file of more than 1 GiB', () => {
    const file = elf([{ value: BASE + 0x100, size: 16, name: 1 }], text('\0main\0'), { length: (1 << 30) + 1 });
    expect(elfSymbols(file)!.loads.length).toBe(1);
    expect(elfSymbols(file)!.symbols).toEqual([]);
    expect(profileAt(file, [BASE + 0x104])).toEqual(['/f+0x104']);
  });

  test('names a function by its file too, and lets no mapping symbol or label without a size win over a sized function', () => {
    const strtab = text('\0main\0$x\0$d.1\0lbl\0');
    const symbols = [
      { value: BASE + 0x100, size: 0x40, name: 1 },
      { value: BASE + 0x110, name: 6, type: 0 },
      { value: BASE + 0x118, name: 9, type: 0 },
      { value: BASE + 0x120, name: 14, type: 0 },
      { value: BASE + 0x200, name: 14, type: 0 },
    ];
    const a = elf(symbols, strtab, { pad: 0x1000 }), b = elf(symbols, strtab, { pad: 0x1000 });
    expect(elfSymbols(a)!.symbols.map((x) => x[2])).toEqual(['main', '$x', '$d.1', 'lbl', 'lbl']);
    expect(named([['/a', a], ['/b', b]], [BASE + 0x114, BASE + 0x11c, BASE + 0x124, BASE + 0x204, BASE + 2 ** 28 + 0x104])).toEqual([
      { name: 'main', file: '/a' }, { name: 'main', file: '/a' }, { name: 'main', file: '/a' }, { name: 'lbl', file: '/a' }, { name: 'main', file: '/b' },
    ]);
  });

  test.each([0, 1])('keeps cached names with %i bytes left in the naming budget', (left) => {
    const file = elf([{ value: BASE + 0x100, size: 16, name: 1 }], text('\0tick\0'));
    const pc = BASE + 0x104, stride = 2 ** 28;
    const reads: string[] = [];
    const names = named([['/a', file], ['/b', file], ['/c', file]], [pc, pc + stride, pc + 2 * stride, pc + 4], (profile, read) => {
      return nameProfile(profile, (path, id, take) => {
        if (!take(file.length)) return null;
        reads.push(path);
        return read(path, id);
      }, 2 * file.length + left);
    });
    expect(names.map((f) => f.name)).toEqual(['tick', 'tick', '/c+0x104', 'tick']);
    expect(reads).toEqual(['/a', '/b']);
  });

  test('tells two files at one path apart by the build ids of their mappings', () => {
    const a = elf([{ value: BASE + 0x100, size: 16, name: 1 }], text('\0first\0'), { pad: 0x1000 });
    const b = elf([{ value: BASE + 0x100, size: 16, name: 1 }], text('\0second\0'), { pad: 0x1000 });
    expect(named([['/p', a, 'aa01'], ['/p', b, 'bb02']], [BASE + 0x104, BASE + 2 ** 28 + 0x104])).toEqual([{ name: 'first', file: '/p' }, { name: 'second', file: '/p' }]);
  });
});

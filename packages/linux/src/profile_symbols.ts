import { symbolAt, symbolTables } from './elf_symbols.js';

const PROFILE_FILE_BYTES_MAX = 1536 * 1024 * 1024;

type Field = { field: number; value: bigint | Uint8Array };

function readFields(b: Uint8Array): Field[] {
  const out: Field[] = [];
  let i = 0;
  const varint = (): bigint => {
    let v = 0n, shift = 0n;
    for (;;) {
      if (i >= b.length) throw new RangeError('the profile is cut short');
      const x = b[i++];
      v |= BigInt(x & 0x7f) << shift;
      if (!(x & 0x80)) return v;
      shift += 7n;
    }
  };
  while (i < b.length) {
    const key = Number(varint());
    if ((key & 7) === 0) out.push({ field: key >>> 3, value: varint() });
    else if ((key & 7) === 2) {
      const n = Number(varint());
      if (i + n > b.length) throw new RangeError('the profile is cut short');
      out.push({ field: key >>> 3, value: b.subarray(i, i + n) });
      i += n;
    } else throw new RangeError(`the profile has a field of wire type ${key & 7}, which profile.proto does not use`);
  }
  return out;
}

class Writer {
  private parts: number[] = [];
  private chunks: Uint8Array[] = [];
  private varint(v: bigint): void {
    let x = BigInt.asUintN(64, v);
    while (x >= 0x80n) {
      this.parts.push(Number(x & 0x7fn) | 0x80);
      x >>= 7n;
    }
    this.parts.push(Number(x));
  }
  private flush(): void {
    if (this.parts.length) this.chunks.push(Uint8Array.from(this.parts));
    this.parts = [];
  }
  uint(field: number, v: bigint | number): this {
    if (v !== 0 && v !== 0n) {
      this.varint(BigInt(field << 3));
      this.varint(BigInt(v));
    }
    return this;
  }
  bytes(field: number, b: Uint8Array): this {
    this.varint(BigInt((field << 3) | 2));
    this.varint(BigInt(b.length));
    this.flush();
    this.chunks.push(b);
    return this;
  }
  field(f: Field): this {
    return f.value instanceof Uint8Array ? this.bytes(f.field, f.value) : this.uint(f.field, f.value);
  }
  done(): Uint8Array {
    this.flush();
    const out = new Uint8Array(this.chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of this.chunks) {
      out.set(c, at);
      at += c.length;
    }
    return out;
  }
}

const num = (fs: Field[], n: number): bigint => (fs.find((f) => f.field === n)?.value as bigint | undefined) ?? 0n;

export function nameProfile(profile: Uint8Array, readFile: (path: string, buildId: string, take: (size: number) => boolean) => Uint8Array | null, limit: number = PROFILE_FILE_BYTES_MAX): Uint8Array {
  const top = readFields(profile);
  const decoder = new TextDecoder();
  const strings = top.filter((f) => f.field === 6).map((f) => decoder.decode(f.value as Uint8Array));
  const added: string[] = [];
  const stringIndex = new Map<string, number>();
  strings.forEach((s, i) => { if (!stringIndex.has(s)) stringIndex.set(s, i); });
  const intern = (s: string): number => {
    let i = stringIndex.get(s);
    if (i === undefined) {
      i = Math.max(strings.length, 1) + added.length;
      added.push(s);
      stringIndex.set(s, i);
    }
    return i;
  };
  const maps = new Map<bigint, { fields: Field[]; start: number; limit: number; offset: number; file: string; buildId: string; named: number; fallback: number }>();
  for (const f of top.filter((x) => x.field === 3)) {
    const m = readFields(f.value as Uint8Array);
    maps.set(num(m, 1), { fields: m, start: Number(num(m, 2)), limit: Number(num(m, 3)), offset: Number(num(m, 4)), file: strings[Number(num(m, 5))] ?? '', buildId: strings[Number(num(m, 6))] ?? '', named: 0, fallback: 0 });
  }
  let nextFunction = 1n;
  for (const f of top.filter((x) => x.field === 5)) {
    const id = num(readFields(f.value as Uint8Array), 1);
    if (id >= nextFunction) nextFunction = id + 1n;
  }
  const functions = new Map<string, bigint>();
  let left = limit;
  const take = (size: number): boolean => {
    const fits = size <= left;
    left = Math.max(0, left - size);
    return fits;
  };
  const table = symbolTables((path, id) => left > 0 ? readFile(path, id, take) : null);
  const out = new Writer();
  for (const f of top) if (f.field !== 3 && f.field !== 4 && f.field !== 6) out.field(f);
  for (const f of top.filter((x) => x.field === 4)) {
    const l = readFields(f.value as Uint8Array);
    const m = maps.get(num(l, 2));
    const address = Number(num(l, 3));
    if (!m || l.some((x) => x.field === 4) || address < m.start || address >= m.limit) {
      out.bytes(4, f.value as Uint8Array);
      continue;
    }
    let name: string | null = null;
    if (m.file !== '' && !m.file.startsWith('[')) {
      const file = address - m.start + m.offset;
      const t = table(m.file, m.buildId);
      const segment = t?.loads.find((s) => s.offset <= file && file < s.offset + s.filesz);
      name = t && segment ? symbolAt(t, file - segment.offset + segment.vaddr) : null;
      if (name !== null) m.named++;
      else m.fallback++;
      name ??= `${m.file}+0x${file.toString(16)}`;
    } else {
      m.fallback++;
      name = `${m.file || '[anon]'}+0x${(address - m.start).toString(16)}`;
    }
    const key = `${m.file}\0${name}`;
    let id = functions.get(key);
    if (id === undefined) {
      id = nextFunction++;
      functions.set(key, id);
      const n = intern(name);
      out.bytes(5, new Writer().uint(1, id).uint(2, n).uint(3, n).uint(4, m.file === '' ? 0 : intern(m.file)).done());
    }
    out.bytes(4, new Writer().uint(1, num(l, 1)).uint(2, num(l, 2)).uint(3, num(l, 3)).bytes(4, new Writer().uint(1, id).done()).uint(5, num(l, 5)).done());
  }
  for (const m of maps.values()) {
    const w = new Writer();
    for (const x of m.fields) if (x.field !== 7) w.field(x);
    const all = m.named > 0 && m.fallback === 0;
    out.bytes(3, w.uint(7, all || num(m.fields, 7) !== 0n ? 1 : 0).done());
  }
  const encoder = new TextEncoder();
  if (strings.length === 0) out.bytes(6, new Uint8Array(0));
  for (const f of top.filter((x) => x.field === 6)) out.bytes(6, f.value as Uint8Array);
  for (const s of added) out.bytes(6, encoder.encode(s));
  return out.done();
}

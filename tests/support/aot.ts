// The custom section armuser.aot of a bundle module (packAot of @armuser/core), for the tests that edit a bundle's index or give its index to
// another module.

const NAME = 'armuser.aot';
const RECORD = 4120;
const leb = (x: number): number[] => (x < 128 ? [x] : [(x & 0x7f) | 0x80, ...leb(x >>> 7)]);

/** The contents of the section of a bundle, as a view of its bytes: where a test edits the header (40 bytes) or a record (4120 bytes each). */
export function aotSection(bytes: Uint8Array): DataView {
  const readLeb = (at: number): [number, number] => {
    let v = 0, s = 0, x;
    do {
      x = bytes[at++];
      v |= (x & 0x7f) << s;
      s += 7;
    } while (x & 0x80);
    return [v >>> 0, at];
  };
  for (let at = 8; at < bytes.length;) {
    const [size, p] = readLeb(at + 1);
    if (bytes[at] === 0) {
      const [n, q] = readLeb(p);
      if (new TextDecoder().decode(bytes.subarray(q, q + n)) === NAME) return new DataView(bytes.buffer, bytes.byteOffset + q + n, size - (q + n - p));
    }
    at = p + size;
  }
  throw new Error(`no section ${NAME}`);
}

/** The module `bundle` without its section armuser.aot. */
export function withoutIndex(bundle: Uint8Array): Uint8Array<ArrayBuffer> {
  const v = aotSection(bundle);
  let at = 8;
  for (;;) {
    let size = 0, s = 0, p = at + 1, x;
    do {
      x = bundle[p++];
      size |= (x & 0x7f) << s;
      s += 7;
    } while (x & 0x80);
    if (p <= v.byteOffset - bundle.byteOffset && v.byteOffset - bundle.byteOffset < p + size) return new Uint8Array([...bundle.subarray(0, at), ...bundle.subarray(p + size)]);
    at = p + size;
  }
}

/** The module `base` with a section armuser.aot of the given contents. */
export function withIndex(base: Uint8Array, contents: Uint8Array): Uint8Array<ArrayBuffer> {
  const payload = [...leb(NAME.length), ...new TextEncoder().encode(NAME), ...contents];
  return new Uint8Array([...base, 0, ...leb(payload.length), ...payload]);
}

/** The contents of a section with the header of `bundle` and one record of zero words for each key (32 hexadecimal digits, in increasing order). */
export function indexOf(bundle: Uint8Array, keys: string[]): Uint8Array {
  const head = aotSection(bundle);
  const out = new Uint8Array(40 + keys.length * RECORD), v = new DataView(out.buffer);
  out.set(new Uint8Array(head.buffer, head.byteOffset, 40));
  v.setUint32(4, keys.length, true);
  keys.forEach((k, i) => {
    v.setBigUint64(40 + i * RECORD, BigInt('0x' + k.slice(0, 16)), true);
    v.setBigUint64(48 + i * RECORD, BigInt('0x' + k.slice(16)), true);
    v.setUint32(56 + i * RECORD, i, true);
  });
  return out;
}

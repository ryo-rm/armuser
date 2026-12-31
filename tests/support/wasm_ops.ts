// The floating-point instructions of a WebAssembly module: the JavaScript API compiles a module but does not list its instructions, so this
// walks the code section, skipping the immediates of the instructions of the core specification with SIMD, the bulk memory and conversion
// prefix (0xfc) and relaxed SIMD. An opcode it does not know throws.

export function wasmOps(...modules: Uint8Array[]): { float: boolean; relaxed: number[] } {
  const relaxed = new Set<number>();
  let float = false;
  for (const bytes of modules) scan(bytes, () => { float = true; }, (op) => relaxed.add(op));
  return { float, relaxed: [...relaxed].sort((a, b) => a - b) };
}

/** Instructions in the last function of a recorded page, after its shared helpers. */
export function pageOpcodes(bytes: Uint8Array): number[] {
  const ops: number[] = [];
  scan(bytes, () => {}, () => {}, ops);
  return ops;
}

function scan(bytes: Uint8Array, add: () => void, relaxed: (op: number) => void, page?: number[]): void {
  new WebAssembly.Module(bytes as Uint8Array<ArrayBuffer>); // valid, so the walk below only has to skip what it does not count
  let at = 8;
  const u = (): number => {
    let v = 0, shift = 0, b;
    do {
      b = bytes[at++];
      if (shift < 32) v |= (b & 0x7f) << shift;
      shift += 7;
    } while (b & 0x80);
    return v >>> 0;
  };
  while (at < bytes.length) {
    const id = bytes[at++], size = u(), end = at + size;
    if (id === 10) {
      for (let n = u(); n > 0; n--) {
        const bodyEnd = u() + at;
        for (let groups = u(); groups > 0; groups--) { u(); at++; }
        while (at < bodyEnd) {
          if (n === 1) page?.push(bytes[at]);
          instruction(add, relaxed, u, () => bytes[at++], (k) => { at += k; });
        }
      }
    }
    at = end;
  }
}

const isFloat = (op: number): boolean =>
  op === 0x2a || op === 0x2b || op === 0x38 || op === 0x39 || op === 0x43 || op === 0x44 || (op >= 0x5b && op <= 0x66) || (op >= 0x8b && op <= 0xa6) ||
  (op >= 0xa8 && op <= 0xab) || (op >= 0xae && op <= 0xbf);
const isFloatSimd = (op: number): boolean =>
  op === 0x13 || op === 0x14 || (op >= 0x1f && op <= 0x22) || (op >= 0x41 && op <= 0x4c) || op === 0x5e || op === 0x5f || (op >= 0x67 && op <= 0x6a) ||
  op === 0x74 || op === 0x75 || op === 0x7a || op === 0x94 || (op >= 0xe0 && op <= 0xff) || (op >= 0x101 && op <= 0x108) || (op >= 0x10d && op <= 0x110);

function instruction(add: () => void, relaxed: (op: number) => void, u: () => number, byte: () => number, skip: (k: number) => void): void {
  const op = byte();
  const memarg = (): void => { if (u() & 0x40) u(); u(); };
  if (isFloat(op)) add();
  if (op === 0xfd) {
    const s = u();
    if (isFloatSimd(s)) add();
    if (s >= 0x100) relaxed(s);
    if (s <= 0x0b || s === 0x5c || s === 0x5d) memarg();
    else if (s === 0x0c || s === 0x0d) skip(16);
    else if (s >= 0x15 && s <= 0x22) skip(1);
    else if (s >= 0x54 && s <= 0x5b) { memarg(); skip(1); }
    else if (s > 0x114) throw new Error(`unknown SIMD opcode 0x${s.toString(16)}`);
    return;
  }
  if (op === 0xfe) {
    const s = u();
    if (s === 3) byte(); // atomic.fence
    else if (s <= 2 || (s >= 0x10 && s <= 0x4e)) memarg();
    else throw new Error(`unknown atomic opcode ${s}`);
    return;
  }
  if (op === 0xfc) {
    const s = u();
    if (s <= 7) add();
    else if (s === 8 || s === 10 || s === 12 || s === 14) { u(); u(); }
    else if (s <= 17) u();
    else throw new Error(`unknown 0xfc opcode ${s}`);
    return;
  }
  if (op === 0x02 || op === 0x03 || op === 0x04) u(); // a block type: one byte or a type index, both read as a LEB
  else if (op === 0x0c || op === 0x0d || op === 0x10 || (op >= 0x20 && op <= 0x26) || op === 0xd2 || op === 0x12 || op === 0x3f || op === 0x40) u();
  else if (op === 0x0e) { for (let n = u(); n >= 0; n--) u(); }
  else if (op === 0x11 || op === 0x13) { u(); u(); }
  else if (op === 0x1c) { for (let n = u(); n > 0; n--) byte(); }
  else if (op >= 0x28 && op <= 0x3e) memarg();
  else if (op === 0x41 || op === 0x42) u();
  else if (op === 0x43) skip(4);
  else if (op === 0x44) skip(8);
  else if (op === 0xd0) byte();
  else if (!(op <= 0x01 || op === 0x05 || op === 0x0b || op === 0x0f || op === 0x1a || op === 0x1b || (op >= 0x45 && op <= 0xc4) || op === 0xd1))
    throw new Error(`unknown opcode 0x${op.toString(16)}`);
}

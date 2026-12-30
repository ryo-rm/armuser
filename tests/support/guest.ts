// Hand-assembled guests and modules, for the tests that need a program of a few instructions or a module of another version.

// A static ET_EXEC AArch64 file with one PT_LOAD segment at 0x400000 that holds the headers and the code. The entry point is 0x400078.
export function tinyElf(words: number[], tail = ''): Buffer<ArrayBuffer> {
  const code = Buffer.alloc(words.length * 4);
  words.forEach((w, i) => code.writeUInt32LE(w, i * 4));
  const body = Buffer.concat([code, Buffer.from(tail)]);
  const h = Buffer.alloc(120);
  h.write('\x7fELF\x02\x01\x01', 0, 'latin1');
  h.writeUInt16LE(2, 16); h.writeUInt16LE(183, 18); h.writeUInt32LE(1, 20);       // ET_EXEC, EM_AARCH64, EV_CURRENT
  h.writeBigUInt64LE(0x400078n, 24); h.writeBigUInt64LE(64n, 32);                 // e_entry, e_phoff
  h.writeUInt16LE(64, 52); h.writeUInt16LE(56, 54); h.writeUInt16LE(1, 56);       // e_ehsize, e_phentsize, e_phnum
  h.writeUInt32LE(1, 64); h.writeUInt32LE(5, 68);                                 // PT_LOAD, PF_R | PF_X
  h.writeBigUInt64LE(0x400000n, 80); h.writeBigUInt64LE(0x400000n, 88);           // p_vaddr, p_paddr (p_offset is 0)
  h.writeBigUInt64LE(BigInt(120 + body.length), 96); h.writeBigUInt64LE(BigInt(120 + body.length), 104); h.writeBigUInt64LE(0x1000n, 112);
  return Buffer.concat([h, body]);
}
export const movz = (reg: number, imm: number): number => (0xd2800000 | (imm << 5) | reg) >>> 0;
export const SVC = 0xd4000001;
export const movk = (reg: number, imm: number, hw: number): number => (0xf2800000 | (hw << 21) | (imm << 5) | reg) >>> 0;
export const B_SELF = 0x14000000;   // b .
const MOVN_X4_0 = 0x92800004;   // movn x4, #0: x4 = -1
// A zero old size duplicates a shared mapping. An unmapped source would fail with EFAULT before reaching the unsupported operation.
export const duplicateSharedMapping = (): number[] => [
  movz(0, 0), movz(1, 4096), movz(2, 3), movz(3, 0x21), MOVN_X4_0, movz(5, 0), movz(8, 222), SVC,
  movz(1, 0), movz(2, 4096), movz(3, 1), movz(8, 216), SVC,
];
const MOV_X1_X0 = 0xaa0003e1;
/** A guest that writes 1 MiB to standard output in each call, for ever: mmap(0, 1 MiB, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0) and then write(1, buf, 1 MiB) in a loop. */
export const floodElf = (): Buffer<ArrayBuffer> => tinyElf([
  movz(0, 0), movz(1, 0), movk(1, 16, 1), movz(2, 3), movz(3, 0x22), MOVN_X4_0, movz(5, 0), movz(8, 222), SVC, MOV_X1_X0,
  movz(0, 1), movz(2, 0), movk(2, 16, 1), movz(8, 64), SVC, 0x14000000 | ((-5) & 0x3ffffff),
]);

// A module whose only export is armu_version, which returns the value: what a loader reads of a module of another release before it refuses it.
export function versionModule(value: number): Uint8Array<ArrayBuffer> {
  const leb: number[] = [];
  for (let v = value; ; ) {
    const byte = v & 0x7f;
    v >>= 7;
    if ((v === 0 && !(byte & 0x40)) || (v === -1 && byte & 0x40)) { leb.push(byte); break; }
    leb.push(byte | 0x80);
  }
  const body = [0, 0x41, ...leb, 0x0b];
  return new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 5, 1, 0x60, 0, 1, 0x7f, 3, 2, 1, 0, 7, 16, 1, 12, ...Buffer.from('armu_version'), 0, 0, 10, body.length + 2, 1, body.length, ...body]);
}

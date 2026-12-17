/** Instruction words as the bytes of little-endian code. */
export function words(...w: number[]): Uint8Array<ArrayBuffer> {
  const b = new Uint8Array(4 * w.length);
  w.forEach((x, i) => new DataView(b.buffer).setUint32(4 * i, x, true));
  return b;
}

export const ADD_X0_X1_3 = 0x91000c20, SVC_123 = 0xd4002461, LDR_X0_X1 = 0xf9400020, UDF = 0x00000000;
export const CODE = 0x400000n;
export const RWX = { read: true, write: true, execute: true };

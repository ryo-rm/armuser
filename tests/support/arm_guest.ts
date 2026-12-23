export const elf = new Uint8Array(4096);
elf.set([0x7f, 69, 76, 70, 1, 1, 1]);
export function words(image: Uint8Array, offset: number, values: number[]): void {
  const view = new DataView(image.buffer, image.byteOffset, image.byteLength);
  values.forEach((value, i) => view.setUint32(offset + i * 4, value, true));
}
words(elf, 16, [40 << 16 | 2, 1, 0x10100, 52, 0, 0x05000000, 32 << 16 | 52, 1]);
words(elf, 52, [1, 0, 0x10000, 0, 4096, 4096, 5, 4096]);
words(elf, 256, [0xe3a00001, 0xe28f1010, 0xe3a02003, 0xe3a07004, 0xef000000, 0xe3a07001, 0xef000000, 0x0a0041]);

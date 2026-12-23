// Only the ELF magic and class are needed to refuse a 64-bit-only operation.
export function isElf32(bytes: Uint8Array): boolean {
  return bytes[0] === 0x7f && bytes[1] === 0x45 && bytes[2] === 0x4c && bytes[3] === 0x46 && bytes[4] === 1;
}

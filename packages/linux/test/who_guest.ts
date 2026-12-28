// A guest that tells how it was started, and the reading of what it says.
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';

const sys = (number: number): number[] => [movz(8, number), SVC];
const strSp = (offset: number): number => (0xb9000000 | ((offset / 4) << 10) | (31 << 5)) >>> 0;   // str w0, [sp, #offset]

/** Writes 96 bytes to standard output: the working directory (64), the user, the group and up to six supplementary groups. */
export const WHO: Buffer<ArrayBuffer> = tinyElf([
  0xd10203ff,                                        // sub sp, sp, #128
  0x910003e0, movz(1, 64), ...sys(17),               // getcwd(sp, 64)
  ...sys(174), strSp(64),                            // getuid
  ...sys(176), strSp(68),                            // getgid
  movz(0, 6), 0x910123e1, ...sys(158),               // getgroups(6, sp + 72)
  movz(0, 1), 0x910003e1, movz(2, 96), ...sys(64),   // write(1, sp, 96)
  movz(0, 0), ...sys(94),
]);

export function whoSaid(chunks: Uint8Array[]): { cwd: string; uid: number; gid: number; groups: number[] } {
  const all = Buffer.concat(chunks);
  const words = [64, 68, 72, 76, 80].map((at) => all.readUInt32LE(at));
  return { cwd: all.subarray(0, all.indexOf(0)).toString(), uid: words[0], gid: words[1], groups: words.slice(2).filter((g) => g !== 0) };
}

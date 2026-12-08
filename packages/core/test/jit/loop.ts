// The record loops of the comparisons (driver.ts) with no import of Node's, so that a worker with Buffer (nodejs_compat) runs them as well (fp_worker.ts):
// pseudo-random words, a guest loop over records in a direct region, and the first record where two outputs differ.
import type { Core } from '@armuser/core';

/** The first record of `size` bytes where a and b differ, or -1. */
export function firstDiff(a: Uint8Array, b: Uint8Array, size: number): number {
  if (Buffer.compare(a, b) === 0) return -1;
  for (let k = 0; k * size < Math.max(a.length, b.length); k++) if (Buffer.compare(a.subarray(k * size, (k + 1) * size), b.subarray(k * size, (k + 1) * size)) !== 0) return k;
  return -1;
}

/** n pseudo-random words of the seed (xorshift32), the same on every run. */
export function words(n: number, seed: number): Uint32Array {
  const r = new Uint32Array(n);
  let s = (seed * 0x9e3779b1 + 1) >>> 0 || 1;
  for (let i = 0; i < n; i++) {
    s ^= s << 13; s >>>= 0;
    s ^= s >>> 17;
    s ^= s << 5; s >>>= 0;
    r[i] = s;
  }
  return r;
}

/** What a run of a record loop leaves: the records it wrote, its input records (stores write into them) and the saved cpu state. */
export type LoopRun = { out: Buffer; input: Buffer; state: Buffer };
const CODE = 0x10000n, IN = 0x100000n, END = 0x1000000n;
/**
 * The guest record loop `code` at 0x10000 in a direct region, x0 at the n input records, x1 at the output records (outBytes in all) right
 * after them, x2 = n; it ends at the brk that is its last word.
 */
export function runLoop(core: Core, code: Buffer, input: Uint8Array, n: number, outBytes: number): LoopRun {
  const e = core.newEngine();
  try {
    e.mapDirect(CODE, END - CODE, { read: true, write: true, execute: true });
    const cpu = e.newCpu();
    const out = IN + BigInt(input.length);
    e.write(CODE, code);
    e.write(IN, input);
    cpu.state.setX(0, IN); cpu.state.setX(1, out); cpu.state.setX(2, BigInt(n)); cpu.state.pc = CODE;
    const ev = cpu.run();
    const brk = CODE + BigInt(code.length - 4);
    if (!(ev.kind === 'fault' && ev.fault === 'brk' && ev.addr === brk)) throw new Error('unexpected event ' + JSON.stringify(ev, (_, v) => (typeof v === 'bigint' ? String(v) : v)));
    return { out: Buffer.from(e.read(out, outBytes)), input: Buffer.from(e.read(IN, input.length)), state: Buffer.from(cpu.state.save()) };
  } finally {
    e.free();
  }
}

/** The bytes of an output record of the integer loop. */
export const INTEGER_RECORD = 8;
/** A guest loop of integer instructions: for each input word, `x ^= x >> 29; x += x << 7; x *= x`, written to the output; the brk ends it (runLoop). */
export function integerLoop(): Buffer {
  const w = [0xf9400003, 0xca437463, 0x8b031c63, 0x9b037c63, 0xf9000023, // ldr x3, [x0]; eor x3, x3, x3, lsr #29; add x3, x3, x3, lsl #7; mul x3, x3, x3; str x3, [x1]
    0x91002000, 0x91002021, 0xf1000442]; // add x0, x0, #8; add x1, x1, #8; subs x2, x2, #1
  w.push((0x54000001 | ((-w.length & 0x7ffff) << 5)) >>> 0, 0xd4200000); // b.ne loop; brk #0
  return Buffer.from(new Uint32Array(w).buffer);
}
/** `n` input words of the integer loop. */
export function integerInput(n: number): Uint8Array {
  return new Uint8Array(words(2 * n, 9).buffer);
}

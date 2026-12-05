// merge_vectors.ts OUT IN1 IN2 ... : concatenates vector files recorded by difftest (same stub, same addresses) into one; case numbers of later files are shifted.
// The header word at 32..40 (the recording process's TPIDR_EL0, a CPU number on macOS) may differ: the first file's is kept; no tested form reads it (mrs TPIDR_EL0 is excluded by name).
import fs from 'node:fs';

function fail(message: string): never {
  process.stderr.write(message + '\n');
  process.exit(1);
}
const [outName, ...inputs] = process.argv.slice(2);
if (!outName) fail('usage: node tests/difftest/merge_vectors.ts OUT IN1 IN2 ...');
const out = fs.openSync(outName, 'w');
const u32 = (d: Buffer, o: number): number => {
  if (o + 4 > d.length) fail('RED: a record is cut short');
  return d.readUInt32LE(o);
};
const words = (...xs: number[]): Buffer => {
  const b = Buffer.alloc(4 * xs.length);
  xs.forEach((x, i) => {
    if (x > 0xffffffff) fail('RED: a case number does not fit in 32 bits');
    b.writeUInt32LE(x, 4 * i);
  });
  return b;
};
let ncases = 0, nvec = 0;
let head: Buffer | null = null;
for (const fn of inputs) {
  const d = fs.readFileSync(fn);
  const hl = 40 + u32(d, 8);
  if (head === null) {
    head = d.subarray(0, hl);
    fs.writeSync(out, head);
  } else if (!Buffer.concat([d.subarray(0, 32), d.subarray(40, hl)]).equals(Buffer.concat([head.subarray(0, 32), head.subarray(40)]))) {
    fail(`RED: header of ${fn} differs from the first file`);
  }
  let o = hl, ended = false, fc = 0, fv = 0;
  const add = ncases;
  while (o < d.length) {
    if (ended) fail(`RED: bytes after the end record in ${fn}`);
    const tag = u32(d, o);
    if (tag === 0x45534143) {   // CASE: nwords, ninputs, formlen
      const nw = u32(d, o + 4), nin = u32(d, o + 8), fl = u32(d, o + 12);
      const n = 16 + 8 * nw + 8 * nin + fl;
      ncases++; fc++;
      fs.writeSync(out, d.subarray(o, o + n));
      o += n;
    } else if (tag === 0x54434556) {   // VECT: case, t, nruns; seed, Ctx (784), runs
      const ci = u32(d, o + 4), t = u32(d, o + 8), nr = u32(d, o + 12);
      let q = o + 16 + 8 + 784;
      for (let i = 0; i < nr; i++) {
        const ln = u32(d, q + 4);
        q += 8 + ln;
      }
      fv++; nvec++;
      fs.writeSync(out, words(tag, ci + add, t, nr));
      fs.writeSync(out, d.subarray(o + 16, q));
      o = q;
    } else if (tag === 0x56444e45) {   // ENDV: the counts of the file; the merged file gets its own
      const cc = u32(d, o + 4), v = u32(d, o + 8);
      u32(d, o + 12);
      if (cc !== fc || v !== fv) fail(`RED: ${fn} holds ${fc} cases and ${fv} vectors, its end record says ${cc} and ${v}`);
      ended = true;
      o += 16;
    } else {
      fail(`RED: bad record tag ${tag.toString(16).padStart(8, '0')} in ${fn} at ${o}`);
    }
  }
  if (!ended) fail(`RED: ${fn} has no end record: it was cut`);
}
fs.writeSync(out, words(0x56444e45, ncases, nvec, 0));
fs.closeSync(out);

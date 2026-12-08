// The modules with compiled code of @armuser/core as installed from its tarball (test/packed.test.ts): one loop of integer and single-precision
// arithmetic run by the interpreter of armuser_core.wasm, by the compiler of armuser_core_jit.wasm at threshold 0 recording its pages, and by
// armuser_core_aot.wasm with those pages packed by packAot and installed. Prints the state each run leaves and the counters of compiled code as JSON.
// It runs in the project that installs the tarballs, so it crosses the zones of .fallowrc.json.
// fallow-ignore-file boundary-violation
import fs from 'node:fs';
import { loadCore, packAot, type AotPage, type EngineOptions, type JitStats } from '@armuser/core';

const BASE = 0x400000n;
const WORDS = [
  0xd2800000,   // mov x0, #0
  0xd2807d02,   // mov x2, #1000
  0x1e2e1000,   // fmov s0, #1.0
  0x1e2c1001,   // fmov s1, #0.5
  0x8b020000,   // loop: add x0, x0, x2
  0x1e212800,   // fadd s0, s0, s1
  0x1e210802,   // fmul s2, s0, s1
  0xf1000442,   // subs x2, x2, #1
  0x54ffff81,   // b.ne loop
  0xd4000001,   // svc #0
];
const file = (name: string): Buffer => fs.readFileSync(new URL(import.meta.resolve(`@armuser/core/${name}`)));

async function run(name: string, options: EngineOptions): Promise<{ event: unknown; x0: string; state: string; stats: JitStats | null }> {
  const core = await loadCore({ module: file(name) });
  const engine = core.newEngine(options);
  engine.map(BASE, 65536n, { read: true, write: true, execute: true });
  const code = new DataView(new ArrayBuffer(4 * WORDS.length));
  WORDS.forEach((w, i) => code.setUint32(4 * i, w, true));
  engine.write(BASE, new Uint8Array(code.buffer));
  const cpu = engine.newCpu();
  cpu.state.pc = BASE;
  const event = cpu.run();
  const out = { event, x0: String(cpu.state.x(0)), state: Buffer.from(cpu.state.save()).toString('hex'), stats: options.jit || options.aot ? engine.jitStats() : null };
  cpu.free();
  engine.free();
  return out;
}

const pages: AotPage[] = [];
const interp = await run('armuser_core.wasm', {});
const jit = await run('armuser_core_jit.wasm', { jit: { threshold: 0 }, aotRecord: (p) => void pages.push(p) });
const bundles = packAot(pages).map((b) => new WebAssembly.Module(b as Uint8Array<ArrayBuffer>));
const aot = await run('armuser_core_aot.wasm', { aot: bundles });
console.log(JSON.stringify({ interp, jit, aot, pages: pages.length, bundles: bundles.length }));

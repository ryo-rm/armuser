import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { loadavg } from 'node:os';
import { loadCore } from '@armuser/core';

const [mod, name, mode, initial = '16'] = process.argv.slice(2);
const interp = mode === 'interp' && name === 'tile';
if (!['math', 'clear', 'rotate', 'extra', 'engine', 'locks', 'lse', 'tile'].includes(name) || (!['count', 'time'].includes(mode) && !interp)) throw new Error('expected MODULE math|clear|rotate|extra|engine|locks|lse|tile time|count|interp [initial FPSR]');
const core = await loadCore({ module: readFileSync(mod) });
const path = 'build/jit/neon/' + name;
const lock = name === 'locks' || name === 'lse';
const count = mode === 'count', calls = {};
if (count) {
  const instructions = new Map();
  for (const line of readFileSync(path + '.txt', 'utf8').split('\n')) {
    const match = /^\s*([0-9a-f]+):\s+[0-9a-f]+\s+(.+)/u.exec(line);
    if (match) instructions.set((parseInt(match[1], 16) & 4095) / 4, match[2].replace(/\s+/gu, ' '));
  }
  const x = core.x;
  core.x = { ...x, armu_jit_step: (...args) => {
    const key = instructions.get(args[2]);
    calls[key] = (calls[key] ?? 0) + 1;
    return x.armu_jit_step(...args);
  } };
}
using engine = core.newEngine(interp ? {} : { jit: { threshold: 0 } });
engine.map(0x10000, 4096, { read: true, execute: true });
engine.write(0x10000, readFileSync(path + '.bin'));
engine.map(0x20000, 8192, { read: true, write: true });
engine.write(0x20000, new Uint8Array(Float32Array.from({ length: 1024 }, (_, i) => 1.13 + (i % 19) * 0.043).buffer));
using cpu = engine.newCpu();

function run(n) {
  const s = cpu.state;
  s.pc = 0x10000n;
  s.fpsr = Number(initial);
  if (lock) {
    engine.write(0x20000, new Uint8Array(64));
    engine.write(0x21000, new Uint8Array(new Uint32Array([0, 0, 1, 0]).buffer));
    s.sp = 0x22000n;
  }
  s.setX(0, 0x20000);
  s.setX(1, 0x21000);
  s.setX(2, n);
  s.setX(5, 4);
  const before = interp ? 0 : engine.jitStats().insns, start = performance.now();
  const event = cpu.run();
  const elapsed = performance.now() - start, stats = interp ? null : engine.jitStats();
  const insns = interp ? 968 * n : stats.insns - before;
  if (lock) {
    const result = new DataView(engine.read(0x21000, 16).buffer);
    if (result.getBigUint64(0, true) !== BigInt(n) || result.getUint32(8, true) !== 1 || result.getUint32(12, true) !== 1) throw new Error('incorrect atomic updates');
  }
  if (name === 'tile') {
    const digest = createHash('sha256').update(engine.read(0x21000, 256)).digest('hex');
    if (digest !== '846a8724ca53cfeab09b86491b02a0baa11f8d5c8784e5ea2c8af5f0bfd1d911' || insns !== 968 * n) throw new Error('incorrect tile');
  }
  if (!insns || (!lock && s.x(2) !== 0n) || event.fault !== 'brk') throw new Error('guest did not finish');
  return { mod, name, initial, insns, codeBytes: stats?.codeBytes, load: loadavg()[0],
    ...(count ? { rate: Object.values(calls).reduce((a, b) => a + b, 0) * 1000 / insns, calls } : { ns: elapsed * 1e6 / insns }) };
}
const [warmup, iterations] = interp ? [50, 1000] : name === 'tile' ? [5000, 200000] : name === 'rotate' ? [4000, 100000] : [50000, 1000000];
if (!count) run(warmup);
console.log(JSON.stringify(run(count ? 1000 : iterations)));

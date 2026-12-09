// The bundles of the test of code compiled ahead of time on workers (tests/unit/test_threads.cpp, ARMUSER_THREADS_BUNDLES): the pages of the
// xorshift loop that the threaded program with compiled code records, packed (packAot of @armuser/core) into shared.wasm, and the same loop
// recorded by the core module without shared memory, packed into plain.wasm.
// node threads_bundles.mjs OUT_DIR THREADED_PROGRAM PLAIN_JIT_MODULE
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { loadCore, packAot } from '@armuser/core';

const [out, program, plainModule] = process.argv.slice(2);
fs.mkdirSync(out, { recursive: true });
const write = (name, pages) => {
  const bundles = packAot(pages);
  if (bundles.length !== 1) throw new Error(`${name}: ${bundles.length} bundles, not 1`);
  fs.writeFileSync(path.join(out, name), bundles[0]);
};

// The threaded program records its pages into a file of JSON lines.
const lines = path.join(out, 'pages.jsonl');
fs.rmSync(lines, { force: true });
const run = spawnSync(process.execPath, [program, '--test-case=test_record_the_pages_of_the_xorshift_loop'], {
  env: { ...process.env, ARMUSER_THREADS_RECORD: lines }, stdio: 'inherit',
});
if (run.status !== 0 || !fs.existsSync(lines)) throw new Error(`${program} recorded no pages (status ${run.status})`);
const bytes = (hex) => Uint8Array.from(Buffer.from(hex, 'hex'));
const shared = fs.readFileSync(lines, 'utf8').trim().split('\n').map((l) => JSON.parse(l)).map((p) => ({
  key: p.key, base: BigInt(p.base), code: bytes(p.code), words: bytes(p.words),
  header: { ...p.header, version: BigInt(p.header.version), features: BigInt(p.header.features), layout: BigInt(p.header.layout) },
}));
write('shared.wasm', shared);

// The same program on the core without shared memory: x1 = 1, 1000 rounds, at the base of the program's direct region, ending at once (x7 at its first word).
const XORSHIFT = [0xca013421, 0xca411c21, 0xca014421, 0x8b010042, 0xf10004a5, 0x54ffff61, 0xc8dffce6, 0xb4ffffe6, 0xd4000001];
const plain = [];
const core = await loadCore({ module: new WebAssembly.Module(fs.readFileSync(plainModule)) });
const e = core.newEngine({ jit: { threshold: 0 }, aotRecord: (p) => void plain.push(p) });
const base = shared[0].base;
e.map(base, 4096, { read: true, write: true, execute: true });
e.write(base, new Uint8Array(Uint32Array.from(XORSHIFT).buffer));
const cpu = e.newCpu();
cpu.state.pc = base;
cpu.state.setX(1, 1n);
cpu.state.setX(5, 1000n);
cpu.state.setX(7, base);
const ev = cpu.run();
if (ev.kind !== 'syscall') throw new Error(`the plain run ended with ${ev.kind}`);
e.free();
write('plain.wasm', plain);

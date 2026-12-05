// The core as a standalone wasm32 or memory64 module, with no JavaScript glue: it may import only the allocator, it holds no panicking path, and it runs guest code.
// Run: node standalone.mjs LINKED.wasm OPTIMIZED.wasm [memory64]   (the module as the linker wrote it, with function names, and the same module after wasm-opt)
import assert from 'node:assert/strict';
import fs from 'node:fs';
const version = JSON.parse(fs.readFileSync(new URL('../../packages/linux/package.json', import.meta.url), 'utf8')).version.split('.').map(Number);

// In a memory64 module a pointer or size is a BigInt at the exports and imports, and the memory grows in BigInt pages. big converts what goes in.
const wide = process.argv[4] === 'memory64';
const big = wide ? BigInt : Number;

// A panicking path would show as a function of the panic machinery. The name section must be there, or the check has seen nothing.
const linked = new WebAssembly.Module(fs.readFileSync(process.argv[2]));
const names = WebAssembly.Module.customSections(linked, 'name').map((b) => Buffer.from(b).toString('latin1')).join('');
assert.ok(names.includes('armu_cpu_run'), 'the linked module has function names');
assert.ok(!names.includes('panic'), 'the core holds no panicking path');

const allowed = new Set(['env.calloc', 'env.free']);
const module = new WebAssembly.Module(fs.readFileSync(process.argv[3]));
const imports = WebAssembly.Module.imports(module).map((i) => `${i.module}.${i.name}`);
assert.deepEqual(imports.filter((name) => !allowed.has(name)), [], 'the core imports only the allocator');

// A bump allocator in pages grown above the module's own memory, which has nothing to give while `refuse` is set. free does nothing: the test
// allocates a handful of blocks.
let core, top = 0, refuse = false;
const calloc = (n, size) => {
  if (refuse) return big(0);
  const bytes = (Number(n * size) + 15) & ~15;
  const memory = core.memory;
  if (top === 0) top = memory.buffer.byteLength;
  const need = top + bytes - memory.buffer.byteLength;
  if (need > 0) memory.grow(big(Math.ceil(need / 65536)));
  const p = top;
  top += bytes;
  new Uint8Array(memory.buffer, p, bytes).fill(0);
  return big(p);
};
core = new WebAssembly.Instance(module, { env: { calloc, free: () => {} } }).exports;

assert.equal(core.armu_version(), (version[0] << 16) | (version[1] << 8) | version[2]);

// armu_config, an engine, a 64 KiB direct region at 0x400000, a cpu.
const view = () => new DataView(core.memory.buffer);
const cfg = calloc(big(1), big(24)), out = calloc(big(1), big(8)), ev = calloc(big(1), big(64)), guest = calloc(big(1), big(65536 + 4096));
const host = (Number(guest) + 4095) & ~4095;
const pointerAt = (at) => (wide ? view().getBigUint64(Number(at), true) : view().getUint32(at, true));
const c = Number(cfg);
view().setUint32(c, wide ? 24 : 20, true);     // armu_config.size: size, code_chunk_insns, a pointer, two words
assert.equal(core.armu_engine_new(cfg, out), 0);
const engine = pointerAt(out);
assert.equal(core.armu_mem_map_direct(engine, 0x400000n, 65536n, big(host), 7), 0);
assert.equal(core.armu_cpu_new(engine, out), 0);
const cpu = pointerAt(out);
const state = Number(core.armu_cpu_state_ptr(cpu));

view().setUint32(host, 0x91000c20, true);      // add x0, x1, #3
view().setUint32(host + 4, 0xd4002461, true);  // svc #0x123
view().setBigUint64(state + 8, 10n, true);     // x1
view().setBigUint64(state + 256, 0x400000n, true);  // pc
const e = Number(ev);
assert.equal(core.armu_cpu_run(cpu, 0n, 0, ev), 0);
assert.equal(view().getUint32(e, true), 2, 'ARMU_EV_SYSCALL');
assert.equal(view().getUint32(e + 4, true), 0x123);
assert.equal(view().getBigUint64(state, true), 13n);
assert.equal(view().getBigUint64(state + 256, true), 0x400008n);

// An allocator without memory while code is decoded: the run returns ARMU_ERR_NOMEM and the cpu stays at the instruction, and the same run succeeds
// once the allocator has memory again. With whole pages the page itself is what cannot be had; with chunks it is the chunk of a page that is
// there (a word of the page ran before, in another chunk), when the block the engine took chunks from is used up.
for (const words of [0, 32, 512, 1024]) {
  view().setUint32(c + 4, words, true);        // armu_config.code_chunk_insns
  assert.equal(core.armu_engine_new(cfg, out), 0);
  const eng = pointerAt(out);
  assert.equal(core.armu_mem_map_direct(eng, 0x400000n, 65536n, big(host), 7), 0);
  assert.equal(core.armu_cpu_new(eng, out), 0);
  const cpu2 = pointerAt(out), st = Number(core.armu_cpu_state_ptr(cpu2));
  const runAt = (pc) => {
    view().setBigUint64(st + 256, pc, true);
    assert.equal(core.armu_cpu_run(cpu2, 0n, 0, ev), 0);
    return [view().getUint32(e, true), view().getUint32(e + 4, true), view().getBigUint64(st + 256, true)];
  };
  view().setUint32(host + 0x1000, 0xd4002461, true);         // a page of its own: svc #0x123 in its first chunk
  view().setUint32(host + 0x1000 + 0xffc, 0xd4002461, true); // and in its last
  const whole = words === 0 || words === 1024;
  if (!whole) {
    assert.deepEqual(runAt(0x401000n), [2, 0x123, 0x401004n]);   // the page is there, with its first chunk
    // The engine took a block of the chunks of one page for that chunk (mem.h): code of another page uses up the rest of the block.
    for (let k = 0; k < 1024 / words - 1; k++) {
      view().setUint32(host + 0x2000 + 4 * words * k, 0xd4002461, true);
      assert.deepEqual(runAt(0x402000n + BigInt(4 * words * k)), [2, 0x123, 0x402004n + BigInt(4 * words * k)]);
    }
  }
  const before = core.armu_code_cache_bytes(eng);
  refuse = true;
  view().setBigUint64(st + 256, 0x401ffcn, true);
  assert.equal(core.armu_cpu_run(cpu2, 0n, 0, ev), -4099, 'ARMU_ERR_NOMEM: a failure of the host is no event of the guest');
  assert.equal(view().getBigUint64(st + 256, true), 0x401ffcn, 'pc at the instruction');
  assert.equal(core.armu_code_cache_bytes(eng), before, 'a fetch that failed holds nothing');
  refuse = false;
  assert.deepEqual(runAt(0x401ffcn), [2, 0x123, 0x402000n]);
  assert.ok(core.armu_code_cache_bytes(eng) > before);
  core.armu_cpu_free(cpu2);
  core.armu_engine_free(eng);
}

console.log(`standalone core: ${imports.length} imports (${imports.join(', ')}), ${fs.statSync(process.argv[3]).size} bytes`);

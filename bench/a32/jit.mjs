import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { basename, dirname } from 'node:path';
import { WASI } from 'node:wasi';

const replay = process.argv.includes('--replay');
const cache = new Map();
const work = process.argv.indexOf('--work');
const linux = work >= 0 || process.argv.includes('--linux');
const guest = process.argv[work + 1];
const preopens = work >= 0 ? { guest: dirname(guest), data: 'build/loops' } : linux ? { tests: 'build/loops', static: process.env.ARMUSER_A32_GUESTS, dynamic: process.env.ARMUSER_A32_DYN_GUESTS } : {};
const options = { version: 'preview1', preopens };
if (work >= 0) options.args = ['work', `guest/${basename(guest)}`, ...process.argv.slice(work + 2)];
if (replay) {
  preopens.inputs = process.env.ARMUSER_A32_CORPUS;
  preopens.recording = process.env.ARMUSER_A32_RECORDING;
  options.env = {
    ARMUSER_A32_CORPUS: 'inputs',
    ARMUSER_A32_RECORDING: 'recording',
    ARMUSER_A32_FORMAT: process.env.ARMUSER_A32_FORMAT,
  };
  if (process.env.ARMUSER_A32_DIAGNOSE) options.env.ARMUSER_A32_DIAGNOSE = '1';
}
const wasi = new WASI(options);
const module = new WebAssembly.Module(readFileSync(replay ? `${process.env.CARGO_TARGET_DIR}/replay.wasm` : linux ? 'build/loops/linux.wasm' : 'build/loops/jit.wasm'));
const env = {
  armu_jit_load(_engine, slot, count, ptr, size) {
    assert.equal(count, 1);
    // Repeated register samples often emit identical code. Only the
    // trailing arm custom section (the full page hash) may differ.
    const code = Buffer.from(mem.buffer, ptr, size);
    const key = replay && code.toString('latin1', 0, size - 23);
    if (replay && cache.has(key)) {
      tab.set(slot, cache.get(key));
      return 0;
    }
    const page = new WebAssembly.Module(code);
    const [header] = WebAssembly.Module.customSections(page, 'arm');
    assert.equal(header.byteLength, 17);
    const bytes = new Uint8Array(header);
    assert.equal(bytes[0], 2);
    assert.notDeepEqual(bytes.slice(1), new Uint8Array(16));
    tab.set(slot, new WebAssembly.Instance(page, { env: { mem, tab, step } }).exports.f);
    if (replay) {
      if (cache.size >= 512) cache.clear();
      cache.set(key, tab.get(slot));
    }
    return 0;
  },
  armu_jit_release(_engine, slot, count) {
    for (let i = 0; i < count; i++) tab.set(slot + i, null);
  },
  armu_aot_compare: assert.fail,
  armu_jit_recorded: assert.fail,
};
const imports = wasi.getImportObject();
if (process.argv.includes('--cpu')) {
  // Instant uses the WASI monotonic clock. Keep compilation on other
  // threads and time spent descheduled out of the execution samples.
  const host = imports.wasi_snapshot_preview1;
  const clock = host.clock_time_get;
  host.clock_time_get = (id, precision, ptr) => {
    if (id !== 1) return clock(id, precision, ptr);
    const { user, system } = process.threadCpuUsage();
    new DataView(mem.buffer).setBigUint64(ptr, BigInt(user + system) * 1000n, true);
    return 0;
  };
}
const instance = new WebAssembly.Instance(module, { ...imports, env });
const { memory: mem, __indirect_function_table: tab, armu_jit_step: step, armu_jit_slots: slots } = instance.exports;
const capacity = work >= 0 ? 4096 : linux ? 512 : 64;
assert.equal(slots(tab.grow(capacity), capacity), 0);
wasi.start(instance);

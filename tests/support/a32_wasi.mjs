import { assert } from 'vitest';
import { closeSync, openSync, readFileSync } from 'node:fs';
import { test } from './fixtures.ts';
import { join } from 'node:path';
import { WASI } from 'node:wasi';
import { readAot } from '@armuser/core';

function header(core, engine) {
  const ptr = core.calloc(1, 32);
  assert.equal(core.armu_aot_header(engine, ptr), 0);
  const v = new DataView(core.memory.buffer, ptr, 32);
  const h = {
    pointerWidth: v.getUint32(0, true),
    wasmFloat: Boolean(v.getUint32(4, true)),
    version: v.getBigUint64(8, true),
    features: v.getBigUint64(16, true),
    layout: v.getBigUint64(24, true),
  };
  core.free(ptr);
  return h;
}

export const wasiTest = test.extend('runWasi', ({ tempDir }) => {
  return (name, entry, env, bundle) => runWasi(tempDir, name, entry, env, bundle);
});

function runWasi(dir, name, entry, env = {}, bundle) {
  const path = join(process.env.ARMUSER_A32_WASI, name + '.wasm');
  const out = join(dir, 'out');
  const fd = openSync(out, 'w');
  try {
    const wasi = new WASI({ version: 'preview1', args: ['core', '--exact', entry, '--nocapture', ...(bundle ? ['--ignored'] : [])], env, returnOnExit: true, stdout: fd });
    let record;
    let compared = false;
    const host = {
      armu_jit_recorded(engine, key0, key1, base, ptr, size, words) {
        assert.equal(base, 0x1000n);
        assert.equal(record, undefined);
        const hex = x => BigInt.asUintN(64, x).toString(16).padStart(16, '0');
        const code = new Uint8Array(mem.buffer.slice(ptr, ptr + size));
        record = { key: hex(key0) + hex(key1), base, code, words: new Uint8Array(mem.buffer.slice(words, words + 4096)), header: header(instance.exports, engine) };
      },
      armu_jit_load(_engine, slot, count, ptr, size) {
        assert.equal(count, 1);
        const page = size ? new WebAssembly.Module(mem.buffer.slice(ptr, ptr + size)) : bundle;
        const loaded = new WebAssembly.Instance(page, { env: { mem, tab, step, tbase: slot } });
        if (size) tab.set(slot, loaded.exports.f);
        return 0;
      },
      armu_jit_release(_engine, slot) {
        tab.set(slot, null);
      },
      armu_aot_compare(engine, module, fn, ptr) {
        compared = true;
        assert.deepEqual([module, fn], [0, 0]);
        const index = readAot(bundle, header(instance.exports, engine));
        assert.deepEqual(new Uint8Array(mem.buffer.slice(ptr, ptr + 4096)), index.pages[0].words);
        return 0;
      },
    };
    const instance = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(path)), { ...wasi.getImportObject(), env: host });
    const { memory: mem, __indirect_function_table: tab, armu_jit_step: step, armu_jit_slots: slots } = instance.exports;
    assert.equal(slots(tab.grow(64), 64), 0);
    assert.equal(wasi.start(instance), 0);
    const text = readFileSync(out, 'utf8');
    assert.match(text, /test result: ok\. 1 passed;/, entry);
    assert.equal(compared, Boolean(bundle));
    return record;
  } finally {
    closeSync(fd);
  }
}

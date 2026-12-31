import assert from 'node:assert/strict';
import { closeSync, openSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { WASI, type WASIOptions } from 'node:wasi';
import type { AotHeader, AotPage, readAot } from '@armuser/core';

interface Exports extends WebAssembly.Exports {
  memory: WebAssembly.Memory;
  __indirect_function_table: WebAssembly.Table;
  armu_jit_step: CallableFunction;
  armu_jit_slots(base: number, count: number): number;
  armu_aot_header(engine: number, ptr: number): number;
  calloc(count: number, size: number): number;
  free(ptr: number): void;
}

function header(core: Exports, engine: number): AotHeader {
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

function execute(path: string, options: Pick<WASIOptions, 'args' | 'preopens' | 'env' | 'stdout'>,
  bundle?: WebAssembly.Module, readBundle?: typeof readAot): AotPage | undefined {
  const wasi = new WASI({ version: 'preview1', returnOnExit: true, ...options });
  const replay = !readBundle;
  const cache = options.preopens && new Map<string, WebAssembly.ExportValue>();
  let record: AotPage | undefined;
  let compared = false;
  const host = {
    armu_jit_recorded(engine: number, key0: bigint, key1: bigint, base: bigint, ptr: number, size: number, words: number) {
      assert.ok(!replay);
      assert.equal(base, 0x1000n);
      assert.equal(record, undefined);
      const hex = (x: bigint) => BigInt.asUintN(64, x).toString(16).padStart(16, '0');
      const code = new Uint8Array(mem.buffer.slice(ptr, ptr + size));
      record = { key: hex(key0) + hex(key1), base, code, words: new Uint8Array(mem.buffer.slice(words, words + 4096)), header: header(core, engine) };
    },
    armu_jit_load(_engine: number, slot: number, count: number, ptr: number, size: number) {
      assert.equal(count, 1);
      const bytes = Buffer.from(mem.buffer, ptr, size);
      // Register samples can differ only in the final custom section containing the page hash.
      const key = cache ? bytes.toString('latin1', 0, size - 23) : '';
      if (cache?.has(key)) {
        tab.set(slot, cache.get(key));
        return 0;
      }
      const page = size ? new WebAssembly.Module(bytes) : bundle;
      assert.ok(page);
      if (replay) {
        const [section] = WebAssembly.Module.customSections(page, 'arm');
        assert.equal(section.byteLength, 17);
        const header = new Uint8Array(section);
        assert.equal(header[0], 2);
        assert.notDeepEqual(header.slice(1), new Uint8Array(16));
      }
      const loaded = new WebAssembly.Instance(page, { env: { mem, tab, step, tbase: slot } });
      if (size) tab.set(slot, loaded.exports.f);
      if (cache) {
        if (cache.size >= 512) cache.clear();
        cache.set(key, loaded.exports.f);
      }
      return 0;
    },
    armu_jit_release(_engine: number, slot: number, count: number) {
      for (let i = 0; i < count; i++) tab.set(slot + i, null);
    },
    armu_aot_compare(engine: number, module: number, fn: number, ptr: number) {
      assert.ok(!replay);
      compared = true;
      assert.deepEqual([module, fn], [0, 0]);
      assert.ok(bundle);
      const index = readBundle(bundle, header(core, engine));
      assert.deepEqual(new Uint8Array(mem.buffer.slice(ptr, ptr + 4096)), index.pages[0].words);
      return 0;
    },
  };
  const instance = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(path)), { ...wasi.getImportObject(), env: host });
  const core = instance.exports as Exports;
  const { memory: mem, __indirect_function_table: tab, armu_jit_step: step, armu_jit_slots: slots } = core;
  assert.equal(slots(tab.grow(64), 64), 0);
  assert.equal(wasi.start(instance), 0);
  assert.equal(compared, Boolean(bundle));
  return record;
}

if (import.meta.main) {
  const [, , file, ...args] = process.argv;
  const { ARMUSER_A32_CORPUS: inputs, ARMUSER_A32_RECORDING: recording, ARMUSER_A32_FORMAT, ARMUSER_A32_DIAGNOSE } = process.env;
  execute(file, {
    args: [file, ...args],
    preopens: inputs ? { inputs, recording } : undefined,
    env: inputs ? {
      ARMUSER_A32_CORPUS: 'inputs',
      ARMUSER_A32_RECORDING: 'recording',
      ARMUSER_A32_FORMAT,
      ...(ARMUSER_A32_DIAGNOSE && { ARMUSER_A32_DIAGNOSE: '1' }),
    } : {},
  });
  process.exit(0);
}

// Native replay runs without workspace packages.
const { test } = await import('./fixtures.ts');
const { readAot: readBundle } = await import('@armuser/core');
export const wasiTest = test.extend('runWasi', ({ tempDir }) =>
  (name: 'producer' | 'consumer' | 'linux', entry: string, env?: Record<string, string>, bundle?: WebAssembly.Module) => {
    const dir = process.env.ARMUSER_A32_WASI;
    assert.ok(dir);
    const out = join(tempDir, 'out');
    const stdout = openSync(out, 'w');
    try {
      const args = ['core', '--exact', entry, '--nocapture', ...(bundle ? ['--ignored'] : [])];
      const record = execute(join(dir, name + '.wasm'), { args, env, stdout }, bundle, readBundle);
      assert.match(readFileSync(out, 'utf8'), /test result: ok\. 1 passed;/, entry);
      return record;
    } finally {
      closeSync(stdout);
    }
  });

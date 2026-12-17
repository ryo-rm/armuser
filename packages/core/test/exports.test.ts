import fs from 'node:fs';
import { coreTest as test } from './fixtures.ts';
import { describe, expect, inject } from 'vitest';
import { wasmOps } from '../../../tests/support/wasm_ops.ts';
import { ENTRY_NAMES } from './entry_names.ts';

describe('the exports map', () => {
  test('exports the manifest of the package under its own name', async () => {
    const manifest = (await import('@armuser/core/package.json', { with: { type: 'json' } })).default as { name: string };
    expect(manifest.name).toBe('@armuser/core');
  });
});

describe('an entry', () => {
  test('the interpreter uses the configured floating-point arithmetic', ({ moduleBytes }) => {
    expect(wasmOps(moduleBytes)).toEqual({ float: process.env.ARMUSER_WASM_FLOAT === '1', relaxed: [] });
  });

  test.skipIf(!inject('compiled')).each(['jit', 'aot'])('armuser_core_%s.wasm uses wasm-float without relaxed SIMD', (kind) => {
    const bytes = fs.readFileSync(new URL(import.meta.resolve(`@armuser/core/armuser_core_${kind}.wasm`)));
    expect(wasmOps(bytes)).toEqual({ float: true, relaxed: [] });
  });

  test.each(Object.entries(ENTRY_NAMES))('%s exports exactly its names', async (specifier, names) => {
    expect(Object.keys(await import(specifier)).sort()).toEqual([...names].sort());
  });
});

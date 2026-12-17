import fs from 'node:fs';
import { describe, expect, inject } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { wasmOps } from '../../../tests/support/wasm_ops.ts';
import { ENTRY_NAMES } from './entry_names.ts';

const bytesOf = (specifier: string) => fs.readFileSync(new URL(import.meta.resolve(specifier)));
const test = base
  .extend('compiledModules', { scope: 'worker' }, ({ compiled }) => compiled ? {
    jit: bytesOf('@armuser/linux/armuser_linux_jit.wasm'),
    aot: bytesOf('@armuser/linux/armuser_linux_aot.wasm'),
  } : undefined);

describe('the exports map', () => {
  test('exports the manifest of the package under its own name', async () => {
    const manifest = (await import('@armuser/linux/package.json', { with: { type: 'json' } })).default as { name: string };
    expect(manifest.name).toBe('@armuser/linux');
  });
});

describe('an entry', () => {
  test.each(Object.entries(ENTRY_NAMES))('%s exports exactly its names', async (specifier, names) => {
    expect(Object.keys(await import(specifier)).sort()).toEqual([...names].sort());
  });

  test('the interpreters use the configured floating-point arithmetic', ({ moduleBytes, threadsBytes }) => {
    for (const bytes of [moduleBytes, threadsBytes]) {
      expect(wasmOps(bytes)).toEqual({ float: process.env.ARMUSER_WASM_FLOAT === '1', relaxed: [] });
    }
  });

  // A worker is given the module compiled and cannot hash it: the fingerprints stand for the bytes (cmake/fingerprint.cmake).
  test.skipIf(!inject('compiled')).for([['jit', 'jitModuleFingerprint'], ['aot', 'aotModuleFingerprint']] as const)('armuser_linux_%s.wasm has its fingerprint in @armuser/linux/fingerprint', async ([kind, name], { compiledModules }) => {
    const names = (await import('@armuser/linux/fingerprint')) as Record<string, string>;
    const { fingerprint } = await import('@armuser/linux');
    expect(wasmOps(compiledModules![kind])).toEqual({ float: true, relaxed: [] });
    expect(names[name]).toBe(await fingerprint(compiledModules![kind]));
  });

  test.skipIf(inject('compiled'))('@armuser/linux/fingerprint exports the fingerprints of the modules with compiled code as undefined', async () => {
    const names = (await import('@armuser/linux/fingerprint')) as Record<string, unknown>;
    expect([names.jitModuleFingerprint, names.aotModuleFingerprint]).toEqual([undefined, undefined]);
  });

  test('armuser_linux_threads.wasm has its fingerprint in @armuser/linux/fingerprint', async ({ threadsBytes }) => {
    const { threadsModuleFingerprint } = await import('@armuser/linux/fingerprint');
    const { fingerprint } = await import('@armuser/linux');
    expect(threadsModuleFingerprint).toBe(await fingerprint(threadsBytes));
  });

  test('armuser_ffi_musl.elf is an ELF file', ({ standIn }) => {
    expect([...standIn.subarray(0, 4)]).toEqual([0x7f, 0x45, 0x4c, 0x46]);
  });
});

// The entries of the package: the keys of its exports map, the names each entry exports, the files it ships as entries, and the manifest it exports under its own name.
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { ENTRY_NAMES } from './entry_names.ts';

// A build without ARMUSER_COMPILED_MODULES (cmake/tests.cmake) ships no module with compiled code, and its fingerprint module exports theirs as undefined.
const COMPILED = process.env.ARMUSER_COMPILED_MODULES !== 'OFF';

const bytesOf = (specifier: string): Uint8Array<ArrayBuffer> => new Uint8Array(fs.readFileSync(new URL(import.meta.resolve(specifier))));

describe('the exports map', () => {
  test('has the entries of the package and no other', () => {
    const { exports } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { exports: Record<string, unknown> };
    expect(Object.keys(exports)).toEqual(['.', './snapshot', './diagnostics', './host-node', './host-memory', './worker', './ffi', './armuser_linux.wasm', './armuser_linux_jit.wasm', './armuser_linux_aot.wasm', './armuser_linux_threads.wasm', './armuser_ffi_musl.elf', './fingerprint', './package.json']);
  });

  test('exports the manifest of the package under its own name', async () => {
    const manifest = (await import('@armuser/linux/package.json', { with: { type: 'json' } })).default as { name: string };
    expect(manifest.name).toBe('@armuser/linux');
  });
});

describe('an entry', () => {
  test.each(Object.entries(ENTRY_NAMES))('%s exports exactly its names', async (specifier, names) => {
    expect(Object.keys(await import(specifier)).sort()).toEqual([...names].sort());
  });

  test('armuser_linux.wasm is a valid WebAssembly module', () => {
    expect(WebAssembly.validate(bytesOf('@armuser/linux/armuser_linux.wasm'))).toBe(true);
  });

  // A worker is given the module compiled and cannot hash it: the fingerprints stand for the bytes (cmake/fingerprint.cmake).
  test.runIf(COMPILED).each([['jit', 'jitModuleFingerprint'], ['aot', 'aotModuleFingerprint']] as const)('armuser_linux_%s.wasm has its fingerprint in @armuser/linux/fingerprint', async (kind, name) => {
    const names = (await import('@armuser/linux/fingerprint')) as Record<string, string>;
    const { fingerprint } = await import('@armuser/linux');
    expect(names[name]).toBe(await fingerprint(bytesOf(`@armuser/linux/armuser_linux_${kind}.wasm`)));
  });

  test.runIf(!COMPILED)('@armuser/linux/fingerprint exports the fingerprints of the modules with compiled code as undefined', async () => {
    const names = (await import('@armuser/linux/fingerprint')) as Record<string, unknown>;
    expect([names.jitModuleFingerprint, names.aotModuleFingerprint]).toEqual([undefined, undefined]);
  });

  test('armuser_linux_threads.wasm has its fingerprint in @armuser/linux/fingerprint', async () => {
    const { threadsModuleFingerprint } = await import('@armuser/linux/fingerprint');
    const { fingerprint } = await import('@armuser/linux');
    expect(threadsModuleFingerprint).toBe(await fingerprint(bytesOf('@armuser/linux/armuser_linux_threads.wasm')));
  });

  test('armuser_ffi_musl.elf is an ELF file', () => {
    expect([...bytesOf('@armuser/linux/armuser_ffi_musl.elf').subarray(0, 4)]).toEqual([0x7f, 0x45, 0x4c, 0x46]);
  });
});

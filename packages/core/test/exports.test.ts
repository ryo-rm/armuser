// The entries of the package: the keys of its exports map, the names each entry exports, and the manifest it exports under its own name.
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { ENTRY_NAMES } from './entry_names.ts';

const manifestUrl = new URL(import.meta.resolve('@armuser/core/package.json'));

describe('the exports map', () => {
  test('has the entries of the package and no other', () => {
    const { exports } = JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { exports: Record<string, unknown> };
    expect(Object.keys(exports)).toEqual(['.', './cpu_state', './module_version', './armuser_core.wasm', './armuser_core_jit.wasm', './armuser_core_aot.wasm', './package.json']);
  });

  test('exports the manifest of the package under its own name', async () => {
    const manifest = (await import('@armuser/core/package.json', { with: { type: 'json' } })).default as { name: string };
    expect(manifest.name).toBe('@armuser/core');
  });
});

describe('an entry', () => {
  test.each(Object.entries(ENTRY_NAMES))('%s exports exactly its names', async (specifier, names) => {
    expect(Object.keys(await import(specifier)).sort()).toEqual([...names].sort());
  });
});

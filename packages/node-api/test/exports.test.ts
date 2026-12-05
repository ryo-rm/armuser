// The entries of the package: the keys of its exports map, the names the entry exports, and the manifest it exports under its own name.
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { ENTRY_NAMES } from './entry_names.ts';

describe('the exports map', () => {
  test('has the entries of the package and no other', () => {
    const { exports } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { exports: Record<string, unknown> };
    expect(Object.keys(exports)).toEqual(['.', './libnode_api.so', './package.json']);
  });

  test('exports the manifest of the package under its own name', async () => {
    const manifest = (await import('@armuser/node-api/package.json', { with: { type: 'json' } })).default as { name: string };
    expect(manifest.name).toBe('@armuser/node-api');
  });
});

describe('an entry', () => {
  test.each(Object.entries(ENTRY_NAMES))('%s exports exactly its names', async (specifier, names) => {
    expect(Object.keys(await import(specifier)).sort()).toEqual([...names].sort());
  });
});

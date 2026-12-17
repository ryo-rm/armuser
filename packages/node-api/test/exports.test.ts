import { describe, expect, test } from 'vitest';
import { ENTRY_NAMES } from './entry_names.ts';

describe('the exports map', () => {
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

import { describe, expect } from 'vitest';
import { moduleRefusal } from '@armuser/core/module_version';
import { coreTest as test } from './fixtures.ts';

const LOADER = 0x010203;

describe('moduleRefusal', () => {
  test.each([
    ['the version of the loader', 0x010203],
    ['a later patch', 0x010204],
    ['a later minor version', 0x010300],
  ])('accepts a module of %s', (_, module) => {
    expect(moduleRefusal(module, LOADER)).toBeNull();
  });

  test.each([
    ['an earlier patch', 0x010202, '1.2.2'],
    ['an earlier minor version', 0x010100, '1.1.0'],
    ['an earlier major version', 0x000203, '0.2.3'],
    ['a later major version', 0x020100, '2.1.0'],
  ])('refuses a module of %s and names its version', (_, module, version) => {
    expect(moduleRefusal(module, LOADER)).toBe(`the module is version ${version}, which this loader cannot use`);
  });
});

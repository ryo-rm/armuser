// The version check of both loaders (module_version.ts: @armuser/linux imports it from this package), and the version the build wrote for this loader.
// No module is needed.
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { moduleRefusal } from '@armuser/core/module_version';
import { PACKAGE_VERSION } from '../dist/version.js';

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
    ['a later major version', 0x020000, '2.0.0'],
  ])('refuses a module of %s and names its version', (_, module, version) => {
    expect(moduleRefusal(module, LOADER)).toBe(`the module is version ${version}, which this loader cannot use`);
  });
});

// The build writes dist/version.js from package.json (tools/build_js.ts): no source states the version.
test('the loader has the version of the package', () => {
  const { version } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string };
  const [major, minor, patch] = version.split('.').map(Number);
  expect(PACKAGE_VERSION).toBe((major << 16) | (minor << 8) | patch);
});

// The version the build wrote for the loader of this package (dist/version.js, from package.json: tools/build_js.ts): no source states it.
import fs from 'node:fs';
import { expect, test } from 'vitest';
import { PACKAGE_VERSION } from '../dist/version.js';

test('the loader has the version of the package', () => {
  const { version } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string };
  const [major, minor, patch] = version.split('.').map(Number);
  expect(PACKAGE_VERSION).toBe((major << 16) | (minor << 8) | patch);
});

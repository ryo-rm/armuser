// coreOptions of the Node host: the module of @armuser/core, the dependency of this package, which loadCore takes.
import fs from 'node:fs';
import { expect, test } from 'vitest';
import { loadCore } from '@armuser/core';
import { coreOptions } from '@armuser/linux/host-node';

test('coreOptions gives loadCore the core of the version of the package', async () => {
  const { version } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string };
  const core = await loadCore(coreOptions());
  expect([core.version.major, core.version.minor, core.version.patch]).toEqual(version.split('.').map(Number));
});

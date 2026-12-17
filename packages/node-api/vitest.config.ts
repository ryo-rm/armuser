import { defineConfig } from 'vitest/config';
import { integration, unit } from '../../tests/support/projects.ts';

const upstream = 'test/node_tests.test.ts', packed = 'test/packed.test.ts';

export default defineConfig({
  test: {
    projects: [
      { test: { ...unit, exclude: [upstream, packed] } },
      { test: { ...integration, include: [upstream], globalSetup: ['./test/node_suite_setup.ts'] } },
      { test: { ...integration, name: 'packed', include: [packed], globalSetup: ['./test/packed_setup.ts'],
        provide: { compiled: process.env.ARMUSER_COMPILED_MODULES !== 'OFF', jitDir: process.env.ARMUSER_JIT_DIR || '' } } },
    ],
  },
});

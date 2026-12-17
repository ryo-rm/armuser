// The tests of the example run the command of @armuser/linux on Node, as `npm run program -- --root DIR ./program args...` does, on programs of pinned
// packages: one file of test/ for each root, a few commands of each program.
import { defineConfig } from 'vitest/config';

import { integration } from '../../tests/support/projects.ts';

const network = ['test/resolve_programs.test.ts', 'test/ruby_network.test.ts'];

export default defineConfig({
  test: {
    projects: [
      { test: { ...integration, include: ['test/*.test.ts'], exclude: network } },
      { test: { ...integration, name: 'network', include: network } },
    ],
  },
});

// The tests of the example run the command of @armuser/linux on Node, as `npm run program -- --root DIR ./program args...` does, on programs of pinned
// packages: one file of test/ for each root, a few commands of each program.
import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['test/**/*.test.ts'],
  },
});

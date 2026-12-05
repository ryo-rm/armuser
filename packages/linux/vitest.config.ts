// The tests of the package: test/*.test.ts run on Node, and test/*.test-d.ts are type tests, which the compiler checks with the other files of test/tsconfig.json.
import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['test/**/*.test.ts'],
    typecheck: { enabled: true, tsconfig: 'test/tsconfig.json', include: ['test/**/*.test-d.ts'] },
  },
});

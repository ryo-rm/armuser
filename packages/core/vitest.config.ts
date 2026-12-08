// The tests of the package: test/*.test.ts run on Node (test/jit only under vitest.jit.config.ts), and test/*.test-d.ts are type tests, which the compiler checks with the other files of test/tsconfig.json.
import { configDefaults, defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['test/**/*.test.ts'],
    exclude: [...configDefaults.exclude, 'test/jit/**'],
    typecheck: { enabled: true, tsconfig: 'test/tsconfig.json', include: ['test/**/*.test-d.ts'] },
  },
});

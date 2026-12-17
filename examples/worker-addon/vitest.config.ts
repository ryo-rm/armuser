// The test of the example runs inside the Workers runtime (workerd), with the worker of cloudflare.config.ts. Nothing of an account is used: there are no bindings.
import { cloudflareTest } from '@cloudflare/vitest-plugin';
import { defineConfig } from 'vitest/config';
import { timeouts } from '../../tests/support/projects.ts';

export default defineConfig({
  plugins: [cloudflareTest({ config: './cloudflare.config.ts', remoteBindings: false })],
  test: {
    ...timeouts,
    include: ['test/**/*.test.ts'],
    globalSetup: ['./test/assets.ts'],
  },
});

// The test of the example runs inside the Workers runtime (workerd), with the worker of cloudflare.config.ts and its assets binding over ./assets,
// which test/setup.ts writes before the tests from a root with a static busybox and the snapshot of a server on it. Nothing of an account is used: the bindings are local.
import { cloudflareTest } from '@cloudflare/vitest-plugin';
import { defineConfig } from 'vitest/config';
import { timeouts } from '../../tests/support/projects.ts';

export default defineConfig({
  plugins: [cloudflareTest({ config: './cloudflare.config.ts', remoteBindings: false, miniflare: { assets: { directory: './assets' } } })],
  test: {
    ...timeouts,
    include: ['test/**/*.test.ts'],
    globalSetup: ['./test/setup.ts'],
  },
});

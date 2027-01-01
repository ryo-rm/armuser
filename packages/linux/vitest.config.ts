import { cloudflareTest } from '@cloudflare/vitest-plugin';
import os from 'node:os';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vitest/config';
import { playwright } from '@vitest/browser-playwright';
import { nonIsolatedAttach } from './test/browser/non_isolated.ts';
import { browser, integration, jit, jitBuild, unit, workerd, workerdWorker } from '../../tests/support/projects.ts';

const build = jitBuild(process.env);
const execArgv = process.arch === 'arm64' && Number.parseInt(process.versions.node, 10) < 27
  ? ['--wasm-wrapper-tiering-budget=1000000000'] : [];
const native = fileURLToPath(new URL('../../build/native/', import.meta.url));
const width = process.env.ARMUSER_MEMORY64 === '1' ? 'wasm64' : 'wasm32';
const buildDir = process.env.ARMUSER_BROWSER_DIR || fileURLToPath(new URL(`../../build/${width}`, import.meta.url));
export default defineConfig({
  test: {
    projects: [
      { test: { ...unit, execArgv, provide: {
        compiled: process.env.ARMUSER_COMPILED_MODULES !== 'OFF',
        threadsCores: Number(process.env.ARMUSER_THREADS_CORES || os.availableParallelism()),
      } } },
      {
        publicDir: `${buildDir}/e2e-guests`,
        server: {
          headers: { 'Cross-Origin-Opener-Policy': 'same-origin', 'Cross-Origin-Embedder-Policy': 'require-corp' },
          fs: { allow: [fileURLToPath(new URL('../..', import.meta.url)), buildDir] },
        },
        test: {
          ...browser,
          browser: {
            enabled: true, headless: true, provider: playwright(), commands: { nonIsolatedAttach },
            instances: [{ browser: 'chromium' }, { browser: 'firefox' }, { browser: 'webkit' }],
          },
          provide: { browserBuild: { width, dir: `/@fs${buildDir}`, compiled: process.env.ARMUSER_COMPILED_MODULES === 'ON' } },
        },
      },
      {
        plugins: [cloudflareTest(workerdWorker)],
        test: workerd,
      },
      { test: { ...jit, provide: { jit: build } } },
      { test: { ...integration, execArgv, provide: {
        modulePath: fileURLToPath(import.meta.resolve('@armuser/linux/armuser_linux.wasm')),
        across: {
          run: process.env.ARMUSER_RUN_LINUX || `${native}run_linux`,
          build: process.env.ARMUSER_LINUX_BUILD || `${native}linux-programs`,
          ext: process.env.ARMUSER_EXT || fileURLToPath(new URL('../../build/ext', import.meta.url)),
          programs: process.env.ARMUSER_LINUX_PROGRAMS || 'mem,sigpipe,idreg',
        },
      } } },
    ],
  },
});

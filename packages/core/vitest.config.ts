import { cloudflareTest } from '@cloudflare/vitest-plugin';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vitest/config';
import { integration, jit, jitBuild, unit, workerd, workerdWorker } from '../../tests/support/projects.ts';

const build = jitBuild(process.env);
const wasm32 = fileURLToPath(new URL('../../build/wasm32', import.meta.url));
const suffix = build.relaxed ? '_relaxed' : build.float ? '_float' : '';
const plain = fileURLToPath(import.meta.resolve('@armuser/core/armuser_core.wasm'));
const compiled = path.join(build.dir, `armuser_core_jit${suffix}.wasm`);
const tags = [{ name: 'standard-jit', skip: build.relaxed, description: 'The relaxed build exercises vector floating-point forms and the fusion check.' }];

export default defineConfig({
  test: {
    projects: [
      { test: { ...unit, provide: { modulePath: plain, compiled: process.env.ARMUSER_COMPILED_MODULES !== 'OFF' } } },
      {
        plugins: [cloudflareTest(workerdWorker)],
        test: workerd,
      },
      { test: { ...jit, tags, provide: { jit: build, modulePath: compiled } } },
      { test: { ...integration, provide: {
        modulePath: path.join(build.dir, 'armuser_core_jit.wasm'),
        standalone: {
          module: process.env.ARMUSER_CORE_MODULE || path.join(wasm32, 'armuser_core.wasm'),
          linked: process.env.ARMUSER_CORE_LINKED || path.join(wasm32, 'cargo/wasm32-unknown-unknown/release/armuser_core.wasm'),
          wide: process.env.ARMUSER_MEMORY64 === '1',
        },
        consumer: {
          program: process.env.ARMUSER_CONSUMER || path.join(wasm32, 'consume-jit/program/consume_jit.mjs'),
          kind: process.env.ARMUSER_CONSUME_KIND || 'jit',
        },
        threadBundles: {
          program: process.env.ARMUSER_THREADS_PROGRAM || path.join(wasm32, 'armuser_threads_jit.js'),
          other: process.env.ARMUSER_THREADS_OTHER_BUNDLES,
          output: process.env.ARMUSER_THREADS_BUNDLES || path.join(wasm32, 'threads_bundles'),
        },
      } } },
    ],
  },
});

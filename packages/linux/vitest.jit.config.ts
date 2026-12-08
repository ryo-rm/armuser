// The tests of compiled code (test/jit), which need the modules of the wasm32 or wasm64 preset built with ARMUSER_COMPILED_MODULES: the CTest entries of the label jit
// (cmake/compiled_modules.cmake) run them. test/jit/workerd.test.ts runs on the modules built with wasm-float only (ARMUSER_JIT_FLOAT).
import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: { include: ['test/jit/**/*.test.ts'], exclude: process.env.ARMUSER_JIT_FLOAT === '1' ? [] : ['test/jit/workerd.test.ts'], testTimeout: 600_000, hookTimeout: 120_000 },
});

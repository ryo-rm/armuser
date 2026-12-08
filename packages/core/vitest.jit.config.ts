// The tests of compiled code (test/jit), which need the modules of the wasm32 or wasm64 preset built with ARMUSER_COMPILED_MODULES: the CTest entries of the
// label jit (cmake/compiled_modules.cmake) run them. test/jit/width.test.ts needs the core of the other width, which the wasm64 preset builds and names in
// ARMUSER_JIT_OTHER. test/jit/float.test.ts and test/jit/workerd.test.ts run on the modules built with wasm-float only (ARMUSER_JIT_FLOAT). On those built with wasm-relaxed-simd
// (ARMUSER_JIT_RELAXED) only the tests of the vector FP forms and of the check of relaxed SIMD run, the latter there alone.
import { defineConfig } from 'vitest/config';

const relaxed = process.env.ARMUSER_JIT_RELAXED === '1';
const exclude = [...(process.env.ARMUSER_JIT_OTHER ? [] : ['test/jit/width.test.ts']), ...(process.env.ARMUSER_JIT_FLOAT === '1' ? [] : ['test/jit/float.test.ts']),
  ...(relaxed ? [] : ['test/jit/relaxed.test.ts']),
  ...(process.env.ARMUSER_JIT_FLOAT === '1' ? [] : ['test/jit/workerd.test.ts'])];
export default defineConfig({
  test: { include: relaxed ? ['test/jit/forms_fp.test.ts', 'test/jit/relaxed.test.ts'] : ['test/jit/**/*.test.ts'], exclude, testTimeout: 600_000, hookTimeout: 120_000 },
});

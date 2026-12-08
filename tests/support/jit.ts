// The modules with compiled code and the guests of their Linux tests (cmake/compiled_modules.cmake), in the directory of the preset's build that the CTest entries of
// the label jit name in ARMUSER_JIT_DIR, or, run without CTest, in that of the wasm32 preset. That directory is jit in the build directory of the preset, which
// holds the plain Linux module of the same width.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const dir: string = process.env.ARMUSER_JIT_DIR || fileURLToPath(new URL('../../build/wasm32/jit', import.meta.url));

/** The path of a module with compiled code (armuser_core_jit.wasm and the like) or of a guest of the Linux tests (jit_frames, jit_clean, jit_spawn, jit_link). */
export function jitBuilt(name: string): string {
  const file = path.join(dir, name);
  assert.ok(fs.existsSync(file), `missing ${file}: a wasm32 or wasm64 preset configured with -DARMUSER_COMPILED_MODULES=ON builds it`);
  return file;
}

/** The path of the plain Linux module (armuser_linux.wasm, without compiled code) that the preset of ARMUSER_JIT_DIR builds. */
export function plainBuilt(): string {
  const file = path.join(dir, '..', 'armuser_linux.wasm');
  assert.ok(fs.existsSync(file), `missing ${file}: the preset that builds the modules with compiled code builds it`);
  return file;
}

/** ARMUSER_JIT_FLOAT=1 (the CTest entries named _float): the tests run on the modules built with the feature wasm-float. */
export const JIT_FLOAT: boolean = process.env.ARMUSER_JIT_FLOAT === '1';

/** ARMUSER_JIT_RELAXED=1 (the CTest entry jit_core_relaxed, with JIT_FLOAT): the core's tests run on the modules built with the feature wasm-relaxed-simd. */
export const JIT_RELAXED: boolean = process.env.ARMUSER_JIT_RELAXED === '1';

/** The name of a module with compiled code in the kind the tests run on: armuser_core_jit.wasm, armuser_core_jit_float.wasm with JIT_FLOAT, armuser_core_jit_relaxed.wasm with JIT_RELAXED. */
export function jitKind(name: string): string {
  return JIT_RELAXED ? name.replace(/\.wasm$/, '_relaxed.wasm') : JIT_FLOAT ? name.replace(/\.wasm$/, '_float.wasm') : name;
}

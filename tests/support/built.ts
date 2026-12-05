// The guests and the tools that CMake builds for the tests, as the wasm32 preset leaves them in build/guests of the repository (cmake/tests.cmake): the tests find them
// from the repository root, as they find the pinned downloads in build/ext, and read no environment variable.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/** The directory of the repository. */
const repo: string = fileURLToPath(new URL('../..', import.meta.url));

/**
 * The path of a file that the wasm32 build wrote to build/guests: the guests threads and touch, libffi_lib.so and libffi_dep.so, armuser_ffi_musl.elf, libnode_api.so,
 * and `llvm-bin`, the directory of the clang and lld that built them; and `node-api-tests`, the add-ons of Node's own Node-API tests, which the CTest entry
 * `node_api_tests_build` writes (packages/node-api/test/guests/build_node_tests.ts).
 */
export function built(name: string): string {
  const file = path.join(repo, 'build', 'guests', name);
  assert.ok(fs.existsSync(file), `missing ${name}: the target armuser_guests of the wasm32 preset builds it (cmake --build --preset wasm32 --target armuser_guests); node-api-tests is the CTest entry node_api_tests_build`);
  return file;
}

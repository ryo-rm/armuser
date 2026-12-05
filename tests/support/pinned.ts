// The names of the pinned inputs that more than one test reads, and the function that finds a pinned download. The URL and the SHA-256 of each are in
// cmake/tests.cmake, cmake/generated.cmake and tests/e2e/inputs.cmake (armu_fetch): a name changes there and here together.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/** The directory of the repository. */
const repo: string = fileURLToPath(new URL('../..', import.meta.url));

// The path of a download in build/ext: the CTest fixture fetch_NAME downloads it and checks its SHA-256 before the test runs.
export function pinned(name: string): string {
  const file = path.join(repo, 'build', 'ext', name);
  assert.ok(fs.existsSync(file), `missing ${name}: the test fetch_${name} downloads it (ctest --preset wasm32 -R '^fetch_${name}$')`);
  return file;
}

export const BUSYBOX_STATIC = 'busybox-static-1.37.0-r32.apk';
export const NODE_SOURCE = 'node-v26.14.0.tar.gz';
export const NODE_SOURCE_DIR: string = NODE_SOURCE.replace(/\.tar\.gz$/, '');   // the directory every file of the archive is under
export const FEATURES_JSON = 'aarchmrs-Features.json';

// The Alpine packages of the C++ guests: musl with its headers and start files, libgcc's runtime library, and libstdc++ with its headers.
export const MUSL = 'alpine-musl-1.2.6-r3.apk';
export const MUSL_DEV = 'alpine-musl-dev-1.2.6-r3.apk';
export const LIBGCC = 'alpine-libgcc-15.2.0-r5.apk';
export const LIBSTDCXX = 'alpine-libstdcxx-15.2.0-r5.apk';
export const CXX_PACKAGES: string[] = [MUSL, MUSL_DEV, LIBGCC, LIBSTDCXX, 'alpine-libstdcxx-dev-15.2.0-r5.apk'];
// What Ruby and its socket library load.
export const RUBY_PACKAGES: string[] = [MUSL, 'alpine-ruby-3.4.13-r0.apk', 'alpine-ruby-libs-3.4.13-r0.apk', 'alpine-gmp-6.3.0-r4.apk', 'alpine-yaml-0.2.5-r2.apk',
  'alpine-libucontext-1.5.1-r0.apk', 'alpine-zlib-1.4-r0.apk', 'alpine-libffi-3.8.2-r0.apk', LIBGCC];

// The fingerprint of the module this package ships, written by the build next to it (dist/fingerprint.js).

/**
 * The build fingerprint of `@armuser/linux/armuser_linux.wasm` of this package: the hex SHA-256 of its bytes, what `fingerprint(bytes)` returns for
 * them. Pass it as the `fingerprint` option of `start` and `restore` with that module compiled (a worker's import of the .wasm), which cannot be hashed.
 * Given with any other module, the session carries a fingerprint that is not its own, and a snapshot of it restores into the wrong build.
 */
export const moduleFingerprint: string;

/**
 * The same for `@armuser/linux/armuser_linux_jit.wasm` and `@armuser/linux/armuser_linux_aot.wasm`, the modules with compiled code: pass the one that
 * matches the module as the `fingerprint` option. Undefined in a build of this package made without the modules with compiled code, which the published
 * package is not; with undefined, a session of a compiled module cannot be snapshotted or restored, as without the option.
 */
export const jitModuleFingerprint: string | undefined;
export const aotModuleFingerprint: string | undefined;

/**
 * The same for `@armuser/linux/armuser_linux_threads.wasm`, the plain module over a shared memory. Undefined in a build of this package made without it,
 * which the published package is not. A snapshot of one of the two plain modules does not restore into the other.
 */
export const threadsModuleFingerprint: string | undefined;

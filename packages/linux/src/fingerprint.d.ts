// The fingerprint of the module this package ships, written by the build next to it (dist/fingerprint.js).

/**
 * The build fingerprint of `@armuser/linux/armuser_linux.wasm` of this package: the hex SHA-256 of its bytes, what `fingerprint(bytes)` returns for
 * them. Pass it as the `fingerprint` option of `start` and `restore` with that module compiled (a worker's import of the .wasm), which cannot be hashed.
 * Given with any other module, the session carries a fingerprint that is not its own, and a snapshot of it restores into the wrong build.
 */
export const moduleFingerprint: string;

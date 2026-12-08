// The error class of the package, which core.ts and aot.ts throw and core.ts exports.

/**
 * The codes `ArmuserError.code` has here. The set is open: a later release adds codes, and a program handles the one it does not know.
 *
 * | Code | The condition |
 * |---|---|
 * | `ERR_ARMUSER_STATE` | the arguments are valid and the object is not in the state the call needs (a freed cpu state) |
 * | `ERR_ARMUSER_BUSY` | the call came while another one runs on the same object |
 * | `ERR_ARMUSER_UNIMPL` | this build of the module has no such thing |
 * | `ERR_ARMUSER_NOMEM` | the module has no memory for the call |
 * | `ERR_ARMUSER_UNMAPPED` | the guest address is not mapped |
 * | `ERR_ARMUSER_MODULE` | the module cannot be had or is not one this loader uses: not fetched, not armuser's, another version |
 * | `ERR_ARMUSER_NO_COMPILE` | the module compiles guest code to WebAssembly and the runtime does not let the loader compile WebAssembly |
 * | `ERR_ARMUSER_INTERNAL` | the library or a module broke its own contract; nothing the caller did |
 */
export type ArmuserErrorCode = 'ERR_ARMUSER_NOMEM' | 'ERR_ARMUSER_BUSY' | 'ERR_ARMUSER_UNIMPL' | 'ERR_ARMUSER_UNMAPPED' | 'ERR_ARMUSER_STATE' | 'ERR_ARMUSER_MODULE' | 'ERR_ARMUSER_NO_COMPILE' | 'ERR_ARMUSER_INTERNAL';

/**
 * A failure of a call that is not a bad argument. `code` is the contract (a program tests it, never `instanceof`, since `@armuser/linux` has a class of its own);
 * `message` is for people, the text of armu_strerror or of the loader, and may change in any release.
 */
export class ArmuserError extends Error {
  override readonly name: 'ArmuserError';
  readonly code: ArmuserErrorCode | (string & {});
  constructor(code: string, message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'ArmuserError';
    this.code = code;
  }
}

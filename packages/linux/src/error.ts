// The error class of the library for the conditions a caller can act on, whose code is a string of an open set (ArmuserErrorCode): a program
// tells them apart by the code, and the message is for people. A bad argument is a TypeError or a RangeError.
/**
 * The codes of the errors of the library. The set is open: a later release adds codes, and a program handles one it does not know.
 *
 * | Code | The condition a caller can act on |
 * |---|---|
 * | `ERR_ARMUSER_STATE` | the arguments are valid and the object is not in the state the call needs: a session that is freed, failed, saving or saved; a second page source; a guest that was closed; a file that exists |
 * | `ERR_ARMUSER_BUSY` | the call came while another one runs on the same object: from a host function during a step, during an async call of a guest, a second `drive` |
 * | `ERR_ARMUSER_UNIMPL` | this build of the module, or this request, has no such thing: an entry the build lacks, a page that is not at hand for a copy |
 * | `ERR_ARMUSER_NOMEM` | the module has no memory for the call |
 * | `ERR_ARMUSER_UNMAPPED` | the guest address is not mapped |
 * | `ERR_ARMUSER_MODULE` | the module cannot be had or is not one this loader uses: not fetched, not found in the installation, not armuser's, another version |
 * | `ERR_ARMUSER_FORMAT` | bytes that were stored are malformed or damaged, or a program that is no ELF file this layer loads |
 * | `ERR_ARMUSER_FINGERPRINT` | a snapshot is not of the build of the module it is restored into, or the build cannot be named |
 * | `ERR_ARMUSER_HOST` | a host function failed with no errno |
 * | `ERR_ARMUSER_DIVERGENCE` | a replay and its tape disagree at the reported step and entry |
 * | `ERR_ARMUSER_TIMEOUT` | something the library waits for did not come within the time given: a worker that does not attach or does not leave |
 * | `ERR_ARMUSER_INTERNAL` | the library or a module broke its own contract; nothing the caller did |
 * | `'ECONNREFUSED'`, `'ECONNRESET'`, `'EPIPE'` | a connection from outside: nobody listens at the port; it ended because the guest reset it or its session ended; its writing was closed |
 */
export type ArmuserErrorCode =
  | 'ERR_ARMUSER_NOMEM' | 'ERR_ARMUSER_BUSY' | 'ERR_ARMUSER_UNIMPL' | 'ERR_ARMUSER_UNMAPPED' | 'ERR_ARMUSER_FORMAT' | 'ERR_ARMUSER_STATE'
  | 'ERR_ARMUSER_FINGERPRINT' | 'ERR_ARMUSER_MODULE' | 'ERR_ARMUSER_HOST' | 'ERR_ARMUSER_DIVERGENCE' | 'ERR_ARMUSER_TIMEOUT' | 'ERR_ARMUSER_INTERNAL' | 'ECONNREFUSED' | 'ECONNRESET' | 'EPIPE';

/** An error of the library. `code` is the contract, a string of an open set: a program tests it, never `instanceof` (`@armuser/core` has a class of its own, and so has a second copy of this package) and never `message`, which is for people and may change in any release. */
export class ArmuserError extends Error {
  constructor(code: ArmuserErrorCode | (string & {}), message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'ArmuserError';
    this.code = code;
  }
  readonly code: ArmuserErrorCode | (string & {});
}

// A host throws it; run() turns it into a stop.
/** A failure of the host that has no errno. A host throws it from a table function; the run stops by name, with its message. Its code is "ERR_ARMUSER_HOST". */
export class HostError extends ArmuserError {
  constructor(message: string) {
    super('ERR_ARMUSER_HOST', message);
    this.name = 'HostError';
  }
}

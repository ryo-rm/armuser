import { ArmuserError } from './error.js';

/** The hex SHA-256 of a module or immutable input. */
export async function fingerprint(bytes: ArrayBuffer | ArrayBufferView): Promise<string> {
  if (!globalThis.crypto?.subtle) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', 'this runtime has no crypto.subtle: pass the fingerprint option with the hex SHA-256 of the module');
  const digest = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', bytes as BufferSource));
  return Array.from(digest, (b) => b.toString(16).padStart(2, '0')).join('');
}

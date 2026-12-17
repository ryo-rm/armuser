import { ArmuserError } from '../error.js';

export const MANIFEST: string = 'files.json';
export const CONTENTS: string = 'root';
export const FORMAT: number = 1;
/** The largest asset the platform takes, in bytes. */
export const ASSET_BYTES_MAX: number = 25 * 1024 * 1024;

export type Entry = [path: string, kind: 'dir' | 'file' | 'link', attributes: { mode: number; size?: number; target?: string }];

export const manifestText = (files: Entry[]): string => JSON.stringify({ format: FORMAT, files });

const refuse = (why: string): never => { throw new ArmuserError('ERR_ARMUSER_FORMAT', `${MANIFEST} ${why}`); };

export function parseManifest(text: string): Entry[] {
  let manifest: unknown;
  try { manifest = JSON.parse(text); } catch { return refuse('is not JSON'); }
  if (typeof manifest !== 'object' || manifest === null || Array.isArray(manifest) || !('format' in manifest)) return refuse(`has no format: write it again with a release of armuser that writes format ${FORMAT}`);
  if (manifest.format !== FORMAT) return refuse(`declares format ${JSON.stringify(manifest.format)}, which this reader does not know: it reads format ${FORMAT}`);
  const { files } = manifest as { files?: unknown };
  if (!Array.isArray(files)) return refuse('has no list of files');
  for (const entry of files) {
    const [path, kind, attributes] = Array.isArray(entry) ? entry as unknown[] : [];
    const { mode, size, target } = (typeof attributes === 'object' && attributes !== null ? attributes : {}) as Record<string, unknown>;
    const sized = kind === 'file' && Number.isSafeInteger(size) && (size as number) >= 0 && (size as number) <= ASSET_BYTES_MAX;
    const named = typeof path === 'string' && path.startsWith('/');
    const permitted = Number.isSafeInteger(mode) && (mode as number) >= 0 && (mode as number) <= 0o7777;
    if (!named || !(kind === 'dir' || sized || (kind === 'link' && typeof target === 'string')) || !permitted) return refuse(`lists a file that is not [path, "dir" | "file" | "link", attributes]: ${JSON.stringify(entry)}`);
  }
  return files as Entry[];
}

export async function assetName(path: string): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(path)));
  return Array.from(digest, (b) => b.toString(16).padStart(2, '0')).join('');
}

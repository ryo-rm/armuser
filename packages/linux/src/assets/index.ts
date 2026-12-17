import { ArmuserError } from '../error.js';
import { MemoryFs } from '../host-memory/host.js';
import { ASSET_BYTES_MAX, CONTENTS, MANIFEST, assetName, parseManifest, type Entry } from './format.js';

/** Where the assets are fetched from: an object with a `fetch` method (a Workers assets binding is one) or a function, either as the web's `fetch` takes a URL. */
type AssetSource = { fetch(url: URL): Promise<Response> } | ((url: URL) => Promise<Response>);

/** What `readRoot` takes besides the source. */
interface ReadRootOptions {
  /**
   * Regular files of the root whose contents are fetched before `readRoot` returns, for what is read before a guest can wait: for example,
   * `start` needs the ELF interpreter (such as /lib/ld-musl-aarch64.so.1) at load time. `spawn` fetches it automatically. Default: none.
   */
  preload?: string[];
}

/** A root as `spawn` and `memoryHost` take it: `{ ...await readRoot(source) }`. */
interface AssetsRoot {
  /** Every file of the root, a regular file declared by its size. A new one for each call, since a guest writes to it. */
  fs: MemoryFs;
  /** Fetches the contents of a file of the root by its path (`MemoryHostOptions.fetchFile`). The abort signal is not used: a file is shared by the guests of the source. */
  fetchFile: (path: string, signal: AbortSignal) => Promise<Uint8Array>;
}

interface Fetched {
  files: Map<string, Promise<Uint8Array>>;
  manifest?: Promise<Entry[]>;
}
const fetched = new WeakMap<object, Fetched>();
const fetchedOf = (source: AssetSource): Fetched => {
  let state = fetched.get(source);
  if (!state) fetched.set(source, state = { files: new Map() });
  return state;
};

async function bytesOf(source: AssetSource, name: string): Promise<Uint8Array> {
  const url = new URL(name.split('/').map(encodeURIComponent).join('/'), 'https://assets/');
  const response = await (typeof source === 'function' ? source(url) : source.fetch(url));
  if (!response.ok) throw new Error(`the asset ${name} answered ${response.status}`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes.length > ASSET_BYTES_MAX) throw new ArmuserError('ERR_ARMUSER_FORMAT', `${name} exceeds the Workers asset limit of 25 MiB`);
  return bytes;
}

function once<T>(cache: Map<string, Promise<T>>, key: string, make: () => Promise<T>): Promise<T> {
  let value = cache.get(key);
  if (!value) {
    value = make();
    cache.set(key, value);
    value.catch(() => { if (cache.get(key) === value) cache.delete(key); });
  }
  return value;
}

/**
 * Reads the root that `armuser --root DIR --write-assets OUT` stored as static files: a memory file system that declares every file of it, and the fetch of the
 * contents of one when a guest reads it, as `spawn` and `memoryHost` take them (`{ ...await readRoot(env.ASSETS) }`).
 *
 * `source` is a web-standard fetch of the directory OUT: a function from a URL to a promise of a Response, or an object with such a `fetch` method, such as a Workers assets
 * binding. The URL has the path of the file below OUT (`/files.json`, `/root/NAME`) and a placeholder origin: a function that reads from elsewhere builds its own URL from the path.
 * What is fetched (the list of files, and the contents of each file once) is kept for as long as the `source` object lives and is shared by every call with it; nothing
 * is evicted. Count every fetched file, including preloads, against the Worker’s memory limit. Each call builds a file system of its own.
 *
 * It rejects when `files.json` is not an asset, with an ArmuserError (ERR_ARMUSER_FORMAT) when it is of another format than this release reads, and when a file of `preload` cannot be fetched.
 * A size over 25 MiB or a file that differs in size from its declaration gives ERR_ARMUSER_FORMAT when read.
 */
export async function readRoot(source: AssetSource, options: ReadRootOptions = {}): Promise<AssetsRoot> {
  const state = fetchedOf(source);
  if (!state.manifest) {
    const manifest = bytesOf(source, MANIFEST).then((bytes) => parseManifest(new TextDecoder().decode(bytes)));
    state.manifest = manifest;
    manifest.catch(() => { if (state.manifest === manifest) state.manifest = undefined; });
  }
  const fs = new MemoryFs(), sizes = new Map<string, number>();
  try {
    for (const [path, kind, { mode, size, target }] of await state.manifest) {
      if (size !== undefined && kind === 'file') sizes.set(path, size);
      fs.add(path, kind, kind === 'file' ? { mode, later: size } : kind === 'link' ? { mode, target } : { mode });
    }
  } catch (e) {
    if (e instanceof ArmuserError && e.code === 'ERR_ARMUSER_STATE') throw new ArmuserError('ERR_ARMUSER_FORMAT', `${MANIFEST} lists a file that cannot be in a root: ${e.message}`);
    throw e;
  }
  const fetchFile = (path: string): Promise<Uint8Array> => once(state.files, path, async () => {
    const bytes = await bytesOf(source, `${CONTENTS}/${await assetName(path)}`);
    if (bytes.length !== sizes.get(path)) throw new ArmuserError('ERR_ARMUSER_FORMAT', `${path} has ${bytes.length} bytes, ${MANIFEST} declares ${sizes.get(path)}`);
    return bytes;
  });
  for (const path of options.preload ?? []) fs.fill(path, await fetchFile(path));
  return { fs, fetchFile };
}

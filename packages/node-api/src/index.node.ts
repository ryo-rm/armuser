// The entry of @armuser/node-api for Node (the condition node of the exports map): index.ts with the files that the package ships read from disk (parts.node.ts).
import { loadAddonWith } from './loader.js';
import type { LoadAddonOptions } from './loader.js';
import { parts } from './parts.node.js';

export * from './node-api.js';
export { unloadAddon } from './loader.js';
export type { LoadAddonOptions } from './loader.js';

/** `loadAddon` of index.ts, which the declarations of the package document. */
export function loadAddon(addon: ArrayBuffer | ArrayBufferView, options?: LoadAddonOptions): Promise<any> {
  return loadAddonWith(parts, addon, options);
}

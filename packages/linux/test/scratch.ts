// A scratch directory of this machine for each test: made before it, removed after it.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach } from 'vitest';

/** Registers the hooks in the `describe` it is called in; `dir` is the directory of the test that is running. */
export function useScratch(prefix = 'armuser-host-'): { readonly dir: string } {
  let dir = '';
  beforeEach(() => { dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); });
  afterEach(() => {
    try { fs.chmodSync(dir, 0o755); } catch { /* a test removed it */ }
    fs.rmSync(dir, { recursive: true, force: true });
  });
  return { get dir() { return dir; } };
}

import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { TestProject } from 'vitest/node';
import { childRunner } from '../../../tests/support/child.ts';

declare module 'vitest' {
  interface ProvidedContext { tarballs: Record<string, string> }
}

export default async function setup(project: TestProject) {
  const repo = fileURLToPath(new URL('../../..', import.meta.url));
  const runChild = childRunner();
  const releaseDir = process.env.ARMUSER_PACK_DIR;
  using cleanup = new DisposableStack();
  const packed = releaseDir ?? cleanup.use(fs.mkdtempDisposableSync(path.join(tmpdir(), 'armuser-pack-'))).path;
  const tarballs: Record<string, string> = {};
  for (const name of ['core', 'linux', 'node-api']) {
    const { stdout } = await runChild('pnpm', ['pack', '--json', '--pack-destination', packed], { cwd: path.join(repo, 'packages', name) });
    tarballs[name] = (JSON.parse(stdout) as { filename: string }).filename;
  }
  project.provide('tarballs', tarballs);
  const files = cleanup.move();
  return () => files.dispose();
}

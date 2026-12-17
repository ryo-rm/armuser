// Before the tests: a root directory with the static busybox of the pinned Alpine package, and `npm run assets` over it, as README.md tells a reader to
// write the assets of a root of their own. The package is a download of the repository (build/ext, which `ctest --preset wasm32 -R fetch_busybox`
// fills and checks by SHA-256); the root is written under build/ of the repository, which git ignores.
import { childRunner } from '../../../tests/support/child.ts';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';

const example = fileURLToPath(new URL('..', import.meta.url));
const repo = path.resolve(example, '..', '..');

export default async function setup() {
  const runChild = childRunner();
  const work = path.join(repo, 'build', 'examples', path.basename(example)), root = path.join(work, 'root');
  fs.rmSync(path.join(example, 'assets'), { recursive: true, force: true });
  fs.rmSync(work, { recursive: true, force: true });
  fs.mkdirSync(path.join(root, 'bin'), { recursive: true });
  await runChild('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static']);
  fs.copyFileSync(path.join(work, 'bin', 'busybox.static'), path.join(root, 'bin', 'busybox'));
  await runChild('npm', ['run', 'assets', '--', root], { cwd: example });
}

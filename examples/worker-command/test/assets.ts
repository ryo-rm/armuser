// Before the tests: a root directory with the static busybox of the pinned Alpine package, and `npm run assets` over it, as README.md tells a reader to
// write the assets of a root of their own. The package is a download of the repository (build/ext, which `ctest --preset wasm32 -R fetch_busybox`
// fills and checks by SHA-256); the root is written under build/ of the repository, which git ignores.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';

const example = fileURLToPath(new URL('..', import.meta.url));
const repo = path.resolve(example, '..', '..');

export default function setup() {
  const work = path.join(repo, 'build', 'examples', path.basename(example)), root = path.join(work, 'root');
  fs.rmSync(work, { recursive: true, force: true });
  fs.mkdirSync(path.join(root, 'bin'), { recursive: true });
  execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static'], { stdio: 'ignore' });
  fs.copyFileSync(path.join(work, 'bin', 'busybox.static'), path.join(root, 'bin', 'busybox'));
  fs.symlinkSync('busybox', path.join(root, 'bin', 'sha256sum'));
  execFileSync('npm', ['run', 'assets', '--', root], { cwd: example, stdio: 'inherit' });
}

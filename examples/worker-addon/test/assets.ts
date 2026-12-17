// Before the tests: `npm run assets` over the arm64 Linux musl build of @node-rs/argon2, which is a devDependency of the workspace root (pnpm-lock.yaml).
import { childRunner } from '../../../tests/support/child.ts';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

export default async function setup() {
  const runChild = childRunner();
  // The "main" of the package is the .node file.
  const addon = createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl');
  await runChild('npm', ['run', 'assets', '--', addon], { cwd: fileURLToPath(new URL('..', import.meta.url)) });
}

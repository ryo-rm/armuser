// A real add-on as its npm package publishes it (the arm64 Linux musl build of @node-rs/argon2, unmodified) through @armuser/node-api on Node. The package is a
// devDependency of the workspace root (pnpm-lock.yaml), which installs the musl build beside the one of this machine (supportedArchitectures of pnpm-workspace.yaml).
// The same add-on in workerd is the test of examples/worker-addon.
import { describe, expect } from 'vitest';
import { nodeTest as test } from './fixtures.ts';

const salt = Uint8Array.from({ length: 16 }, (_, i) => i);
const options = { memoryCost: 1024, timeCost: 2, parallelism: 1, salt };
const HASH = '$argon2id$v=19$m=1024,t=2,p=1$AAECAwQFBgcICQoLDA0ODw$dyN7iiF9/XdplhfjiTgX+fohW/+IGEnzwAcVTaC0eI0';

describe('@node-rs/argon2 of the musl arm64 binary', { timeout: 30000 }, () => {
  test('hashSync makes the argon2id hash that the worker of examples/worker-addon answers', ({ argon2 }) => {
    expect(argon2.hashSync('correct horse', options)).toBe(HASH);
  });

  test('verifySync accepts the password of a hash', ({ argon2 }) => {
    expect(argon2.verifySync(argon2.hashSync('correct horse', options), 'correct horse')).toBe(true);
  });

  test('verifySync refuses another password', ({ argon2 }) => {
    expect(argon2.verifySync(argon2.hashSync('correct horse', options), 'wrong horse')).toBe(false);
  });

  test('hash resolves with the hash that hashSync makes', async ({ argon2 }) => {
    expect(await argon2.hash('correct horse', options)).toBe(argon2.hashSync('correct horse', options));
  });

  test('verify resolves true for the password of a hash', async ({ argon2 }) => {
    expect(await argon2.verify(argon2.hashSync('correct horse', options), 'correct horse')).toBe(true);
  });
});

// A real add-on as its npm package publishes it (the arm64 Linux musl build of @node-rs/argon2, unmodified) through @armuser/node-api on Node. The package is a
// devDependency of the workspace root (pnpm-lock.yaml), which installs the musl build beside the one of this machine (supportedArchitectures of pnpm-workspace.yaml).
// The same add-on in workerd is the test of examples/worker-addon.
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { start, type NodeApiGuest } from '@armuser/node-api';
import { moduleOptions } from '@armuser/linux/host-node';
import { MUSL } from '../../../tests/support/pinned.ts';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { muslRoot, unpackPackages } from './sysroot.ts';

const salt = Uint8Array.from({ length: 16 }, (_, i) => i);
const options = { memoryCost: 1024, timeCost: 2, parallelism: 1, salt };
const HASH = '$argon2id$v=19$m=1024,t=2,p=1$AAECAwQFBgcICQoLDA0ODw$dyN7iiF9/XdplhfjiTgX+fohW/+IGEnzwAcVTaC0eI0';

const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-argon2-')));
const root = path.join(work, 'root');
let node: NodeApiGuest;
// The exports of an add-on are what it makes them.
let argon2: any;

beforeAll(async () => {
  const sysroot = path.join(work, 'sysroot');
  unpackPackages(sysroot, [MUSL]);
  muslRoot(root, sysroot);
  for (const d of ['usr/lib', 'addons']) fs.mkdirSync(path.join(root, d), { recursive: true });
  fs.copyFileSync(new URL(import.meta.resolve('@armuser/node-api/libnode_api.so')), path.join(root, 'usr/lib/libnode_api.so'));
  // The "main" of the package is the .node file. A missing package is pnpm install not having installed the musl build.
  fs.copyFileSync(createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl'), path.join(root, 'addons/argon2.node'));
  const elf = new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf'))));
  node = await start({ ...moduleOptions(), elf, host: hostFactory('node', root)(), memoryBytes: 256 << 20 });
  argon2 = node.require('/addons/argon2.node');
});
afterAll(() => {
  node?.close();
  fs.rmSync(work, { recursive: true, force: true });
});

describe('@node-rs/argon2 of the musl arm64 binary', () => {
  test('hashSync makes the argon2id hash that the worker of examples/worker-addon answers', () => {
    expect(argon2.hashSync('correct horse', options)).toBe(HASH);
  });

  test('verifySync accepts the password of a hash', () => {
    expect(argon2.verifySync(argon2.hashSync('correct horse', options), 'correct horse')).toBe(true);
  });

  test('verifySync refuses another password', () => {
    expect(argon2.verifySync(argon2.hashSync('correct horse', options), 'wrong horse')).toBe(false);
  });

  test('hash resolves with the hash that hashSync makes', async () => {
    expect(await argon2.hash('correct horse', options)).toBe(argon2.hashSync('correct horse', options));
  });

  test('verify resolves true for the password of a hash', async () => {
    expect(await argon2.verify(argon2.hashSync('correct horse', options), 'correct horse')).toBe(true);
  });
});

import type { RunChild } from '../../../tests/support/child.ts';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inject, vi } from 'vitest';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { nodeHost } from '@armuser/linux/host-node';
import { loadAddon, start, type NodeApiGuest } from '@armuser/node-api';
import { built } from '../../../tests/support/built.ts';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { MUSL, pinned } from '../../../tests/support/pinned.ts';
import { linuxModuleTest as base } from '../../../tests/support/fixtures.ts';
import { addonBuilder } from './addons.ts';
import { muslRoot } from './sysroot.ts';

const dist = (name: string): Buffer => fs.readFileSync(new URL(`../dist/${name}`, import.meta.url));

const tarMember = async (runChild: RunChild, archive: string, member: string): Promise<Buffer> => (await runChild('tar', ['-xzOf', pinned(archive), member], { maxBuffer: 1 << 26, encoding: 'buffer' })).stdout;

export const nodeTest = base
  .extend('llvm', { scope: 'worker' }, () => built('llvm-bin'))
  .extend('elf', { scope: 'worker' }, () => fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf'))))
  .extend('library', { scope: 'worker' }, () => fs.readFileSync(new URL(import.meta.resolve('@armuser/node-api/libnode_api.so'))))
  .extend('pinnedLinker', ({ runChild }) => tarMember(runChild, MUSL, 'lib/ld-musl-aarch64.so.1'))
  .extend('pinnedNotice', ({ runChild }) => tarMember(runChild, 'musl-1.2.6.tar.gz', 'musl-1.2.6/COPYRIGHT'))
  .extend('muslLinker', { scope: 'worker' }, () => dist('ld-musl-aarch64.so.1.bin'))
  .extend('muslNotice', { scope: 'worker' }, () => dist('ld-musl-aarch64.so.1.COPYRIGHT'))
  .extend('libraryBin', { scope: 'worker' }, () => dist('libnode_api.so.bin'))
  .extend('elfBin', { scope: 'worker' }, () => dist('armuser_ffi_musl.elf.bin'))
  .extend('libraryHeader', ({ library }) => new DataView(library.buffer, library.byteOffset, 20))
  .extend('argon2Path', { scope: 'worker' }, () => createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl'))
  .extend('argon2Bytes', { scope: 'worker' }, ({ argon2Path }) => fs.readFileSync(argon2Path))
  .extend('muslRoot', ({ tempDir, library }) => {
    const root = path.join(tempDir, 'root');
    muslRoot(root);
    fs.mkdirSync(path.join(root, 'usr/lib'), { recursive: true });
    fs.writeFileSync(path.join(root, 'usr/lib/libnode_api.so'), library);
    return root;
  })
  .extend<{ argon2: any }>({
    argon2: async ({ muslRoot, argon2Path, module, elf }, use) => {
      fs.mkdirSync(path.join(muslRoot, 'addons'));
      fs.copyFileSync(argon2Path, path.join(muslRoot, 'addons/argon2.node'));
      using host = nodeHost({ root: muslRoot });
      using guest = await start({ module, elf, host, memoryBytes: 256 << 20 });
      await use(guest.require('/addons/argon2.node'));
    },
  });

export const entryTest = nodeTest
  .extend('entryAddon', { scope: 'worker' }, () => fs.readFileSync(built('node-api-tests/addon.node')))
  .extend('root', ({ muslRoot, entryAddon }) => {
    fs.writeFileSync(path.join(muslRoot, 'addon.node'), entryAddon);
    return muslRoot;
  })
  .extend('hostKind', (): Parameters<typeof hostFactory>[0] => 'memory')
  .extend('written', (): string[] => [])
  .extend('stdout', ({ written }) => (b: Uint8Array) => { written.push(Buffer.from(b).toString()); })
  .extend('uncaught', (): unknown[] => [])
  .extend('options', ({ module, hostKind, root, stdout, resources }) => {
    return () => ({
      module, fingerprint: moduleFingerprint,
      host: hostKind === 'memory' ? hostFactory('memory', root)({ stdout }) : resources.use(nodeHost({ root, stdout })),
    });
  })
  .extend<{ node: NodeApiGuest }>({
    node: async ({ options, elf, uncaught }, use) => {
      using node = await start({ ...options(), elf, memoryBytes: 64 << 20, onUncaught: (error) => uncaught.push(error) });
      await use(node);
    },
  })
  .extend('addonExports', ({ node }) => node.require('/addon.node'))
  .extend('thread', ({ node, addonExports }) => {
    const seen: number[] = [];
    addonExports.startThread((i: number) => seen.push(i), 5);
    return { node, seen };
  })
  .extend('saved', ({ node }) => {
    node.load('/addon.node');
    return { node, snapshot: node.snapshot() };
  })
  .extend('env', () => ['ARMUSER_TEST_EXPORT=armuserTestExport'])
  .extend('stubExport', ({}, { onCleanup }) => {
    onCleanup(() => { vi.unstubAllGlobals(); });
    return (value: unknown) => vi.stubGlobal('armuserTestExport', value);
  })
  .extend('load', ({ entryAddon, env, stdout }) => () => loadAddon(entryAddon, { env, stdout }));

export const addonTest = nodeTest
  .extend('builder', ({ tempDir, llvm, runChild }) => addonBuilder(tempDir, llvm, runChild))
  .extend('instanceData', ({ builder }) => builder.testInstanceData())
  .extend('clockBytes', ({ builder }) => builder.clockAddon())
  .extend('ffiLibrary', { scope: 'worker' }, () => fs.readFileSync(built('libffi_lib.so')))
  .extend('ffiDependency', { scope: 'worker' }, () => fs.readFileSync(built('libffi_dep.so')))
  .extend('promiseAddon', { scope: 'worker' }, () => fs.readFileSync(built('node-api-tests/js-native-api/test_promise/test_promise.node')));

export const PACKAGES = ['core', 'linux', 'node-api'] as const;

export const packedTest = nodeTest
  .extend('jitDir', { scope: 'worker' }, () => inject('jitDir'))
  .extend('tarballs', { scope: 'worker' }, () => inject('tarballs'))
  .extend('consumer', async ({ runChild, tempDir, tarballs }) => {
    const consumer = path.join(tempDir, 'consumer');
    fs.mkdirSync(consumer);
    fs.writeFileSync(path.join(consumer, 'package.json'), JSON.stringify({ private: true, type: 'module', dependencies: Object.fromEntries(PACKAGES.map((name) => [`@armuser/${name}`, `file:${tarballs[name]}`])) }));
    fs.copyFileSync(new URL('./packed/consumer.ts', import.meta.url), path.join(consumer, 'consumer.ts'));
    fs.copyFileSync(new URL('./packed/compiled_core.ts', import.meta.url), path.join(consumer, 'compiled_core.ts'));
    await runChild('npm', ['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--cache', path.join(tempDir, 'npm-cache')], { cwd: consumer });
    fs.mkdirSync(path.join(consumer, 'DIR'));
    fs.copyFileSync(built('threads'), path.join(consumer, 'program'));
    return consumer;
  });

export const nodeSuiteTest = nodeTest
  .extend('symbols', ({ llvm, runChild }) => async (...args: string[]) =>
    (await runChild(path.join(llvm, 'llvm-nm'), ['-j', ...args])).stdout.split('\n').filter(Boolean))
  .extend('exported', async ({ symbols }) =>
    new Set(await symbols('--defined-only', '--extern-only', fileURLToPath(import.meta.resolve('@armuser/node-api/libnode_api.so')))));

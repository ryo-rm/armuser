import fs from 'node:fs';
import path from 'node:path';
import { inject } from 'vitest';
import { fingerprint, type Host } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { linuxModuleTest as base } from '../../../tests/support/fixtures.ts';
import type { RunChild } from '../../../tests/support/child.ts';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { built, MUSL, pinned } from '../../../tests/support/pinned.ts';
import { buildGuest, FILE } from './snapshot_run.ts';
import type { MakeHost } from './conformance.ts';
import { ffiRoot, LIB, type HostKind } from './ffi_guest.ts';

const repo: string = path.resolve(import.meta.dirname, '../../..');
const linux = path.join(repo, 'tests', 'e2e', 'linux');

/** The bytes of the program NAME of tests/e2e/linux, built (a static AArch64 Linux file) in `outDir`, which the caller removes. */
export async function buildProgram(name: string, outDir: string, runChild: RunChild): Promise<Buffer> {
  await runChild('ctest', ['--build-and-test', linux, outDir, '--build-generator', 'Unix Makefiles', '--build-options',
    `-DLLVM_BIN=${built('llvm-bin')}`, `-DEXT=${path.join(repo, 'build', 'ext')}`, `-DNAMES=${name}`]);
  return fs.readFileSync(path.join(outDir, name));
}

/** What the program NAME printed on a Linux kernel, then its "exit STATUS" line (tests/e2e/linux/expected). */
export function kernelOutput(name: string): string {
  return fs.readFileSync(path.join(linux, 'expected', `${name}.txt`), 'latin1');
}

interface Manifest {
  bin: { armuser: string };
}

export const linuxTest = base
  .extend('threadsCores', { scope: 'worker' }, () => inject('threadsCores'))
  .extend('llvmBin', { scope: 'worker' }, () => built('llvm-bin'))
  .extend('touchPath', { scope: 'worker' }, () => built('touch'))
  .extend('touch', { scope: 'worker' }, ({ touchPath }) => fs.readFileSync(touchPath))
  .extend('threadsPath', { scope: 'worker' }, () => built('threads'))
  .extend('threads', { scope: 'worker' }, ({ threadsPath }) => fs.readFileSync(threadsPath))
  .extend('standIn', { scope: 'worker' }, () => fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf'))))
  .extend('musl', { scope: 'worker' }, () => pinned(MUSL))
  .extend('ffiLibraries', { scope: 'worker' }, () => ['libffi_lib.so', 'libffi_dep.so'].map(built))
  .extend('program', ({ tempDir, runChild }) => (name: string) => buildProgram(name, path.join(tempDir, 'build', name), runChild))
  .extend('manifest', { scope: 'worker' }, () => JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as Manifest)
  .extend('threadsBytes', { scope: 'worker' }, () => fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_linux_threads.wasm'))))
  .extend('threadsModule', { scope: 'file' }, ({ threadsBytes }) => WebAssembly.compile(threadsBytes))
  .extend('sharedLinux', { scope: 'file' }, async ({ threadsModule, threadsBytes }) => ({ module: threadsModule, fingerprint: await fingerprint(threadsBytes) }))
  .extend('snapshotElf', ({ tempDir, runChild }) => {
    const build = path.join(tempDir, 'build');
    fs.mkdirSync(build);
    return buildGuest(build, runChild);
  })
  .extend('snapshotRoot', ({ tempDir }) => {
    const root = path.join(tempDir, 'root');
    fs.mkdirSync(root);
    fs.writeFileSync(path.join(root, 'file.txt'), FILE);
    return root;
  })
  .extend('exampleDir', ({ tempDir, threads }) => {
    fs.mkdirSync(path.join(tempDir, 'DIR'));
    fs.writeFileSync(path.join(tempDir, 'program'), threads);
    return tempDir;
  })
  .extend('hostRoot', ({ tempDir }) => {
    const root = path.join(tempDir, 'root');
    fs.mkdirSync(root);
    return root;
  })
  .extend('ownHost', ({ resources }) => <T extends Host>(host: T): T => {
    if ('dispose' in host && typeof host.dispose === 'function') resources.defer(host.dispose.bind(host));
    return host;
  })
  .extend('hostsFor', ({ ownHost }) => (kind: HostKind, root?: string): ReturnType<typeof hostFactory> => {
    const make = hostFactory(kind, root);
    return (io) => ownHost(make(io));
  });

export const replayTest = process.env.ARMUSER_MEMORY64 === '1'
  ? linuxTest.override('modulePath', { scope: 'worker' }, () => path.join(repo, 'build/wasm64/armuser_linux.wasm'))
  : linuxTest;

export const ffiBase = linuxTest
  .extend('root', async ({ hostRoot, module, standIn, musl, ffiLibraries, ownHost, runChild }) => {
    const libDir = path.join(hostRoot, 'usr', 'lib');
    fs.mkdirSync(libDir, { recursive: true });
    await runChild('tar', ['-xzf', musl, '-C', hostRoot, '--exclude', '.*']);
    for (const file of ffiLibraries) fs.copyFileSync(file, path.join(libDir, path.basename(file)));
    fs.writeFileSync(path.join(hostRoot, 'hello.txt'), 'hello, guest\n');
    return ffiRoot(hostRoot, standIn, module, ownHost);
  });

export function ffiTest(kind: HostKind, noSleep = false) {
  return ffiBase
    .extend('guest', async ({ root }, { onCleanup }) => {
      const guest = await root.open(kind, {}, noSleep);
      onCleanup(() => guest.close());
      return guest;
    })
    .extend('lib', { auto: true }, ({ guest }) => guest.dlopen(LIB))
    .extend('mem', ({ guest }) => guest.memory);
}

export function hostArea(kind: HostKind) {
  return linuxTest.extend('area', ({ hostRoot, resources }): MakeHost => {
    if (kind === 'memory') {
      const files = new MemoryFs();
      return (io) => memoryHost({ fs: files, ...io });
    }
    return (io) => resources.use(nodeHost({ root: hostRoot, ...io }));
  });
}

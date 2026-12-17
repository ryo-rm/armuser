import fs from 'node:fs';
import path from 'node:path';
import { inject } from 'vitest';
import { fingerprint, type Host } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { linuxModuleTest as base } from '../../../tests/support/fixtures.ts';
import { buildProgram } from '../../../tests/support/linux_programs.ts';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { built } from '../../../tests/support/built.ts';
import { MUSL, pinned } from '../../../tests/support/pinned.ts';
import { buildGuest, FILE } from './snapshot_run.ts';
import type { MakeHost } from './conformance.ts';
import { ffiRoot, LIB, type HostKind } from './ffi_guest.ts';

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

export const jitTest = linuxTest
  .extend('jitFiles', { scope: 'worker' }, async () => {
    const { jitBuilt, jitKind } = await import('../../../tests/support/jit.ts');
    return {
      jit: jitBuilt(jitKind('armuser_linux_jit.wasm')), aot: jitBuilt(jitKind('armuser_linux_aot.wasm')),
      oracle: jitBuilt('armuser_linux_aot.wasm'), guest: jitBuilt('jit_spawn'),
    };
  })
  .extend('jitModules', { scope: 'worker' }, ({ jitFiles }) => ({ jit: new Uint8Array(fs.readFileSync(jitFiles.jit)), aot: new Uint8Array(fs.readFileSync(jitFiles.aot)) }))
  .extend('compiledLinux', { scope: 'file' }, async ({ jitModules }) => {
    const load = async (bytes: Uint8Array<ArrayBuffer>) => ({ bytes, module: await WebAssembly.compile(bytes), fingerprint: await fingerprint(bytes) });
    return { jit: await load(jitModules.jit), aot: await load(jitModules.aot) };
  })
  .extend('plainJitBytes', { scope: 'worker' }, async () => {
    const { plainBuilt } = await import('../../../tests/support/jit.ts');
    return new Uint8Array(fs.readFileSync(plainBuilt()));
  })
  .extend('otherAotPath', { scope: 'worker' }, async () => {
    const { jitBuilt, jitKind } = await import('../../../tests/support/jit.ts');
    return jitBuilt(jitKind('armuser_linux_aot.wasm') === 'armuser_linux_aot.wasm' ? 'armuser_linux_aot_float.wasm' : 'armuser_linux_aot.wasm');
  })
  .extend('jitElf', { scope: 'worker' }, ({ jitFiles }) => new Uint8Array(fs.readFileSync(jitFiles.guest)))
  .extend('jitGuests', { scope: 'worker' }, async () => {
    const { jitBuilt } = await import('../../../tests/support/jit.ts');
    const read = (name: string) => new Uint8Array(fs.readFileSync(jitBuilt(name)));
    return { jit_frames: read('jit_frames'), jit_clean: read('jit_clean'), jit_link: read('jit_link') };
  });

import fs from 'node:fs';
import { fingerprint } from '@armuser/linux';
import { linuxModuleTest } from '../../../../tests/support/fixtures.ts';
import { jitBuilt, jitKind, plainBuilt } from '../../../../tests/support/jit.ts';

export const jitTest = linuxModuleTest
  .extend('jitFiles', { scope: 'worker' }, () => ({
    jit: jitBuilt(jitKind('armuser_linux_jit.wasm')), aot: jitBuilt(jitKind('armuser_linux_aot.wasm')),
    oracle: jitBuilt('armuser_linux_aot.wasm'), guest: jitBuilt('jit_spawn'),
  }))
  .extend('jitModules', { scope: 'worker' }, ({ jitFiles }) => ({ jit: new Uint8Array(fs.readFileSync(jitFiles.jit)), aot: new Uint8Array(fs.readFileSync(jitFiles.aot)) }))
  .extend('compiledLinux', { scope: 'file' }, async ({ jitModules }) => {
    const load = async (bytes: Uint8Array<ArrayBuffer>) => ({ bytes, module: await WebAssembly.compile(bytes), fingerprint: await fingerprint(bytes) });
    return { jit: await load(jitModules.jit), aot: await load(jitModules.aot) };
  })
  .extend('plainJitBytes', { scope: 'worker' }, () => new Uint8Array(fs.readFileSync(plainBuilt())))
  .extend('otherAotPath', { scope: 'worker' }, () =>
    jitBuilt(jitKind('armuser_linux_aot.wasm') === 'armuser_linux_aot.wasm' ? 'armuser_linux_aot_float.wasm' : 'armuser_linux_aot.wasm'))
  .extend('jitElf', { scope: 'worker' }, ({ jitFiles }) => new Uint8Array(fs.readFileSync(jitFiles.guest)))
  .extend('jitGuests', { scope: 'worker' }, () => {
    const read = (name: string) => new Uint8Array(fs.readFileSync(jitBuilt(name)));
    return { jit_frames: read('jit_frames'), jit_clean: read('jit_clean'), jit_link: read('jit_link') };
  });

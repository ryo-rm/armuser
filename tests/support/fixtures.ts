import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inject, test as base } from 'vitest';
import { loadCore } from '@armuser/core';
import { childRunner } from './child.ts';
import type {} from './projects.ts';

export const test = base
  .extend('resources', ({}, { onCleanup }) => {
    const resources = new DisposableStack();
    onCleanup(() => resources.dispose());
    return resources;
  })
  .extend('compiled', { scope: 'worker' }, () => inject('compiled'))
  .extend('jit', { scope: 'worker' }, () => inject('jit'))
  .extend('modulePath', { scope: 'worker' }, () => inject('modulePath'))
  .extend('moduleBytes', { scope: 'worker' }, ({ modulePath }) => fs.readFileSync(modulePath))
  .extend('module', { scope: 'file' }, ({ moduleBytes }) => WebAssembly.compile(moduleBytes))
  .extend('core', ({ module }) => loadCore({ module }))
  .extend('tempDir', ({ onTestFinished }) => {
    const dir = fs.mkdtempSync(path.join(tmpdir(), 'armuser-'));
    onTestFinished(() => fs.rmSync(dir, { recursive: true, force: true }));
    return dir;
  })
  .extend('fileTempDir', { scope: 'file' }, ({}, { onCleanup }) => {
    const dir = fs.mkdtempDisposableSync(path.join(tmpdir(), 'armuser-'));
    onCleanup(() => dir.remove());
    return dir.path;
  })
  .extend('runChild', ({ signal, onTestFinished }) => childRunner({ signal, onTestFinished }));

export const linuxModuleTest = test
  .override('modulePath', { scope: 'worker', injected: true }, () => fileURLToPath(import.meta.resolve('@armuser/linux/armuser_linux.wasm')))
  .extend('loaded', { scope: 'file' }, async ({ module, moduleBytes }) => {
    const { fingerprint } = await import('@armuser/linux');
    return { module, fingerprint: await fingerprint(moduleBytes) };
  });

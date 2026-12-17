import fs from 'node:fs';
import path from 'node:path';
import { vi } from 'vitest';
import { loadCore } from '@armuser/core';
import { test as base } from '../../../tests/support/fixtures.ts';
import { FEATURES_JSON, pinned } from '../../../tests/support/pinned.ts';
import { implications } from '../../../tools/features_ast.ts';
import { Ways } from './jit/driver.ts';
import { mandatory } from './mandatory.ts';

export const coreTest = base
  .extend('buildBytes', { scope: 'worker' }, ({ jit }) => (name: string) => fs.readFileSync(path.resolve(jit.dir, name)))
  .extend('buildModule', { scope: 'file' }, ({ buildBytes }) => (name: string) => new WebAssembly.Module(buildBytes(name)))
  .extend('aotModule', { scope: 'file' }, ({ buildModule, modulePath }) =>
    buildModule(path.basename(modulePath).replace('_jit', '_aot')))
  .extend('oracleBytes', { scope: 'worker' }, ({ jit, moduleBytes, buildBytes }) =>
    jit.float ? buildBytes('armuser_core_jit.wasm') : moduleBytes)
  .extend('oracleModule', { scope: 'file' }, ({ jit, module, oracleBytes }) =>
    jit.float ? WebAssembly.compile(oracleBytes) : module)
  .extend('ways', ({ module, oracleModule, aotModule }) => Ways.create(module, oracleModule, aotModule))
  .extend('packageVersion', { scope: 'worker' }, () =>
    (JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string }).version)
  .extend('mandatoryRules', { scope: 'worker' }, () =>
    mandatory(implications(JSON.parse(fs.readFileSync(pinned(FEATURES_JSON), 'utf8')).parameters)))
  .extend('featureTable', ({ core }) => core.features())
  .extend('featuresByName', ({ featureTable }) => new Map(featureTable.map(f => [f.name, f])))
  .extend('allocator', async ({ module }) => {
    const instantiate = WebAssembly.instantiate;
    let env: WebAssembly.ModuleImports | undefined;
    using spy = vi.spyOn(WebAssembly, 'instantiate').mockImplementation(((m: WebAssembly.Module, imports: WebAssembly.Imports) => {
      env = imports.env;
      return instantiate(m, imports);
    }) as typeof WebAssembly.instantiate);
    const core = await loadCore({ module });
    return { core, calloc: env!.calloc as (n: number, size: number) => number, free: env!.free as (p: number) => void };
  });

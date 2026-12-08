// loadCore over the module the package ships: the version it reports, the forms of a module it takes and the modules it refuses before any other call.
import fs from 'node:fs';
import { beforeAll, describe, expect, test } from 'vitest';
import * as exported from '@armuser/core';
import { ArmuserError, loadCore } from '@armuser/core';
import { versionModule } from '../../../tests/support/guest.ts';
import { moduleBytes } from './module.ts';

let bytes: Uint8Array<ArrayBuffer>;
beforeAll(() => { bytes = moduleBytes(); });

describe('loadCore', () => {
  test('the version of the module is the version of the package', async () => {
    const { version } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { version: string };
    const core = await loadCore({ module: bytes });
    expect([core.version.major, core.version.minor, core.version.patch]).toEqual(version.split('.').map(Number));
  });

  test.each([
    ['a compiled WebAssembly.Module', () => WebAssembly.compile(bytes)],
    ['a Response', () => new Response(bytes)],
    ['an ArrayBuffer', () => bytes.buffer],
  ])('takes %s', async (_, module) => {
    const core = await loadCore({ module: await module() });
    expect(core.levels()).toHaveLength(16);
  });

  test.each([
    ['a module without armu_version', () => new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])],
    ['a module of another major version', () => versionModule(0x7f0000)],
    ['a Response that is not ok, such as the page of a 404', () => new Response('not found', { status: 404 })],
  ])('refuses %s with ERR_ARMUSER_MODULE', async (_, module) => {
    await expect(loadCore({ module: module() })).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_MODULE' });
  });

  test('names the status of a Response that is not ok', async () => {
    await expect(loadCore({ module: new Response('not found', { status: 404 }) })).rejects.toThrow(/404/);
  });

  test('reports a failed fetch or an unreadable response as a module error', async () => {
    const consumed = new Response(bytes);
    await consumed.arrayBuffer();
    for (const module of [new URL('unsupported-scheme://core/module'), consumed]) {
      await expect(loadCore({ module })).rejects.toMatchObject({ code: 'ERR_ARMUSER_MODULE', cause: expect.any(TypeError) });
    }
  });

  test('preserves the reason supplied by a failing response stream', async () => {
    const reason = Symbol('reader stopped');
    const module = new Response(new ReadableStream({ start(controller) { controller.error(reason); } }));
    await expect(loadCore({ module })).rejects.toMatchObject({ code: 'ERR_ARMUSER_MODULE', cause: reason });
  });

  // Bytes that are no module at all stay the error of the WebAssembly engine.
  test('rejects bytes that are no WebAssembly module with the error of the engine, not an ArmuserError', async () => {
    await expect(loadCore({ module: new Uint8Array([1, 2, 3]) })).rejects.not.toBeInstanceOf(ArmuserError);
    await expect(loadCore({ module: new Response('invalid Wasm') })).rejects.toBeInstanceOf(WebAssembly.CompileError);
  });
});

describe('the errors of the package', () => {
  test('an ArmuserError is an Error with the name ArmuserError and a string code', () => {
    const e = new ArmuserError('ERR_ARMUSER_STATE', 'x');
    expect(e).toBeInstanceOf(Error);
    expect({ name: e.name, code: e.code, message: e.message }).toEqual({ name: 'ArmuserError', code: 'ERR_ARMUSER_STATE', message: 'x' });
  });

  test('the package exports no table of numeric codes', () => {
    expect(Object.keys(exported).sort()).toEqual(['ArmuserError', 'aotEntries', 'loadCore', 'packAot', 'readAot']);
  });

  test('a loaded core has no strerror: the message of an error is its text', async () => {
    expect('strerror' in (await loadCore({ module: bytes }))).toBe(false);
  });
});

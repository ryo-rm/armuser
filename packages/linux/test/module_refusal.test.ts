// A module of another release is read as it is, so start and restore refuse, before any other call, what the loader cannot tell is its own. No module
// of the package is needed: the modules here are a few bytes.
import { describe, expect } from 'vitest';
import { test as base } from '../../../tests/support/fixtures.ts';
import { restore, start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf, versionModule } from '../../../tests/support/guest.ts';

const refused = { name: 'ArmuserError', code: 'ERR_ARMUSER_MODULE' };
const test = base.extend('program', () => ({ elf: tinyElf([movz(0, 0), movz(8, 94), SVC]), argv: ['tiny'], host: memoryHost() }));

describe('start', () => {
  test.for([
    ['a module without armu_version', () => new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])],
    ['a module of another major version', () => versionModule(0x7f0000)],
    ['a Response that is not ok, such as the page of a 404', () => new Response(null, { status: 404 })],
  ] as const)('refuses %s with ERR_ARMUSER_MODULE', async ([_, module], { program }) => {
    await expect(start({ ...program, module: module() })).rejects.toMatchObject(refused);
  });

  test('reports a failed fetch or an unreadable response with the original cause', async ({ program }) => {
    const consumed = new Response('module');
    await consumed.text();
    for (const module of [consumed, new URL('unsupported:module')]) {
      await expect(start({ ...program, module })).rejects.toMatchObject({ ...refused, cause: expect.any(TypeError) });
    }
  });

  test('preserves a response stream failure whose reason is a symbol', async ({ program }) => {
    const cause = Symbol('reader stopped');
    const module = new Response(new ReadableStream({ start(controller) { controller.error(cause); } }));
    await expect(start({ ...program, module })).rejects.toMatchObject({ ...refused, cause });
  });
});

describe('restore', () => {
  test('refuses a module of another major version with ERR_ARMUSER_MODULE', async () => {
    const snapshot = { format: 1 as const, fingerprint: '0'.repeat(64), memory: new Uint8Array(65536), globals: [], handle: 0 };
    await expect(restore({ module: versionModule(0x7f0000), host: memoryHost(), snapshot })).rejects.toMatchObject(refused);
  });
});

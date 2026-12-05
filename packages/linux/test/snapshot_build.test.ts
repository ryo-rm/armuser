// The build a snapshot names (include/armuser/linux.h, "Snapshot and restore"): the SHA-256 of the bytes of the module it was taken from, which a restore
// compares with the module it is given. The guest is three instructions that exit with status 3.
import { beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { fingerprint, restore, start, type Snapshot } from '@armuser/linux';
import { dense, sparse } from '@armuser/linux/snapshot';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { TINY_OUTCOME, finish, loadShipped, moduleBytes, tinyRun, type Loaded } from './snapshot_run.ts';

// The same module with a custom section appended: another build by its bytes, one the engine runs the same.
function otherBuild(): Uint8Array {
  const bytes = moduleBytes(), section = new Uint8Array([0, 3, 1, 'x'.charCodeAt(0), 7]);
  const out = new Uint8Array(bytes.length + section.length);
  out.set(bytes);
  out.set(section, bytes.length);
  return out;
}
const sha256 = async (bytes: Uint8Array) => Buffer.from(await crypto.subtle.digest('SHA-256', bytes as BufferSource)).toString('hex');
const freshHost = () => hostFactory('memory')();
const refusal = (code: string, message?: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, ...(message ? { message: expect.stringMatching(message) } : {}) });

let loaded: Loaded;
beforeAll(async () => { loaded = await loadShipped(); });

describe('a snapshot', () => {
  let snapshot: Snapshot;
  beforeEach(async () => {
    const session = await start(tinyRun(loaded));
    snapshot = session.snapshot();
    session.free();
  });

  test('names the build it was taken from: the SHA-256 of the module', async () => {
    expect(snapshot.fingerprint).toBe(await sha256(moduleBytes()));
  });

  test.each([
    ['sparse', (s: Snapshot) => sparse(s)],
    ['dense of sparse', (s: Snapshot) => dense(sparse(s))],
  ])('keeps its fingerprint in the %s form', (_, form) => {
    expect(form(snapshot).fingerprint).toBe(snapshot.fingerprint);
  });

  test('is refused by a restore into another build of the module', async () => {
    await expect(restore({ module: otherBuild(), host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /another build of the module/));
  });

  test('without a fingerprint is refused as a format error', async () => {
    await expect(restore({ module: moduleBytes(), host: freshHost(), snapshot: { ...snapshot, fingerprint: undefined } as unknown as Snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FORMAT'));
  });

  test('is refused by a restore into a compiled module whose fingerprint is not given', async () => {
    await expect(restore({ module: loaded.module, host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /fingerprint/));
  });

  test('restores into a compiled module whose fingerprint is given', async () => {
    const restored = await restore({ ...loaded, host: freshHost(), snapshot });
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });

  test.each([
    ['bytes', () => moduleBytes()],
    ['an ArrayBuffer', () => moduleBytes().buffer.slice(0) as ArrayBuffer],
    ['a Response', () => new Response(moduleBytes() as BodyInit)],
  ])('restores into the module given as %s', async (_, module) => {
    const restored = await restore({ module: module(), host: freshHost(), snapshot });
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });

  test('is refused by the bytes of another build even when the fingerprint option names this build', async () => {
    await expect(restore({ module: otherBuild(), fingerprint: snapshot.fingerprint, host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT'));
  });

  test.each([
    ['upper case', (good: string) => good.toUpperCase()],
    ['no hex digits', () => 'not-a-fingerprint'],
    ['too short', (good: string) => good.slice(2)],
  ])('is not restored with a fingerprint option of %s: the module is refused before the snapshot is read', async (_, bad) => {
    const good = await fingerprint(moduleBytes());
    await expect(restore({ module: loaded.module, fingerprint: bad(good), host: freshHost(), snapshot })).rejects.toThrow(TypeError);
  });
});

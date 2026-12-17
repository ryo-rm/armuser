// The build a snapshot names (include/armuser/linux.h, "Snapshot and restore"): the SHA-256 of the bytes of the module it was taken from, which a restore
// compares with the module it is given. The guest is three instructions that exit with status 3.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { fingerprint, restore, start, type Snapshot } from '@armuser/linux';
import { dense, sparse } from '@armuser/linux/snapshot';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { TINY_OUTCOME, finish, tinyRun } from './snapshot_run.ts';

// The same module with a custom section appended: another build by its bytes, one the engine runs the same.
const test = base.extend('otherBuild', { scope: 'worker' }, ({ moduleBytes: bytes }) => {
  const section = new Uint8Array([0, 3, 1, 'x'.charCodeAt(0), 7]);
  const out = new Uint8Array(bytes.length + section.length);
  out.set(bytes);
  out.set(section, bytes.length);
  return out;
});
const sha256 = async (bytes: Uint8Array) => Buffer.from(await crypto.subtle.digest('SHA-256', bytes as BufferSource)).toString('hex');
const freshHost = () => hostFactory('memory')();
const refusal = (code: string, message?: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, ...(message ? { message: expect.stringMatching(message) } : {}) });

describe('a snapshot', () => {
  const snapshotTest = test.extend('snapshot', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    return session.snapshot();
  });

  snapshotTest('names the build it was taken from: the SHA-256 of the module', async ({ snapshot, moduleBytes: linuxBytes }) => {
    expect(snapshot.fingerprint).toBe(await sha256(linuxBytes));
  });

  snapshotTest.for([
    ['sparse', (s: Snapshot) => sparse(s)],
    ['dense of sparse', (s: Snapshot) => dense(sparse(s))],
  ] as const)('keeps its fingerprint in the %s form', ([_, form], { snapshot }) => {
    expect(form(snapshot).fingerprint).toBe(snapshot.fingerprint);
  });

  snapshotTest('is refused by a restore into another build of the module', async ({ otherBuild, snapshot }) => {
    await expect(restore({ module: otherBuild, host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /another build of the module/));
  });

  snapshotTest('without a fingerprint is refused as a format error', async ({ moduleBytes: linuxBytes, snapshot }) => {
    await expect(restore({ module: linuxBytes, host: freshHost(), snapshot: { ...snapshot, fingerprint: undefined } as unknown as Snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FORMAT'));
  });

  snapshotTest('is refused by a restore into a compiled module whose fingerprint is not given', async ({ loaded, snapshot }) => {
    await expect(restore({ module: loaded.module, host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /fingerprint/));
  });

  snapshotTest('restores into a compiled module whose fingerprint is given', async ({ loaded, snapshot }) => {
    using restored = await restore({ ...loaded, host: freshHost(), snapshot });
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });

  snapshotTest.for([
    ['bytes', (bytes: Uint8Array) => bytes],
    ['an ArrayBuffer', (bytes: Uint8Array) => bytes.buffer.slice(0) as ArrayBuffer],
    ['a Response', (bytes: Uint8Array) => new Response(bytes as BodyInit)],
  ] as const)('restores into the module given as %s', async ([_, module], { moduleBytes: linuxBytes, snapshot }) => {
    using restored = await restore({ module: module(linuxBytes), host: freshHost(), snapshot });
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });

  snapshotTest('is refused by the bytes of another build even when the fingerprint option names this build', async ({ otherBuild, snapshot }) => {
    await expect(restore({ module: otherBuild, fingerprint: snapshot.fingerprint, host: freshHost(), snapshot })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT'));
  });

  snapshotTest.for([
    ['upper case', (good: string) => good.toUpperCase()],
    ['no hex digits', () => 'not-a-fingerprint'],
    ['too short', (good: string) => good.slice(2)],
  ] as const)('is not restored with a fingerprint option of %s: the module is refused before the snapshot is read', async ([_, bad], { moduleBytes: linuxBytes, loaded, snapshot }) => {
    const good = await fingerprint(linuxBytes);
    await expect(restore({ module: loaded.module, fingerprint: bad(good), host: freshHost(), snapshot })).rejects.toThrow(TypeError);
  });
});

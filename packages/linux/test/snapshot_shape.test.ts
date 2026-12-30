// What restore does with a value that has not the shape of a snapshot: it refuses it by name (ERR_ARMUSER_FORMAT) before anything of it is used.
// The pages that arrive as a stream are held to the same standard as they come.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { restore, start, type Snapshot, type SparseSnapshot } from '@armuser/linux';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { PAGE, RESERVE, TINY_OUTCOME, finish, tinyRun } from './snapshot_run.ts';
import { compactPageSource, sparse } from '@armuser/linux/snapshot';

const format = expect.objectContaining({ name: 'ArmuserError', code: 'ERR_ARMUSER_FORMAT' });
base.for(['sparse', 'compact'])('restore refuses a self-parent in a %s snapshot', async (kind, { loaded }) => {
  using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
  const snapshot = kind === 'compact' ? session.compactSnapshot() : session.snapshot();
  const memory = 'head' in snapshot ? snapshot.head : snapshot.memory;
  // Find the initial process by its pid, parent and creating thread in the saved run.
  const bytes = Buffer.from(memory.buffer, memory.byteOffset, memory.byteLength);
  const ids = Buffer.from(new BigInt64Array([100n, 1n, 1n]).buffer);
  const at = bytes.indexOf(ids);
  expect(at).toBeGreaterThan(0);
  expect(bytes.lastIndexOf(ids)).toBe(at);
  bytes.writeBigInt64LE(100n, at + 8);
  const state = 'head' in snapshot ? { snapshot, pageSource: compactPageSource(snapshot) } : { snapshot: sparse(snapshot) };
  await expect(restore({ ...loaded, ...state, host: hostFactory('memory')() }).then(s => s.free())).rejects.toThrow(format);
});
const arrive = <T>(items: T[]) => (async function* () { yield* items; })();
const test = base
  .extend('snapshots', async ({ loaded }) => {
    using session = await start(tinyRun(loaded));
    const snapshot = session.snapshot();
    const thin = sparse(snapshot);

    return { snapshot, thin };
  })
  .extend('restoreBytes', ({ moduleBytes: linuxBytes }) => (snapshot: unknown) => restore({ module: linuxBytes, host: hostFactory('memory')(), snapshot: snapshot as Snapshot }));

describe('restore of a value that is no snapshot', () => {
  test.for([
    ['undefined', undefined],
    ['null', null],
    ['an empty object', {}],
    ['the format 0', { format: 0 }],
    ['the format 1 and nothing else', { format: 1 }],
  ] as const)('%s is refused with ERR_ARMUSER_FORMAT', async ([_, value], { restoreBytes }) => {
    await expect(restoreBytes(value)).rejects.toThrow(format);
  });
});

describe('restore of a snapshot that has not its shape', () => {
  const page = () => new Uint8Array(PAGE);
  test.for<[string, (snapshot: Snapshot, thin: SparseSnapshot) => unknown]>([
    ['a size that is no whole number of pages', (_, thin) => ({ ...thin, size: thin.size + 70000 })],
    ['a size that is no number', (_, thin) => ({ ...thin, size: '65536' })],
    ['a size more than the module can hold', (_, thin) => ({ ...thin, size: 2 ** 40 })],
    ['a page past the size', (_, thin) => ({ ...thin, pages: [...thin.pages, [thin.size / PAGE, page()]] })],
    ['a page with a number that is no index', (_, thin) => ({ ...thin, pages: [[-1, page()]] })],
    ['a page that is not 4096 bytes', (_, thin) => ({ ...thin, pages: [[0, new Uint8Array(PAGE + 1)]] })],
    ['pages that are no list', (_, thin) => ({ ...thin, pages: 7 })],
    ['fewer pages than its bytes say', (_, thin) => ({ ...thin, pages: thin.pages.slice(0, -1) })],
    ['a memory that is no bytes', (snapshot) => ({ ...snapshot, memory: [1, 2, 3] })],
    ['a memory that is no whole number of pages', (snapshot) => ({ ...snapshot, memory: new Uint8Array(snapshot.memory.length + 1) })],
    ['a global the module does not export', (snapshot) => ({ ...snapshot, globals: [['no_such_global', 0]] })],
    ['a global that names a function', (snapshot) => ({ ...snapshot, globals: [['armu_wasm_linux_step', 0]] })],
    ['globals that are no list', (snapshot) => ({ ...snapshot, globals: null })],
    ['a handle of the other width', (snapshot) => ({ ...snapshot, handle: typeof snapshot.handle === 'bigint' ? Number(snapshot.handle) : BigInt(snapshot.handle) })],
    ['a handle outside the memory', (snapshot) => ({ ...snapshot, handle: typeof snapshot.handle === 'bigint' ? BigInt(snapshot.memory.length) : snapshot.memory.length })],
    ['arriving: a page past the size', (_, thin) => ({ ...thin, pages: arrive([...thin.pages, [thin.size / PAGE, page()]]) })],
    ['arriving: a page with a number that is no index', (_, thin) => ({ ...thin, pages: arrive([[-1, page()]]) })],
    ['arriving: a page that is not 4096 bytes', (_, thin) => ({ ...thin, pages: arrive([[0, new Uint8Array(PAGE + 1)]]) })],
    ['arriving: a stream that ends early', (_, thin) => ({ ...thin, pages: arrive(thin.pages.slice(0, -1)) })],
    ['arriving: a stream with more pages than its bytes say', (_, thin) => ({ ...thin, pages: arrive([...thin.pages, ...thin.pages.slice(0, 1)]) })],
    ['arriving: a page that is no pair', (_, thin) => ({ ...thin, pages: arrive([7]) })],
    ['arriving: a size that is no whole number of pages', (_, thin) => ({ ...thin, size: thin.size + 70000, pages: arrive(thin.pages) })],
  ])('%s is refused with ERR_ARMUSER_FORMAT', async ([_, bad], { restoreBytes, snapshots: { snapshot, thin } }) => {
    await expect(restoreBytes(bad(snapshot, thin))).rejects.toThrow(format);
  });

  test('the sparse snapshot that the others were made from restores', async ({ restoreBytes, snapshots: { thin } }) => {
    using restored = await restoreBytes(thin);
    await expect(finish(restored)).resolves.toEqual(TINY_OUTCOME);
  });
});

describe('the sparse form of a snapshot', () => {
  test('owns the bytes of its pages: they do not keep the whole memory alive', () => {
    const memory = new Uint8Array(64 * PAGE);
    memory[5 * PAGE + 7] = 1;
    const form = sparse({ format: 1, fingerprint: '', memory, globals: [], handle: 0 });
    expect(form.pages).toHaveLength(1);
    expect(form.pages[0][1].buffer.byteLength).toBe(PAGE);
  });
});

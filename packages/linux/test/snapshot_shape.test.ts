// What restore does with a value that has not the shape of a snapshot: it refuses it by name (ERR_ARMUSER_FORMAT) before anything of it is used.
// The pages that arrive as a stream are held to the same standard as they come.
import { beforeAll, describe, expect, test } from 'vitest';
import { restore, start, type Snapshot, type SparseSnapshot } from '@armuser/linux';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { PAGE, TINY_OUTCOME, finish, loadShipped, moduleBytes, tinyRun, type Loaded } from './snapshot_run.ts';
import { sparse } from '@armuser/linux/snapshot';

const format = expect.objectContaining({ name: 'ArmuserError', code: 'ERR_ARMUSER_FORMAT' });
const arrive = <T>(items: T[]) => (async function* () { yield* items; })();
const restoreBytes = (snapshot: unknown) => restore({ module: moduleBytes(), host: hostFactory('memory')(), snapshot: snapshot as Snapshot });

let loaded: Loaded;
let snapshot: Snapshot;
let thin: SparseSnapshot;
beforeAll(async () => {
  loaded = await loadShipped();
  const session = await start(tinyRun(loaded));
  snapshot = session.snapshot();
  thin = sparse(snapshot);
  session.free();
});

describe('restore of a value that is no snapshot', () => {
  test.each([
    ['undefined', undefined],
    ['null', null],
    ['an empty object', {}],
    ['the format 0', { format: 0 }],
    ['the format 1 and nothing else', { format: 1 }],
  ])('%s is refused with ERR_ARMUSER_FORMAT', async (_, value) => {
    await expect(restoreBytes(value)).rejects.toThrow(format);
  });
});

describe('restore of a snapshot that has not its shape', () => {
  const page = () => new Uint8Array(PAGE);
  test.each<[string, () => unknown]>([
    ['a size that is no whole number of pages', () => ({ ...thin, size: thin.size + 70000 })],
    ['a size that is no number', () => ({ ...thin, size: '65536' })],
    ['a size more than the module can hold', () => ({ ...thin, size: 2 ** 40 })],
    ['a page past the size', () => ({ ...thin, pages: [...thin.pages, [thin.size / PAGE, page()]] })],
    ['a page with a number that is no index', () => ({ ...thin, pages: [[-1, page()]] })],
    ['a page that is not 4096 bytes', () => ({ ...thin, pages: [[0, new Uint8Array(PAGE + 1)]] })],
    ['pages that are no list', () => ({ ...thin, pages: 7 })],
    ['fewer pages than its bytes say', () => ({ ...thin, pages: thin.pages.slice(0, -1) })],
    ['a memory that is no bytes', () => ({ ...snapshot, memory: [1, 2, 3] })],
    ['a memory that is no whole number of pages', () => ({ ...snapshot, memory: new Uint8Array(snapshot.memory.length + 1) })],
    ['a global the module does not export', () => ({ ...snapshot, globals: [['no_such_global', 0]] })],
    ['a global that names a function', () => ({ ...snapshot, globals: [['armu_wasm_linux_step', 0]] })],
    ['globals that are no list', () => ({ ...snapshot, globals: null })],
    ['a handle of the other width', () => ({ ...snapshot, handle: typeof snapshot.handle === 'bigint' ? Number(snapshot.handle) : BigInt(snapshot.handle) })],
    ['a handle outside the memory', () => ({ ...snapshot, handle: typeof snapshot.handle === 'bigint' ? BigInt(snapshot.memory.length) : snapshot.memory.length })],
    ['arriving: a page past the size', () => ({ ...thin, pages: arrive([...thin.pages, [thin.size / PAGE, page()]]) })],
    ['arriving: a page with a number that is no index', () => ({ ...thin, pages: arrive([[-1, page()]]) })],
    ['arriving: a page that is not 4096 bytes', () => ({ ...thin, pages: arrive([[0, new Uint8Array(PAGE + 1)]]) })],
    ['arriving: a stream that ends early', () => ({ ...thin, pages: arrive(thin.pages.slice(0, -1)) })],
    ['arriving: a stream with more pages than its bytes say', () => ({ ...thin, pages: arrive([...thin.pages, ...thin.pages.slice(0, 1)]) })],
    ['arriving: a page that is no pair', () => ({ ...thin, pages: arrive([7]) })],
    ['arriving: a size that is no whole number of pages', () => ({ ...thin, size: thin.size + 70000, pages: arrive(thin.pages) })],
  ])('%s is refused with ERR_ARMUSER_FORMAT', async (_, bad) => {
    await expect(restoreBytes(bad())).rejects.toThrow(format);
  });

  test('the sparse snapshot that the others were made from restores', async () => {
    const restored = await restoreBytes(thin);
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

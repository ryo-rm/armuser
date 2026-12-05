// What an embedder writes against snapshots: the dense and the sparse form, the compact form with its page source, the parts a worker fetches by name, and the restore.
import { describe, expectTypeOf, test } from 'vitest';
import {
  FETCH_FIRST, drive, fingerprint, restore, start,
  type CompactOptions, type CompactSnapshot, type DriveOptions, type FetchPages, type FetchRequest, type Host, type PageSource, type PageSourceTotals, type RunOutcome, type Session, type Snapshot, type SparseSnapshot, type StartOptions,
} from '@armuser/linux';
import { COMPACT_FORMAT, SNAPSHOT_FORMAT, compactFetchPages, compactPageSource, dense, readSnapshotParts, sparse, writeSnapshotParts, type ReadPartsOptions, type WritePartsOptions } from '@armuser/linux/snapshot';
import { memoryHost } from '@armuser/linux/host-memory';
import wasm from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

declare const bytes: Uint8Array<ArrayBuffer>;
declare const options: StartOptions;
declare const host: Host;
declare const session: Session;
declare const compact: CompactSnapshot;
const inflate = (stream: Uint8Array, size: number): Uint8Array => stream.subarray(0, size);

describe('a snapshot', () => {
  test('is of format 1, with the fingerprint of the build', () => {
    const snapshot = session.snapshot();
    expectTypeOf(snapshot).toEqualTypeOf<Snapshot>();
    expectTypeOf(snapshot.format).toEqualTypeOf<1>();
    expectTypeOf(snapshot.format).toExtend<typeof SNAPSHOT_FORMAT>();
    expectTypeOf(snapshot.fingerprint).toBeString();
  });

  test('has a sparse form and back', () => {
    expectTypeOf(sparse(session.snapshot())).toEqualTypeOf<SparseSnapshot>();
    expectTypeOf(dense({} as SparseSnapshot)).toEqualTypeOf<Snapshot>();
  });

  test('is handed to a function of the embedder by save', async () => {
    await session.save(async (stored: Snapshot) => { void stored.memory.length; });
  });

  test('restores a session from either form', async () => {
    expectTypeOf(restore({ module: bytes, host, snapshot: session.snapshot() })).resolves.toEqualTypeOf<Session>();
    expectTypeOf(restore({ module: bytes, host, snapshot: sparse(session.snapshot()) })).resolves.toEqualTypeOf<Session>();
  });

  test('is driven to a run outcome by a restored session', () => {
    expectTypeOf(drive(session, { budget: 10 } satisfies DriveOptions)).resolves.toEqualTypeOf<RunOutcome>();
  });

  test('has a fingerprint that the package computes from the bytes of the module', () => {
    expectTypeOf(fingerprint(bytes)).resolves.toBeString();
  });
});

describe('a compact snapshot', () => {
  test('is asked of a session started with a reserve, with a deflate and an inflate of the embedder', async () => {
    const reserved = await start({ ...options, compactReserveBytes: 32 << 20 });
    expectTypeOf(reserved.compactSnapshot({ groupPages: 4, deflate: (pages) => pages, inflate } satisfies CompactOptions)).toEqualTypeOf<CompactSnapshot>();
    expectTypeOf(compact.format).toEqualTypeOf<typeof COMPACT_FORMAT>();
  });

  test('has a page source over groups held in memory or in parts', () => {
    expectTypeOf(compactPageSource(compact)).toEqualTypeOf<PageSource>();
    const parts = compactPageSource({ head: compact.head, groups: (offset, length) => compact.groups.subarray(offset, offset + length) }, { inflate });
    expectTypeOf(parts(0, 0, 1)).toEqualTypeOf<Uint8Array | typeof FETCH_FIRST>();
  });

  test('restores under a resident limit, which a session changes and reports', async () => {
    const small = await restore({ module: bytes, host, snapshot: { format: compact.format, head: compact.head }, pageSource: compactPageSource(compact), residentLimitBytes: 48 << 20 });
    small.setResidentLimit(0);
    expectTypeOf(small.pageSourceTotals()).toEqualTypeOf<PageSourceTotals | null>();
    expectTypeOf<PageSourceTotals>().toHaveProperty('residentBytes').toBeNumber();
    expectTypeOf<PageSourceTotals>().toHaveProperty('pagesBroughtIn').toBeNumber();
    expectTypeOf<PageSourceTotals>().toHaveProperty('pagesEvicted').toBeNumber();
  });
});

describe('contents that are not in memory', () => {
  test('come from a source that holds a part of the pages and a function that fetches the others', async () => {
    const cached: PageSource = (block, page, count) => (block === 0 && page === 0 ? new Uint8Array(count * 4096) : FETCH_FIRST);
    const fetchPages: FetchPages = async (_block, _page, count, signal) => (signal.aborted ? new Uint8Array(0) : new Uint8Array(count * 4096));
    const fetching = await restore({ module: bytes, host, snapshot: { format: compact.format, head: compact.head }, pageSource: cached, fetchPages });
    if (fetching.step(1000).kind === 'fetch') expectTypeOf(fetching.fetchRequests()).toEqualTypeOf<FetchRequest[]>();
  });

  test('narrow a request on kind to the pages or the file that is wanted', () => {
    expectTypeOf<Extract<FetchRequest, { kind: 'pages' }>>().toEqualTypeOf<{ kind: 'pages'; block: number; page: number; count: number; pid: number }>();
    expectTypeOf<Extract<FetchRequest, { kind: 'file' }>>().toHaveProperty('path').toBeString();
  });

  test('come from groups read asynchronously', () => {
    const later = compactFetchPages({ head: compact.head, groups: async (offset, length, signal) => (signal.aborted ? new Uint8Array(0) : compact.groups.slice(offset, offset + length)) }, { inflate: async (stream, size) => stream.subarray(0, size) });
    expectTypeOf(later).toEqualTypeOf<FetchPages>();
  });

  test('arrive as files that a worker fetches by name, and restore from the compiled module the package ships', async () => {
    const files = new Map<string, Uint8Array>();
    await writeSnapshotParts(compact, (name, stored) => { files.set(name, stored); }, { partBytes: 1 << 20, firstTouched: [0] } satisfies WritePartsOptions);
    const stored = await readSnapshotParts(async (name) => files.get(name) ?? new Uint8Array(0), { cachedParts: 2 } satisfies ReadPartsOptions);
    expectTypeOf(wasm).toEqualTypeOf<WebAssembly.Module>();
    expectTypeOf(moduleFingerprint).toBeString();
    expectTypeOf(restore({ module: wasm, fingerprint: moduleFingerprint, host, ...stored })).resolves.toEqualTypeOf<Session>();
  });

  test('include the files of a memory host, which a function of the embedder supplies', async () => {
    const lazy = memoryHost({ fetchedFilesBytes: 32 << 20, fetchFile: async (path, signal) => (signal.aborted ? new Uint8Array(0) : new Uint8Array(path.length)) });
    expectTypeOf(lazy).toExtend<Host>();
    expectTypeOf(lazy.supplyFile({ fd: 3, path: '/later', offset: 0, length: 5 }, new AbortController().signal)).toEqualTypeOf<Promise<void>>();
  });
});

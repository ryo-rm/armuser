// The package inside workerd, as a worker uses it for a small memory: a busybox `nc` server is started, a compact snapshot of it is stored in parts (the
// parts a request touched first, first), and a guest restored from those parts, with its pages fetched when it touches them, serves requests in turn.
// The bounds are those of the busybox row of "Small memory" in README.md and packages/linux/README.md: each the measured value rounded up (bytes to a
// whole MiB, or to 64 KiB below 1 MiB; pages to a hundred), so that a change that moves a value over its bound changes the row with it.
import { env } from 'cloudflare:workers';
import { beforeAll, describe, expect, test } from 'vitest';
import { drive, restore, start, type Session } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource, readSnapshotParts, writeSnapshotParts } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import module from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import readme from '../../../README.md?raw';
import linuxReadme from '../../../packages/linux/README.md?raw';

const BOUND = { peakAtStart: 4 << 20, wasmAtStart: 35 << 20, stored: 2 << 20, atRestore: 3 << 20, pagesTouched: 100, wasmAtEnd: 9 << 20 };
const size = (bytes: number) => (bytes >= 1 << 20 ? `${bytes / (1 << 20)} MiB` : `${bytes / 1024} KiB`);
const ROW = `| busybox 1.37.0 (static), \`nc\` server, 16 MiB guest memory, in workerd, 2 requests | ${size(BOUND.peakAtStart)} | ${size(BOUND.wasmAtStart)} | ${size(BOUND.stored)} | ${size(BOUND.atRestore)} | ${BOUND.pagesTouched} | ${size(BOUND.wasmAtEnd)} | none |`;

async function asset(name: string) {
  const response = await (env as { ASSETS: Fetcher }).ASSETS.fetch(new URL(name, 'https://assets/'));
  if (!response.ok) throw new Error(`the asset ${name} answered ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
}

// The asset of a file of the root is named by the hex SHA-256 of its guest path.
async function rootAsset(file: string) {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(file)));
  return asset(`root/${Array.from(digest, b => b.toString(16).padStart(2, '0')).join('')}`);
}

// One GET on a new connection to the guest, which runs while the request waits and stops when it is answered.
async function request(session: Session, pathname: string) {
  const stop = new AbortController(), driving = drive(session, { signal: stop.signal });
  const { readable, writable } = await session.connect(8080);
  const writer = writable.getWriter();
  await writer.write(new TextEncoder().encode(`GET ${pathname} HTTP/1.0\r\n\r\n`));
  await writer.close();
  const body = await new Response(readable).text();
  stop.abort();
  await expect(driving).rejects.toMatchObject({ name: 'AbortError' });
  return body;
}

describe('a busybox server restored from the parts of its snapshot', () => {
  let files: Parameters<MemoryFs['add']>[], bytes: Map<string, Uint8Array>;
  const rootFs = (later: boolean) => {
    const fs = new MemoryFs();
    for (const [file, kind, given] of files) {
      const { later: size, ...options } = given ?? {};
      fs.add(file, kind, kind === 'file' ? (later ? { ...options, later: size } : { ...options, bytes: bytes.get(file) }) : options);
    }
    return fs;
  };
  const measured: Record<string, number> = {};
  let parts = 0, fetched = 0, first = '', second = '';

  beforeAll(async () => {
    files = JSON.parse(new TextDecoder().decode(await asset('files.json')));
    bytes = new Map();
    for (const [file, kind] of files) if (kind === 'file') bytes.set(file, await rootAsset(file));

    // The server until every thread waits: nc waits for a connection.
    const booted = await start({ module, fingerprint: moduleFingerprint, elf: bytes.get('/bin/busybox')!, argv: ['sh', '-c', 'exec nc -lk -p 8080 -e /srv/respond'], env: ['PATH=/bin'],
      host: memoryHost({ fs: rootFs(false) }), memoryBytes: 16 << 20, compactReserveBytes: 16 << 20 });
    let outcome;
    do outcome = booted.step(1 << 24); while (outcome.kind === 'yield');
    if (outcome.kind !== 'wait') throw new Error(JSON.stringify(outcome));
    const atStart = booted.memoryReport().run;
    const snapshot = booted.compactSnapshot({ groupPages: 1 });
    Object.assign(measured, { peakAtStart: atStart.peakBytes, wasmAtStart: atStart.wasmMemoryBytes, stored: snapshot.head.length + snapshot.groups.length });
    booted.free();

    // The groups one request touches, in the order it touches them, from a restore of the snapshot with files whose contents come later.
    const touched = new Set<number>();
    const check = await restore({ module, fingerprint: moduleFingerprint, host: memoryHost({ fs: rootFs(true), fetchFile: async (path) => bytes.get(path)! }), snapshot: { format: COMPACT_FORMAT, head: snapshot.head },
      pageSource: compactPageSource({ head: snapshot.head, groups: (offset, length) => { touched.add(offset); return snapshot.groups.subarray(offset, offset + length); } }) });
    const seq = await request(check, '/seq');
    if (!/^HTTP\/1.0 200 OK\r\n\r\n1\n2\n/.test(seq)) throw new Error(`the restore that records the first touches answered ${JSON.stringify(seq.slice(0, 80))}`);
    check.free();

    // The parts of 64 KiB, and the guest restored from them.
    const stored = new Map<string, Uint8Array>();
    await writeSnapshotParts(snapshot, (name, content) => { stored.set(name, content); }, { partBytes: 65536, firstTouched: touched });
    parts = [...stored.keys()].filter((name) => name.startsWith('part-')).length;
    const restoredParts = await readSnapshotParts(async (name) => { if (name.startsWith('part-')) fetched++; return stored.get(name)!; }, { cachedParts: 2 });
    const session = await restore({ module, fingerprint: moduleFingerprint, host: memoryHost({ fs: rootFs(true), fetchFile: async (path) => bytes.get(path)! }), ...restoredParts });
    measured.atRestore = session.memoryReport().run.wasmMemoryBytes;
    first = await request(session, '/count');
    measured.pagesTouched = session.pageSourceTotals()!.pagesBroughtIn;
    second = await request(session, '/count');
    measured.wasmAtEnd = session.memoryReport().run.wasmMemoryBytes;
    session.free();
    console.log('measured:', JSON.stringify(measured));
  });

  test('serves the requests in turn, and what it wrote stays for the next', () => {
    expect([first, second]).toEqual(['HTTP/1.0 200 OK\r\n\r\ncount 1\n', 'HTTP/1.0 200 OK\r\n\r\ncount 2\n']);
  });

  test('fetched some parts of the snapshot, not all of them', () => {
    expect(fetched).toBeGreaterThan(0);
    expect(fetched).toBeLessThan(parts);
  });

  test.each(Object.keys(BOUND) as (keyof typeof BOUND)[])('holds %s within its bound', (name) => {
    expect(measured[name]).toBeLessThanOrEqual(BOUND[name]);
  });

  test.each([['README.md', readme], ['packages/linux/README.md', linuxReadme]])('the busybox row of %s is the bounds', (_, text) => {
    expect(text).toContain(ROW);
  });
});

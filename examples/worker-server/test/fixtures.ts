import { env } from 'cloudflare:workers';
import { expect } from 'vitest';
import { base } from '../../../tests/support/base';
import { drive, restore, start, type CompactSnapshot, type Session } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource, readSnapshotParts, writeSnapshotParts } from '@armuser/linux/snapshot';
import { memoryHost } from '@armuser/linux/host-memory';
import { readRoot } from '@armuser/linux/assets';
import module from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

const ASSETS = (env as { ASSETS: Fetcher }).ASSETS;

async function request(session: Session, pathname: string) {
  const stop = new AbortController(), driving = drive(session, { signal: stop.signal });
  try {
    const { readable, writable } = await session.connect(8080);
    const writer = writable.getWriter();
    await writer.write(new TextEncoder().encode(`GET ${pathname} HTTP/1.0\r\n\r\n`));
    await writer.close();
    return await new Response(readable).text();
  } finally {
    stop.abort();
    await expect(driving).rejects.toMatchObject({ name: 'AbortError' });
  }
}

export const serverTest = base
  .extend('measurement', { scope: 'file' }, async () => {
    const forever = new AbortController().signal;
    const measured: Record<string, number> = {};
    let snapshot: CompactSnapshot;
    {
      const boot = await readRoot(ASSETS);
      using booted = await start({ module, fingerprint: moduleFingerprint, elf: await boot.fetchFile('/bin/busybox', forever), argv: ['sh', '-c', 'exec nc -lk -p 8080 -e /srv/respond'], env: ['PATH=/bin'],
        host: memoryHost({ ...boot }), memoryBytes: 16 << 20, compactReserveBytes: 16 << 20 });
      let outcome;
      do {
        outcome = booted.step(1 << 24);
        if (outcome.kind === 'fetch') await booted.supply();
      } while (outcome.kind === 'yield' || outcome.kind === 'fetch');
      if (outcome.kind !== 'wait') throw new Error(JSON.stringify(outcome));
      const atStart = booted.memoryReport().run;
      snapshot = booted.compactSnapshot({ groupPages: 1 });
      Object.assign(measured, { peakAtStart: atStart.peakBytes, wasmAtStart: atStart.wasmMemoryBytes, stored: snapshot.head.length + snapshot.groups.length });
    }

    const touched = new Set<number>();
    {
      using check = await restore({ module, fingerprint: moduleFingerprint, host: memoryHost({ ...await readRoot(ASSETS) }), snapshot: { format: COMPACT_FORMAT, head: snapshot.head },
        pageSource: compactPageSource({ head: snapshot.head, groups: (offset, length) => { touched.add(offset); return snapshot.groups.subarray(offset, offset + length); } }) });
      const seq = await request(check, '/seq');
      if (!/^HTTP\/1.0 200 OK\r\n\r\n1\n2\n/.test(seq)) throw new Error(`the restore that records the first touches answered ${JSON.stringify(seq.slice(0, 80))}`);
    }

    const stored = new Map<string, Uint8Array>();
    await writeSnapshotParts(snapshot, (name, content) => { stored.set(name, content); }, { partBytes: 65536, firstTouched: touched });
    const parts = [...stored.keys()].filter((name) => name.startsWith('part-')).length;
    let fetched = 0;
    const restoredParts = await readSnapshotParts(async (name) => { if (name.startsWith('part-')) fetched++; return stored.get(name)!; }, { cachedParts: 2 });
    using session = await restore({ module, fingerprint: moduleFingerprint, host: memoryHost({ ...await readRoot(ASSETS) }), ...restoredParts });
    measured.atRestore = session.memoryReport().run.wasmMemoryBytes;
    const first = await request(session, '/count');
    measured.pagesTouched = session.pageSourceTotals()!.pagesBroughtIn;
    const second = await request(session, '/count');
    measured.wasmAtEnd = session.memoryReport().run.wasmMemoryBytes;
    console.log('measured:', JSON.stringify(measured));
    return { first, second, fetched, parts, measured };
  });

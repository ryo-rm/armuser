import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { restore, start, type Session } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { compactPageSource } from '@armuser/linux/snapshot';
import { buildGuest, sinks, stepUntil, type Sinks } from './snapshot_run.ts';

const MiB = 1 << 20;
const BESIDE_GUEST = 8 * MiB;
const AT_RESTORE = 4 * MiB;

const run = (session: Session) => session.memoryReport().run;

const test = base
  .extend('large', ({ tempDir, runChild }) => buildGuest(tempDir, runChild, 'large'))
  .extend('startLarge', ({ loaded, large, resources }) => async (argv: string[], io: Sinks['io'], compactReserveBytes = 0) => {
    const fs = new MemoryFs();
    fs.add('/large', 'file', { bytes: large, mode: 0o755 });
    return resources.use(await start({ ...loaded, elf: large, argv, host: memoryHost({ fs, ...io }), memoryBytes: 64 * MiB, compactReserveBytes }));
  });

describe.for([
  ['a start', ['/large']],
  ['an execve', ['/large', '/large']],
] as const)('the memory of the module after %s of a large program', ([, argv]) => {
  const ready = (compactReserveBytes: number) => test.extend('session', async ({ startLarge }) => {
    const { out, io } = sinks();
    const session = await startLarge([...argv], io, compactReserveBytes);
    stepUntil(session, out, 'ready');
    return session;
  });

  ready(0)('is what the guest holds and a margin', ({ session }) => {
    expect(run(session).wasmMemoryBytes).toBeLessThanOrEqual(run(session).heldBytes + BESIDE_GUEST);
  });

  // The reserve is address space of the module, so only the snapshot test sets it.
  ready(64 * MiB)('is small in a compact snapshot restored before it asks for a page', async ({ session, loaded }) => {
    const compact = session.compactSnapshot({ groupPages: 4 });
    using restored = await restore({ ...loaded, host: memoryHost(), snapshot: compact, pageSource: compactPageSource(compact) });
    expect(restored.pageSourceTotals()).toMatchObject({ pagesBroughtIn: 0 });
    expect(run(restored).wasmMemoryBytes).toBeLessThanOrEqual(AT_RESTORE);
  });
});

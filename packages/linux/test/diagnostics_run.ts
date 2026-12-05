// A run of a guest that the diagnostics tests read: its memory report and its record of first touches, taken when the guest has exited.
import { run, type FirstTouch, type MemoryReport, type Outcome } from '@armuser/linux';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { shippedModule } from './module.ts';

type HostKind = (typeof HOST_KINDS)[number];

/** What a run printed on its standard output, how it ended, and what the session held then. */
export interface Observed {
  outcome: Outcome;
  stdout: string;
  report: MemoryReport;
  touched: FirstTouch | null;
}

/** Runs `elf` on the module the package ships, over the files of `more.root` (none by default) on the host of `kind`, and reads the report and the first touches when it ended. */
export async function observe(kind: HostKind, elf: Uint8Array, argv: string[], more: { root?: string; stdin?: Uint8Array; firstTouchFrames?: number } = {}): Promise<Observed> {
  const out: Buffer[] = [];
  const host = hostFactory(kind, more.root)({ stdin: more.stdin ?? new Uint8Array(0), stdout: (b) => { out.push(Buffer.from(b)); }, stderr: () => {} });
  let report!: MemoryReport, touched: FirstTouch | null = null;
  const outcome = await run({ module: await shippedModule(), elf, argv, host, firstTouchFrames: more.firstTouchFrames,
    ended: (session) => { report = session.memoryReport(); touched = session.firstTouch(); } });
  return { outcome, stdout: Buffer.concat(out).toString(), report, touched };
}

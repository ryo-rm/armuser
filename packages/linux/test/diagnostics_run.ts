// A run of a guest that the diagnostics tests read: its memory report and its record of first touches, taken when the guest has exited.
import { run, type FirstTouch, type MemoryReport, type Outcome } from '@armuser/linux';
import type { hostFactory } from '../../../tests/support/hosts.ts';

/** What a run printed on its standard output, how it ended, and what the session held then. */
export interface Observed {
  outcome: Outcome;
  stdout: string;
  report: MemoryReport;
  touched: FirstTouch | null;
}

export async function observe(module: WebAssembly.Module, makeHost: ReturnType<typeof hostFactory>, elf: Uint8Array, argv: string[], more: { stdin?: Uint8Array; firstTouchFrames?: number; directMmap?: boolean } = {}): Promise<Observed> {
  const out: Buffer[] = [];
  const host = makeHost({ stdin: more.stdin ?? new Uint8Array(0), stdout: (b) => { out.push(Buffer.from(b)); }, stderr: () => {} });
  let report!: MemoryReport, touched: FirstTouch | null = null;
  const outcome = await run({ module, elf, argv, host, firstTouchFrames: more.firstTouchFrames, directMmap: more.directMmap,
    ended: (session) => { report = session.memoryReport(); touched = session.firstTouch(); } });
  return { outcome, stdout: Buffer.concat(out).toString(), report, touched };
}

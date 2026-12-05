// What an embedder writes against the memory report and the record of first touches: the report of a session, and its text forms.
import { expectTypeOf, test } from 'vitest';
import type { FirstTouch, MemoryReport, Session } from '@armuser/linux';
import { elfSymbols, foldedStacks, memoryReportText, smapsText, symbolizer } from '@armuser/linux/diagnostics';

declare const session: Session;
declare const bytes: Uint8Array;

test('a session gives the report and the record as data, which the diagnostics write as text', () => {
  const report = session.memoryReport();
  expectTypeOf(report).toEqualTypeOf<MemoryReport>();
  expectTypeOf(session.firstTouch()).toEqualTypeOf<FirstTouch | null>();
  expectTypeOf(smapsText(report.processes[0])).toBeString();
  expectTypeOf(memoryReportText(report)).toBeString();
});

test('symbols are read from an ELF file, and name the addresses of the stacks', () => {
  const name = symbolizer(session.memoryReport(), () => null);
  expectTypeOf(name).toEqualTypeOf<(address: number, options?: { after?: boolean }) => string>();
  expectTypeOf(elfSymbols(bytes)).toExtend<{ symbols: [number, number, string][] } | null>();
  expectTypeOf(foldedStacks({} as FirstTouch, name, { kinds: ['mmap'] })).toBeString();
});

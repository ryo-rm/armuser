// The record of first touches through the JavaScript API (include/armuser/linux.h, "First touch") and its folded stacks in @armuser/linux/diagnostics.
// tests/e2e/guest/touch.c has known call chains and is built with frame pointers, so each chain is exact.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import * as diagnostics from '@armuser/linux/diagnostics';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { observe } from './diagnostics_run.ts';

describe.each(HOST_KINDS)('the first touches of the touch guest on the %s host', (kind) => {
  const test = base.extend('observed', async ({ module, touch, hostsFor }) => {
    const r = await observe(module, hostsFor(kind), touch, ['touch'], { stdin: Buffer.from('hello'), firstTouchFrames: 16 });
    const symbolize = diagnostics.symbolizer(r.report, (p) => (p === 'touch' ? touch : null));
    const folded = diagnostics.foldedStacks(r.touched!, symbolize);
    const lines = new Map(folded.trimEnd().split('\n').map((l) => [l.slice(0, l.lastIndexOf(' ')), Number(l.slice(l.lastIndexOf(' ') + 1))]));
    const at = (...names: string[]) => lines.get(['_start', 'start_c', 'main', ...names].join(';'));
    return { r, lines, at, symbolize };
  });

  test('are those of a guest that runs to its end', ({ observed: { r } }) => {
    expect(r.outcome.kind).toBe('exit');
    expect(r.stdout).toBe('done\n');
  });

  test.for<[string[], number, string]>([
    [['warm_cache', 'fill'], 7 * 4096, 'a function of one chain'],
    [['parse', 'build_index', 'fill'], 3 * 4096, 'a function of a deeper chain'],
    [['parse', 'fill'], 2 * 4096, 'the same function from another chain'],
    [['fill'], (11 + 5) * 4096, 'a lazy area and the heap, from the same chain'],
    [['slurp', 'sys6'], 1 * 4096, 'the page that a system call wrote for the guest'],
  ])('attribute exactly the pages of the chain %j: %i bytes (%s)', ([chain, bytes], { observed: { at } }) => {
    expect(at(...chain)).toBe(bytes);
  });

  test('attribute the first stack to the layer', ({ observed: { lines } }) => {
    expect(lines.get('(loader)')).toBeGreaterThanOrEqual(4096);
  });

  test('add up to the pages touched less what was dropped', ({ observed: { r, lines } }) => {
    const total = [...lines.values()].reduce((a, b) => a + b, 0);
    expect(total).toBe(r.touched!.pages * 4096 - r.touched!.droppedBytes);
  });

  test('are what the run held at the end', ({ observed: { r } }) => {
    expect(r.report.run.heldBytes).toBe(r.touched!.pages * 4096);
  });

  test('name the calls that map and the break, with what they asked for, and drop no event', ({ observed: { r, symbolize } }) => {
    const calls = diagnostics.foldedStacks(r.touched!, symbolize, { kinds: ['mmap', 'brk'] });
    expect(calls).toMatch(/^_start;start_c;main;map;sys6 2359296$/m);
    expect(calls).toMatch(/^_start;start_c;main;grow;sys6 20480$/m);
    expect(r.touched!.droppedEvents).toBe(0);
  });

  // The process is named by its index in the report: an index that names none is refused, not answered with bare addresses.
  test('are symbolized for the process that the index names', ({ observed: { r } }) => {
    expect(diagnostics.symbolizer(r.report, () => null, { processIndex: 0 })).toBeTypeOf('function');
  });

  test.for([[1], [-1], [1.5], ['0']] as const)('are not symbolized for the process index %j', ([processIndex], { observed: { r } }) => {
    expect(() => diagnostics.symbolizer(r.report, () => null, { processIndex: processIndex as number })).toThrow(RangeError);
  });
});

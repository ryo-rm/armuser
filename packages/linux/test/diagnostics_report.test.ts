// The memory report through the JavaScript API (include/armuser/linux.h, "Memory report") and its text forms in @armuser/linux/diagnostics.
// The report of the layer is compared with the smaps of a kernel: tests/e2e/linux/smaps.c prints the places of its mappings, and its output on AArch64 Linux is
// recorded in tests/e2e/linux/expected/smaps.txt.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import type { MemoryReport } from '@armuser/linux';
import * as diagnostics from '@armuser/linux/diagnostics';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { buildProgram, kernelOutput } from '../../../tests/support/linux_programs.ts';
import { observe, type Observed } from './diagnostics_run.ts';

type Mapping = MemoryReport['processes'][number]['mappings'][number];
const perms = (m: Mapping) => (m.prot.read ? 'r' : '-') + (m.prot.write ? 'w' : '-') + (m.prot.execute ? 'x' : '-') + (m.shared ? 's' : 'p');
const unmapped = (m: Mapping) => !m.prot.read && !m.prot.write && !m.prot.execute;

// The words of smaps.c for the mappings of the guest in the report, in the order of the regions it listed.
function smapsWords(regions: { name: string; lo: number; hi: number; rss: number }[], report: MemoryReport): string {
  const maps = report.processes[0]!.mappings, lines: string[] = [];
  for (const r of regions) {
    for (const m of maps) {
      if (m.start >= r.lo && m.end <= r.hi) lines.push(`${r.name} ${perms(m)} ${m.sizeBytes / 1024}kB off=0x${m.offset.toString(16)}${m.name ? ` ${m.name}` : ''}${r.rss === 1 || (r.rss === 2 && unmapped(m)) ? ` rss=${m.rssBytes / 1024}kB` : ''}`);
    }
  }
  for (const m of maps) if (m.name === '[heap]') lines.push(`heap ${perms(m)} ${m.sizeBytes / 1024}kB off=0x${m.offset.toString(16)} [heap]`);
  for (const m of maps) if (m.name === '[stack]') lines.push(`stack ${perms(m)} [stack]`);
  return `${lines.join('\n')}\n`;
}

describe.each(HOST_KINDS)('the memory report of the smaps guest on the %s host', (kind) => {
  let work: string, r: Observed, maps: Mapping[];

  beforeAll(async () => {
    work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-report-'));
    const root = path.join(work, 'root');
    fs.mkdirSync(root);
    fs.writeFileSync(path.join(root, 'file.txt'), 'one\ntwo\nthree\nfour\n');
    r = await observe(kind, buildProgram('smaps', path.join(work, 'build')), ['/bin/smaps'], { root });
    maps = r.report.processes[0]!.mappings;
  });
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  const by = (name: string) => maps.filter((m) => m.name === name);

  test('has the mappings of the smaps of a kernel, in size, protection, offset and name', () => {
    expect(r.outcome.kind).toBe('exit');
    const regions = r.stdout.trim().split('\n').map((l) => {
      const [, name, lo, hi, rss] = l.split(' ') as [string, string, string, string, string?];
      return { name, lo: Number(lo), hi: Number(hi), rss: rss === 'rss' ? 1 : rss === 'rss0' ? 2 : 0 };
    });
    // What cannot agree: the stack, which the layer reserves whole (8 MiB, held), and the Rss of what the layer holds whole: only the area of 1 MiB is compared.
    expect(smapsWords(regions, r.report)).toBe(kernelOutput('smaps').replace(/exit 0\n$/, ''));
  });

  test('holds a file whole when it is mapped, and tells no page of it from the file', () => {
    expect(by('/file.txt').map((m) => [m.sizeBytes, m.rssBytes, m.privateDirtyBytes, m.offset])).toEqual([[8192, 8192, null, 0]]);
  });

  test('holds the stack whole', () => {
    const [stack] = by('[stack]');
    expect(stack!.sizeBytes).toBe(8 << 20);
    expect(stack!.rssBytes).toBe(8 << 20);
  });

  test('names the protections read, write and execute', () => {
    expect(Object.keys(maps[0]!.prot)).toEqual(['read', 'write', 'execute']);
  });

  test('holds the pages of the heap that were touched, and says they are dirty', () => {
    const [heap] = by('[heap]');
    expect(heap!.rssBytes).toBe(3 * 4096);
    expect(heap!.privateDirtyBytes).toBe(3 * 4096);
  });

  test('holds of a lazy area the pages that were touched', () => {
    expect(maps.find((m) => m.sizeBytes === 1 << 20)!.rssBytes).toBe(3 * 4096);
  });

  test('holds nothing of a reservation that was never touched, and whole what a reservation opened', () => {
    const idle = maps.find((m) => m.sizeBytes === 4 << 20 && unmapped(m))!;
    const opened = maps.find((m) => m.sizeBytes === 8 * 4096 && m.prot.read && m.prot.write && !m.prot.execute && m.start === 0x3000000)!;
    expect(idle.rssBytes).toBe(0);
    expect(opened.rssBytes).toBe(8 * 4096);
    expect(maps.find((m) => m.start === opened.end)!.rssBytes).toBe(0);
  });

  test('holds of a MAP_NORESERVE area what was touched', () => {
    expect(maps.find((m) => m.sizeBytes === 2 << 20 && m.prot.read && m.prot.write && !m.prot.execute)!.rssBytes).toBe(2 * 4096);
  });

  test('lists the mappings in address order', () => {
    expect(maps.map((m) => m.start)).toEqual([...maps.map((m) => m.start)].sort((a, b) => a - b));
  });

  test('totals the run: one process, the memory it was given, what it holds, the code cache and the linear memory of the module', () => {
    expect(r.report.run.processes).toBe(1);
    expect(r.report.run.memoryBytes).toBe(64 << 20);
    expect(r.report.run.heldBytes).toBe(r.report.processes[0]!.heldBytes);
    expect(r.report.run.codeCacheBytes).toBeGreaterThan(0);
    expect(r.report.run.wasmMemoryBytes).toBeGreaterThanOrEqual(64 << 20);
  });

  test('has no first touches in a run that does not record them', () => {
    expect(r.touched).toBeNull();
  });

  describe('smapsText', () => {
    test('has one record for each mapping, in the layout of /proc/PID/smaps', () => {
      const text = diagnostics.smapsText(r.report.processes[0]!);
      const records = text.split(/^(?=[0-9a-f]+-[0-9a-f]+ )/m).filter(Boolean);
      expect(records).toHaveLength(maps.length);
      for (const record of records) expect(record.split('\n')[0]).toMatch(/^[0-9a-f]{8,}-[0-9a-f]{8,} [r-][w-][x-][ps] [0-9a-f]{8,} 00:00 0( +\S.*)?$/);
    });

    test('has the fields Size, Rss and KernelPageSize in kB for each mapping', () => {
      const text = diagnostics.smapsText(r.report.processes[0]!);
      const records = text.split(/^(?=[0-9a-f]+-[0-9a-f]+ )/m).filter(Boolean);
      for (const record of records) for (const field of ['Size', 'Rss', 'KernelPageSize']) expect(record).toMatch(new RegExp(`^${field}: +\\d+ kB$`, 'm'));
    });

    test('has Rss fields that add up to the Rss of the process', () => {
      const rss = [...diagnostics.smapsText(r.report.processes[0]!).matchAll(/^Rss: +(\d+) kB$/gm)].reduce((sum, m) => sum + Number(m[1]), 0);
      expect(rss * 1024).toBe(r.report.processes[0]!.rssBytes);
    });
  });

  test('memoryReportText has the section of the run', () => {
    expect(diagnostics.memoryReportText(r.report)).toMatch(/==> run <==/);
  });
});

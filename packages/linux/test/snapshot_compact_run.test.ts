// The run of a compact snapshot (include/armuser/linux.h, "Compact snapshot and the page source", "Swap" and "Fetch"): a session started with the reserve takes
// one, goes on from it, and a restore of it begins with the kept memory alone and gets a page when the run first touches it, under a resident limit, with
// swap, or by fetchPages. The guest is guests/snapshot.c on the memory host; what the other host adds is tested with the whole snapshot (snapshot_restore.test.ts).
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { FETCH_FIRST, drive, restore, start, type CompactSnapshot, type PageSourceTotals, type Session, type SwapOut } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource } from '@armuser/linux/snapshot';
import { CUTS, EXPECTED, MiB, PAGE, RESERVE, TINY_OUTCOME, compactOptions, finish, guestOptions, memoryHosts, sinks, stepUntil, text, tinyRun } from './snapshot_run.ts';

const { inflate } = compactOptions;
const refusal = (code: string, message: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(message) });
const zeroPage = () => new Uint8Array(PAGE);
const SECOND_LINE = Object.values(CUTS)[0];
// What the program `store` writes: its start, the sum of a byte in each of 768 pages (1 to 100, seven times and then 1 to 68), and its end.
const STORED = 'start\nsum 37696\nend\n';

const test = base.extend('compactAt', ({ loaded, snapshotElf: elf, resources }) => async function (until: string, program = 'lines') {
  const first = sinks();
  const hosts = memoryHosts();
  const session = resources.use(await start(guestOptions(loaded, elf, hosts(first.io), program, { compactReserveBytes: RESERVE })));
  expect(stepUntil(session, first.out, until).kind).toBe('yield');
  const whole = session.snapshot().memory.length;
  const compact = session.compactSnapshot(compactOptions);
  const source = compactPageSource(compact, { inflate });
  const restoreWith = async (more: object = {}) => {
    const rest = sinks(first.out);
    const restored = await restore({ ...loaded, host: hosts(rest.io), snapshot: { format: compact.format, head: compact.head }, pageSource: source, ...more });
    return { restored, rest };
  };
  return { session, first, whole, compact, source, restoreWith, hosts };
});

describe('compactSnapshot', () => {
  describe('of a session started with the reserve', () => {
    test('refuses a group of 3 pages with a RangeError', async ({ loaded }) => {
      using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
      expect(() => session.compactSnapshot({ groupPages: 3 as 4 })).toThrow(RangeError);
    });

    test('refuses a deflate without inflate', async ({ loaded }) => {
      using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
      expect(() => session.compactSnapshot({ deflate: (b) => b })).toThrow(/deflate needs inflate/);
    });

    test('refuses a second compact snapshot with ERR_ARMUSER_STATE, because the session has its page source', async ({ loaded }) => {
      using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
      session.compactSnapshot();
      expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_STATE', /has a page source already/));
    });

    test('has the page source that the snapshot makes: its totals are those of a run that has brought in no page', async ({ loaded }) => {
      using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
      expect(session.pageSourceTotals()).toBeNull();
      session.compactSnapshot();
      expect(session.pageSourceTotals()).toMatchObject({ pagesBroughtIn: 0, pagesEvicted: 0 });
    });
  });

  describe('of a session started without the reserve', () => {
    test('is refused with ERR_ARMUSER_STATE, naming the entry', async ({ loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_STATE', /armu_wasm_linux_set_page_source: bad argument \(ARMU_ERR_ARG\)/));
    });

    test('leaves the session without a page source, and running to its outcome', async ({ loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.compactSnapshot()).toThrow();
      expect(session.pageSourceTotals()).toBeNull();
      expect(session.step()).toEqual(TINY_OUTCOME);
    });

    test('has no page source: setResidentLimit is refused with ERR_ARMUSER_STATE', async ({ loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.setResidentLimit(8 << 20)).toThrow(refusal('ERR_ARMUSER_STATE', /armu_wasm_linux_set_resident_limit: not now \(ARMU_ERR_STATE\)/));
    });

    test('has no page source: setSwapOut says that swapOut needs pageSource', async ({ loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.setSwapOut(() => true)).toThrow(/swapOut needs pageSource/);
    });

    test('takes a setSwapOut that is no function as a TypeError', async ({ loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.setSwapOut(null as unknown as SwapOut)).toThrow(TypeError);
    });

    test.for([
      ['4096 MiB, more than a run can hold', 4096 * 2 ** 20],
      ['1.5 MiB, no whole number of MiB', 1.5 * 2 ** 20],
      ['4096 bytes, no whole number of MiB', 4096],
    ] as const)('takes a resident limit of %s as a RangeError', async ([_, bytes], { loaded }) => {
      using session = await start(tinyRun(loaded));
      expect(() => session.setResidentLimit(bytes)).toThrow(RangeError);
    });
  });
});

test('the format of a compact snapshot is named by COMPACT_FORMAT of @armuser/linux/snapshot', () => {
  expect(COMPACT_FORMAT).toBe('compact-1');
});

describe('start', () => {
  test('refuses a negative reserve with a RangeError', async ({ loaded }) => {
    await expect(start(tinyRun(loaded, { compactReserveBytes: -1 }))).rejects.toThrow(RangeError);
  });
});

// The options of restore that are refused before the module grows, on the head of a compact snapshot of the build.
describe('restore of a compact snapshot', () => {
  const headTest = test
    .extend('head', async ({ loaded }) => {
      using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
      const head = session.compactSnapshot().head;

      return head;
    })
    .extend('compact', ({ head }) => () => ({ format: 'compact-1' as const, head }));

  const host = () => memoryHosts()();

  headTest('without the pageSource option is refused, naming the option', async ({ loaded, compact }) => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact() })).rejects.toThrow(/restored with the pageSource option/);
  });

  headTest('with a resident limit of 4096 MiB is a RangeError', async ({ loaded, compact }) => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), pageSource: zeroPage, residentLimitBytes: 4096 * 2 ** 20 })).rejects.toThrow(RangeError);
  });

  headTest('with a pageSource that is no function is a TypeError', async ({ loaded, compact }) => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), pageSource: 'not a function' as unknown as () => Uint8Array })).rejects.toThrow(TypeError);
  });

  headTest('with a fetchPages that is no function is a TypeError', async ({ loaded, compact }) => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), fetchPages: 1 as unknown as () => Promise<Uint8Array> })).rejects.toThrow(TypeError);
  });

  headTest('into another build of the module is refused with ERR_ARMUSER_FINGERPRINT before the module grows', async ({ moduleBytes: linuxBytes, compact }) => {
    const other = new Uint8Array(linuxBytes.length + 5);
    other.set(linuxBytes);
    other.set([0, 3, 1, 'x'.charCodeAt(0), 7], linuxBytes.length);
    await expect(restore({ module: other, host: host(), snapshot: compact(), pageSource: zeroPage })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /another build of the module/));
  });
});

const keptBytes = (compact: CompactSnapshot) => Number(new DataView(compact.head.buffer, compact.head.byteOffset, compact.head.length).getBigUint64(56, true));

describe.each(Object.entries(CUTS))('a compact snapshot taken %s', (_, until) => {
  const cutTest = test.extend('cut', ({ compactAt }) => compactAt(until));

  cutTest('keeps less than half of the memory in its head', ({ cut }) => {
    expect(keptBytes(cut.compact)).toBeLessThan(cut.whole / 2);
  });

  cutTest('is read by the session that took it, which has brought no page in yet', ({ cut }) => {
    const totals = cut.session.pageSourceTotals();
    expect(totals?.blocks).toBeGreaterThanOrEqual(1);
    expect(totals?.pagesBroughtIn).toBe(0);
  });

  cutTest('is the source of the session that took it, which goes on to the output of an undisturbed run', async ({ cut }) => {
    await expect(finish(cut.session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(cut.first.out)).toBe(EXPECTED);
  });

  cutTest('restored under a resident limit of 1 MiB goes on to the output of an undisturbed run', async ({ cut }) => {
    const resumed = await cut.restoreWith({ residentLimitBytes: MiB });
    using restored = resumed.restored;
    const { rest } = resumed;
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
    expect(text(rest.err)).toBe('');
  });

  cutTest('restored under a limit has the limit in its totals, and brings in pages while it runs, with less resident than the whole memory', async ({ cut }) => {
    const resumed = await cut.restoreWith({ residentLimitBytes: MiB });
    using restored = resumed.restored;
    expect(restored.pageSourceTotals()?.residentLimitBytes).toBe(MiB);
    await drive(restored);
    const after = restored.pageSourceTotals() as PageSourceTotals;
    restored.free();
    expect(after.pagesBroughtIn).toBeGreaterThan(0);
    expect(after.residentPeakBytes).toBeLessThan(cut.whole);
  });

  cutTest('restored, has no limit once setResidentLimit(0) is called', async ({ cut }) => {
    const resumed = await cut.restoreWith({ residentLimitBytes: MiB });
    using restored = resumed.restored;
    restored.setResidentLimit(0);
    expect(restored.pageSourceTotals()?.residentLimitBytes).toBe(0);
  });
});

// The first cut has most of the script after it, over many steps, and more than the limit resident: pages that still equal what is stored leave at the end of
// a step. The second ends within a step or two, and an eviction is only made between steps.
describe('a compact snapshot taken in the pipeline of the second line, restored under a limit of 1 MiB', () => {
  test('evicts pages that still equal what is stored, with more than the limit resident at most', async ({ compactAt }) => {
    const cut = await compactAt(SECOND_LINE);
    cut.session.free();
    const resumed = await cut.restoreWith({ residentLimitBytes: MiB });
    using restored = resumed.restored;
    await drive(restored);
    const after = restored.pageSourceTotals() as PageSourceTotals;
    restored.free();
    expect(after.residentPeakBytes).toBeGreaterThan(MiB);
    expect(after.pagesEvicted).toBeGreaterThan(0);
  });
});

describe('a whole snapshot of a session that has a page source', () => {
  test('restores with the same source', async ({ compactAt, loaded }) => {
    const cut = await compactAt(SECOND_LINE);
    const whole = cut.session.snapshot();
    cut.session.free();
    const rest = sinks(cut.first.out);
    using restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: whole, pageSource: cut.source });
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
  });
});

// A head that keeps the whole memory (no group, one block) is a snapshot of format 1 in the shape of compact-1: its restore needs nothing of the page source
// when the run is in the form it had, and must write the same memory and go on to the same output.
describe('a head that keeps the whole memory', () => {
  const wholeHeadTest = test.extend('wholeHead', async ({ loaded, snapshotElf: elf }) => {
    const first = sinks();
    const hosts = memoryHosts();
    const session = await start(guestOptions(loaded, elf, hosts(first.io)));
    stepUntil(session, first.out, SECOND_LINE);
    const whole = session.snapshot({ dropCodeCache: true }), kept: number[] = [];
    for (let at = 0; at < whole.memory.length; at += PAGE) if (whole.memory.subarray(at, at + PAGE).some((b) => b !== 0)) kept.push(at / PAGE);
    const head = new Uint8Array(96 + 4 + 4 * kept.length + PAGE * kept.length);
    const v = new DataView(head.buffer);
    head.set(new TextEncoder().encode('compact-1'));
    head.set(Buffer.from(whole.fingerprint, 'hex'), 16);
    v.setBigUint64(48, BigInt(whole.handle), true);
    v.setBigUint64(56, BigInt(whole.memory.length), true);
    v.setBigUint64(64, BigInt(head.length), true);
    v.setUint32(80, 4, true); v.setUint32(84, 1, true); v.setUint32(88, kept.length, true);
    v.setUint32(96, 4096, true);
    kept.forEach((page, i) => { v.setUint32(100 + 4 * i, page, true); head.set(whole.memory.subarray(page * PAGE, (page + 1) * PAGE), 100 + 4 * kept.length + i * PAGE); });
    session.free();
    const cut = { first, hosts };
    return { head, cut };
  });

  wholeHeadTest('restores to the same output, and the page source is never asked', async ({ wholeHead: { cut, head }, loaded }) => {
    const calls: number[][] = [];
    const rest = sinks(cut.first.out);
    using restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: { format: 'compact-1', head }, pageSource: (...a) => { calls.push(a); return new Uint8Array(a[2] * PAGE); } });
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
    expect(calls).toEqual([]);
  });

  wholeHeadTest('with a handle of 0, the restore of a run that is not there, is refused by name before anything runs', async ({ wholeHead: { head, cut }, loaded }) => {
    head.set(new Uint8Array(8), 48);
    await expect(restore({ ...loaded, host: cut.hosts(sinks().io), snapshot: { format: 'compact-1', head }, pageSource: zeroPage })).rejects.toThrow(refusal('ERR_ARMUSER_FORMAT', /handle is no address/));
  });
});

// Swap: a store in memory, one keyed space over the pages of a compact snapshot, that the pages written out overwrite.
function swapStore(compact: CompactSnapshot, written: Map<string, Uint8Array>) {
  const fromGroups = compactPageSource(compact, { inflate });
  const key = (block: number, page: number) => `${block}:${page}`;
  return {
    pageSource: (block: number, page: number, count: number) => {
      if (!written.has(key(block, page))) return fromGroups(block, page, count);
      const out = new Uint8Array(count * PAGE);
      for (let i = 0; i < count; i++) {
        const bytes = written.get(key(block, page + i));
        if (!bytes) throw new Error(`page ${page + i} of block ${block} was asked for in a run of written pages and was never written`);
        out.set(bytes, i * PAGE);
      }
      return out;
    },
    swapOut: (block: number, page: number, count: number, bytes: Uint8Array) => {
      for (let i = 0; i < count; i++) written.set(key(block, page + i), bytes.slice(i * PAGE, (i + 1) * PAGE));
      return true;
    },
  };
}

// The program `store` stores to 3 MiB after the snapshot: more than the limit of 1 MiB, all of it.
describe('a restore that stores to more than its resident limit, with swap', () => {
  const swapRunTest = test.extend('swapRun', async ({ compactAt, loaded }, { onCleanup }) => {
    const cut = await compactAt('start\n', 'store');
    const written: Map<string, Uint8Array> = new Map();
    const swap = swapStore(cut.compact, written);
    const rest = sinks(cut.first.out);
    const restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: { format: cut.compact.format, head: cut.compact.head }, ...swap, residentLimitBytes: MiB });
    onCleanup(() => restored.free());
    return { cut, written, restored, rest };
  });

  // Steps by hand until pages are written out, noting the most that was resident at the end of a step.
  function stepUntilSwapped(session: Session) {
    let mostResident = 0, swapped: PageSourceTotals | null = null;
    for (let steps = 0; steps < 100000 && swapped === null; steps++) {
      if (session.step(20000).kind !== 'yield') break;
      const totals = session.pageSourceTotals() as PageSourceTotals;
      mostResident = Math.max(mostResident, totals.residentBytes);
      if (totals.swapBytes > 0) swapped = totals;
    }
    return { mostResident, swapped };
  }

  swapRunTest('writes pages out before the run ends, and keeps the resident bytes at the limit at the end of each step', ({ swapRun: { restored } }) => {
    const { mostResident, swapped } = stepUntilSwapped(restored);
    expect(swapped).not.toBeNull();
    expect(mostResident).toBeLessThanOrEqual(MiB);
  });

  swapRunTest('ends as an undisturbed run, with no failed swap and no eviction above the limit', async ({ swapRun: { restored, rest } }) => {
    await expect(drive(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    const after = restored.pageSourceTotals() as PageSourceTotals;
    expect(after).toMatchObject({ swapOutFailures: 0, evictionsAboveLimit: 0 });
    expect(after.pagesSwappedOut).toBeGreaterThan(0);
    expect(after.residentBytes).toBeLessThanOrEqual(MiB);
    expect(text(rest.out)).toBe(STORED);
  });

  swapRunTest('is the same as the output of the session that took the snapshot and ran on without a limit', async ({ swapRun: { cut } }) => {
    await expect(finish(cut.session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(cut.first.out)).toBe(STORED);
  });

  swapRunTest('has a whole snapshot that restores, with a copy of the store, to the same output', async ({ swapRun: { restored, rest, cut, written }, loaded }) => {
    expect(stepUntilSwapped(restored).swapped).not.toBeNull();
    const whole = restored.snapshot();
    const third = sinks(rest.out);
    using again = await restore({ ...loaded, host: cut.hosts(third.io), snapshot: whole, ...swapStore(cut.compact, new Map(written)) });
    await expect(finish(again)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(third.out)).toBe(STORED);
  });
});

// Contents that are not at hand (linux.h, "Fetch"; host.h, "Fetch first"): the run goes on after drive fetched, or stops in drive by the name of what it
// cannot fetch; the rounds of drive and the files of the memory host are tested in later_files.test.ts and drive_rounds.test.ts.
describe('a run whose contents are not at hand', () => {
  test('is told FETCH_FIRST by the number -65536', () => {
    expect(FETCH_FIRST).toBe(-65536);
  });

  describe('restored from a compact snapshot', () => {
    const cutTest = test
      .extend('cut', async ({ compactAt }) => {
        const cut = await compactAt(SECOND_LINE);
        cut.session.free();
        return cut;
      })
      .extend('snapshot', ({ cut }) => () => ({ format: cut.compact.format, head: cut.compact.head }));

    cutTest('with fetchPages alone has drive bring the pages the layer asks for, and goes on to the same output', async ({ cut, loaded, snapshot }) => {
      const ranges: number[][] = [], rest = sinks(cut.first.out);
      using fetching = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: snapshot(), fetchPages: async (block, page, count) => { ranges.push([block, page, count]); return (cut.source(block, page, count) as Uint8Array).slice(); } });
      expect(fetching.fetchRequests()).toEqual([]);
      await expect(finish(fetching)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(text(rest.out)).toBe(EXPECTED);
      expect(ranges.length).toBeGreaterThan(0);
      expect(ranges.every(([, , count]) => count >= 1 && count <= 16)).toBe(true);
    });

    cutTest('with fetchPages alone has no swapOut, because a fork could not read written pages back through it', async ({ loaded, cut, snapshot }) => {
      using fetching = await restore({ ...loaded, host: cut.hosts(sinks().io), snapshot: snapshot(), fetchPages: async () => zeroPage() });
      expect(() => fetching.setSwapOut(() => true)).toThrow(/swapOut needs pageSource/);
    });

    cutTest('with a page source that answers FETCH_FIRST stops by the name of the answer, when no fetchPages was given', async ({ cut, loaded, snapshot }) => {
      const rest = sinks(cut.first.out);
      using restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: snapshot(), pageSource: () => FETCH_FIRST });
      const stopped = await finish(restored);
      expect(stopped).toMatchObject({ kind: 'stop', reason: 'host', message: expect.stringMatching(/^the run needs \d+ pages from page \d+ of block \d+ and the session was restored without fetchPages/) });
      expect(text(rest.out)).toBe(text(cut.first.out));
    });
  });

  test('with a host read that answers FETCH_FIRST stops by name, because the host has no supplyFile: the guest is not told an errno the host did not give', async ({ loaded, snapshotElf: elf }) => {
    const io = sinks();
    const inner = memoryHosts()(io.io);
    const host = Object.assign(Object.create(inner), { read: (fd: number, buf: Uint8Array) => (fd > 2 ? FETCH_FIRST : inner.read(fd, buf)) });
    using session = await start(guestOptions(loaded, elf, host));
    const run = await finish(session);
    expect(run).toMatchObject({ kind: 'stop', reason: 'host', message: expect.stringMatching(/^the run needs \d+ bytes at \d+ of .* and the host has no supplyFile/) });
    expect(text(io.out)).toBe('start\n');
  });
});

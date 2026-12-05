// The run of a compact snapshot (include/armuser/linux.h, "Compact snapshot and the page source", "Swap" and "Fetch"): a session started with the reserve takes
// one, goes on from it, and a restore of it begins with the kept memory alone and gets a page when the run first touches it, under a resident limit, with
// swap, or by fetchPages. The guest is guests/snapshot.c on the memory host; what the other host adds is tested with the whole snapshot (snapshot_restore.test.ts).
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { FETCH_FIRST, drive, restore, start, type CompactSnapshot, type PageSourceTotals, type Session, type SwapOut } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource } from '@armuser/linux/snapshot';
import { CUTS, EXPECTED, MiB, PAGE, RESERVE, TINY_OUTCOME, buildGuest, compactOptions, finish, guestOptions, loadShipped, memoryHosts, moduleBytes, sinks, stepUntil, text, tinyRun, type Loaded } from './snapshot_run.ts';

const { inflate } = compactOptions;
const refusal = (code: string, message: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(message) });
const zeroPage = () => new Uint8Array(PAGE);
const SECOND_LINE = Object.values(CUTS)[0];
// What the program `store` writes: its start, the sum of a byte in each of 768 pages (1 to 100, seven times and then 1 to 68), and its end.
const STORED = 'start\nsum 37696\nend\n';

let loaded: Loaded;
let elf: Buffer;
beforeAll(async () => {
  loaded = await loadShipped();
  elf = buildGuest();
});

describe('compactSnapshot', () => {
  let session: Session;
  afterEach(() => session.free());

  describe('of a session started with the reserve', () => {
    beforeEach(async () => { session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE })); });

    test('refuses a group of 3 pages with a RangeError', () => {
      expect(() => session.compactSnapshot({ groupPages: 3 as 4 })).toThrow(RangeError);
    });

    test('refuses a deflate without inflate', () => {
      expect(() => session.compactSnapshot({ deflate: (b) => b })).toThrow(/deflate needs inflate/);
    });

    test('refuses a second compact snapshot with ERR_ARMUSER_STATE, because the session has its page source', () => {
      session.compactSnapshot();
      expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_STATE', /has a page source already/));
    });

    test('has the page source that the snapshot makes: its totals are those of a run that has brought in no page', () => {
      expect(session.pageSourceTotals()).toBeNull();
      session.compactSnapshot();
      expect(session.pageSourceTotals()).toMatchObject({ pagesBroughtIn: 0, pagesEvicted: 0 });
    });
  });

  describe('of a session started without the reserve', () => {
    beforeEach(async () => { session = await start(tinyRun(loaded)); });

    test('is refused with ERR_ARMUSER_STATE, naming the entry', () => {
      expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_STATE', /armu_wasm_linux_set_page_source: bad argument \(ARMU_ERR_ARG\)/));
    });

    test('leaves the session without a page source, and running to its outcome', () => {
      expect(() => session.compactSnapshot()).toThrow();
      expect(session.pageSourceTotals()).toBeNull();
      expect(session.step()).toEqual(TINY_OUTCOME);
    });

    test('has no page source: setResidentLimit is refused with ERR_ARMUSER_STATE', () => {
      expect(() => session.setResidentLimit(8 << 20)).toThrow(refusal('ERR_ARMUSER_STATE', /armu_wasm_linux_set_resident_limit: not now \(ARMU_ERR_STATE\)/));
    });

    test('has no page source: setSwapOut says that swapOut needs pageSource', () => {
      expect(() => session.setSwapOut(() => true)).toThrow(/swapOut needs pageSource/);
    });

    test('takes a setSwapOut that is no function as a TypeError', () => {
      expect(() => session.setSwapOut(null as unknown as SwapOut)).toThrow(TypeError);
    });

    test.each([
      ['4096 MiB, more than a run can hold', 4096 * 2 ** 20],
      ['1.5 MiB, no whole number of MiB', 1.5 * 2 ** 20],
      ['4096 bytes, no whole number of MiB', 4096],
    ])('takes a resident limit of %s as a RangeError', (_, bytes) => {
      expect(() => session.setResidentLimit(bytes)).toThrow(RangeError);
    });
  });
});

test('the format of a compact snapshot is named by COMPACT_FORMAT of @armuser/linux/snapshot', () => {
  expect(COMPACT_FORMAT).toBe('compact-1');
});

describe('start', () => {
  test('refuses a negative reserve with a RangeError', async () => {
    await expect(start(tinyRun(loaded, { compactReserveBytes: -1 }))).rejects.toThrow(RangeError);
  });
});

// The options of restore that are refused before the module grows, on the head of a compact snapshot of the build.
describe('restore of a compact snapshot', () => {
  let head: Uint8Array;
  beforeAll(async () => {
    const session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE }));
    head = session.compactSnapshot().head;
    session.free();
  });
  const compact = () => ({ format: 'compact-1' as const, head });
  const host = () => memoryHosts()();

  test('without the pageSource option is refused, naming the option', async () => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact() })).rejects.toThrow(/restored with the pageSource option/);
  });

  test('with a resident limit of 4096 MiB is a RangeError', async () => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), pageSource: zeroPage, residentLimitBytes: 4096 * 2 ** 20 })).rejects.toThrow(RangeError);
  });

  test('with a pageSource that is no function is a TypeError', async () => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), pageSource: 'not a function' as unknown as () => Uint8Array })).rejects.toThrow(TypeError);
  });

  test('with a fetchPages that is no function is a TypeError', async () => {
    await expect(restore({ ...loaded, host: host(), snapshot: compact(), fetchPages: 1 as unknown as () => Promise<Uint8Array> })).rejects.toThrow(TypeError);
  });

  test('into another build of the module is refused with ERR_ARMUSER_FINGERPRINT before the module grows', async () => {
    const other = new Uint8Array(moduleBytes().length + 5);
    other.set(moduleBytes());
    other.set([0, 3, 1, 'x'.charCodeAt(0), 7], moduleBytes().length);
    await expect(restore({ module: other, host: host(), snapshot: compact(), pageSource: zeroPage })).rejects.toThrow(refusal('ERR_ARMUSER_FINGERPRINT', /another build of the module/));
  });
});

// A run cut where the guest has written part of its output, with the session that took the compact snapshot and what the first run wrote.
async function compactAt(until: string, program = 'lines') {
  const first = sinks();
  const hosts = memoryHosts();
  const session = await start(guestOptions(loaded, elf, hosts(first.io), program, { compactReserveBytes: RESERVE }));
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
}
const keptBytes = (compact: CompactSnapshot) => Number(new DataView(compact.head.buffer, compact.head.byteOffset, compact.head.length).getBigUint64(56, true));

describe.each(Object.entries(CUTS))('a compact snapshot taken %s', (_, until) => {
  let cut: Awaited<ReturnType<typeof compactAt>>;
  beforeEach(async () => { cut = await compactAt(until); });
  afterEach(() => cut.session.free());

  test('keeps less than half of the memory in its head', () => {
    expect(keptBytes(cut.compact)).toBeLessThan(cut.whole / 2);
  });

  test('is read by the session that took it, which has brought no page in yet', () => {
    const totals = cut.session.pageSourceTotals();
    expect(totals?.blocks).toBeGreaterThanOrEqual(1);
    expect(totals?.pagesBroughtIn).toBe(0);
  });

  test('is the source of the session that took it, which goes on to the output of an undisturbed run', async () => {
    await expect(finish(cut.session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(cut.first.out)).toBe(EXPECTED);
  });

  test('restored under a resident limit of 1 MiB goes on to the output of an undisturbed run', async () => {
    const { restored, rest } = await cut.restoreWith({ residentLimitBytes: MiB });
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
    expect(text(rest.err)).toBe('');
  });

  test('restored under a limit has the limit in its totals, and brings in pages while it runs, with less resident than the whole memory', async () => {
    const { restored } = await cut.restoreWith({ residentLimitBytes: MiB });
    expect(restored.pageSourceTotals()?.residentLimitBytes).toBe(MiB);
    await drive(restored);
    const after = restored.pageSourceTotals() as PageSourceTotals;
    restored.free();
    expect(after.pagesBroughtIn).toBeGreaterThan(0);
    expect(after.residentPeakBytes).toBeLessThan(cut.whole);
  });

  test('restored, has no limit once setResidentLimit(0) is called', async () => {
    const { restored } = await cut.restoreWith({ residentLimitBytes: MiB });
    restored.setResidentLimit(0);
    expect(restored.pageSourceTotals()?.residentLimitBytes).toBe(0);
    restored.free();
  });
});

// The first cut has most of the script after it, over many steps, and more than the limit resident: pages that still equal what is stored leave at the end of
// a step. The second ends within a step or two, and an eviction is only made between steps.
describe('a compact snapshot taken in the pipeline of the second line, restored under a limit of 1 MiB', () => {
  test('evicts pages that still equal what is stored, with more than the limit resident at most', async () => {
    const cut = await compactAt(SECOND_LINE);
    cut.session.free();
    const { restored } = await cut.restoreWith({ residentLimitBytes: MiB });
    await drive(restored);
    const after = restored.pageSourceTotals() as PageSourceTotals;
    restored.free();
    expect(after.residentPeakBytes).toBeGreaterThan(MiB);
    expect(after.pagesEvicted).toBeGreaterThan(0);
  });
});

describe('a whole snapshot of a session that has a page source', () => {
  test('restores with the same source', async () => {
    const cut = await compactAt(SECOND_LINE);
    const whole = cut.session.snapshot();
    cut.session.free();
    const rest = sinks(cut.first.out);
    const restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: whole, pageSource: cut.source });
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
  });
});

// A head that keeps the whole memory (no group, one block) is a snapshot of format 1 in the shape of compact-1: its restore needs nothing of the page source
// when the run is in the form it had, and must write the same memory and go on to the same output.
describe('a head that keeps the whole memory', () => {
  let head: Uint8Array;
  let cut: { first: ReturnType<typeof sinks>; hosts: ReturnType<typeof memoryHosts> };
  beforeEach(async () => {
    const first = sinks();
    const hosts = memoryHosts();
    const session = await start(guestOptions(loaded, elf, hosts(first.io)));
    stepUntil(session, first.out, SECOND_LINE);
    const whole = session.snapshot({ dropCodeCache: true }), kept: number[] = [];
    for (let at = 0; at < whole.memory.length; at += PAGE) if (whole.memory.subarray(at, at + PAGE).some((b) => b !== 0)) kept.push(at / PAGE);
    head = new Uint8Array(96 + 4 + 4 * kept.length + PAGE * kept.length);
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
    cut = { first, hosts };
  });

  test('restores to the same output, and the page source is never asked', async () => {
    const calls: number[][] = [];
    const rest = sinks(cut.first.out);
    const restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: { format: 'compact-1', head }, pageSource: (...a) => { calls.push(a); return new Uint8Array(a[2] * PAGE); } });
    await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(rest.out)).toBe(EXPECTED);
    expect(calls).toEqual([]);
  });

  test('with a handle of 0, the restore of a run that is not there, is refused by name before anything runs', async () => {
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
  let cut: Awaited<ReturnType<typeof compactAt>>;
  let written: Map<string, Uint8Array>;
  let restored: Session;
  let rest: ReturnType<typeof sinks>;
  beforeEach(async () => {
    cut = await compactAt('start\n', 'store');
    written = new Map();
    const swap = swapStore(cut.compact, written);
    rest = sinks(cut.first.out);
    restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: { format: cut.compact.format, head: cut.compact.head }, ...swap, residentLimitBytes: MiB });
  });
  afterEach(() => { restored.free(); cut.session.free(); });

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

  test('writes pages out before the run ends, and keeps the resident bytes at the limit at the end of each step', () => {
    const { mostResident, swapped } = stepUntilSwapped(restored);
    expect(swapped).not.toBeNull();
    expect(mostResident).toBeLessThanOrEqual(MiB);
  });

  test('ends as an undisturbed run, with no failed swap and no eviction above the limit', async () => {
    await expect(drive(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
    const after = restored.pageSourceTotals() as PageSourceTotals;
    expect(after).toMatchObject({ swapOutFailures: 0, evictionsAboveLimit: 0 });
    expect(after.pagesSwappedOut).toBeGreaterThan(0);
    expect(after.residentBytes).toBeLessThanOrEqual(MiB);
    expect(text(rest.out)).toBe(STORED);
  });

  test('is the same as the output of the session that took the snapshot and ran on without a limit', async () => {
    await expect(finish(cut.session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(cut.first.out)).toBe(STORED);
  });

  test('has a whole snapshot that restores, with a copy of the store, to the same output', async () => {
    expect(stepUntilSwapped(restored).swapped).not.toBeNull();
    const whole = restored.snapshot();
    const third = sinks(rest.out);
    const again = await restore({ ...loaded, host: cut.hosts(third.io), snapshot: whole, ...swapStore(cut.compact, new Map(written)) });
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
    let cut: Awaited<ReturnType<typeof compactAt>>;
    beforeEach(async () => {
      cut = await compactAt(SECOND_LINE);
      cut.session.free();
    });
    const snapshot = () => ({ format: cut.compact.format, head: cut.compact.head });

    test('with fetchPages alone has drive bring the pages the layer asks for, and goes on to the same output', async () => {
      const ranges: number[][] = [], rest = sinks(cut.first.out);
      const fetching = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: snapshot(), fetchPages: async (block, page, count) => { ranges.push([block, page, count]); return (cut.source(block, page, count) as Uint8Array).slice(); } });
      expect(fetching.fetchRequests()).toEqual([]);
      await expect(finish(fetching)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(text(rest.out)).toBe(EXPECTED);
      expect(ranges.length).toBeGreaterThan(0);
      expect(ranges.every(([, , count]) => count >= 1 && count <= 16)).toBe(true);
    });

    test('with fetchPages alone has no swapOut, because a fork could not read written pages back through it', async () => {
      const fetching = await restore({ ...loaded, host: cut.hosts(sinks().io), snapshot: snapshot(), fetchPages: async () => zeroPage() });
      expect(() => fetching.setSwapOut(() => true)).toThrow(/swapOut needs pageSource/);
      fetching.free();
    });

    test('with a page source that answers FETCH_FIRST stops by the name of the answer, when no fetchPages was given', async () => {
      const rest = sinks(cut.first.out);
      const restored = await restore({ ...loaded, host: cut.hosts(rest.io), snapshot: snapshot(), pageSource: () => FETCH_FIRST });
      const stopped = await finish(restored);
      expect(stopped).toMatchObject({ kind: 'stop', reason: 'host', message: expect.stringMatching(/^the run needs \d+ pages from page \d+ of block \d+ and the session was restored without fetchPages/) });
      expect(text(rest.out)).toBe(text(cut.first.out));
    });
  });

  test('with a host read that answers FETCH_FIRST stops by name, because the host has no supplyFile: the guest is not told an errno the host did not give', async () => {
    const io = sinks();
    const inner = memoryHosts()(io.io);
    const host = Object.assign(Object.create(inner), { read: (fd: number, buf: Uint8Array) => (fd > 2 ? FETCH_FIRST : inner.read(fd, buf)) });
    const run = await finish(await start(guestOptions(loaded, elf, host)));
    expect(run).toMatchObject({ kind: 'stop', reason: 'host', message: expect.stringMatching(/^the run needs \d+ bytes at \d+ of .* and the host has no supplyFile/) });
    expect(text(io.out)).toBe('start\n');
  });
});

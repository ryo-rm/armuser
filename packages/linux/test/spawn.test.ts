import { afterEach, describe, expect, vi } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { MemoryFs, spawn, type SpawnOptions } from '@armuser/linux/host-memory';
import { B_SELF, SVC, floodElf, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import {
  BLOCK, SIZE, adr, exitsOnSigterm, ignoresSigterm, parks, writesThenComputes, SUB_X1_SP_4096, alternates, b, cat, cbz, collect, counted, counting, failing, turn, killsItself, readsData, rootWith, text, writesEnv, writesMuch, writesName, writesOnce,
} from './spawn_guests.ts';

describe('spawn', () => {
  afterEach(() => { vi.restoreAllMocks(); });
  const t = test.extend('base', ({ module }) => ({ module }));
  const start = (base: { module: SpawnOptions['module'] }, elf: Uint8Array, options: Partial<SpawnOptions> = {}) => spawn({ ...base, fs: rootWith(elf), argv: ['/bin/prog'], ...options });

  const watchPipe = () => {
    const room = vi.spyOn(WritableStreamDefaultWriter.prototype, 'desiredSize', 'get');
    return async () => {
      while (!room.mock.results.some(r => r.type === 'return' && r.value !== null && r.value <= 0)) await turn();
    };
  };

  t('returns at once an object whose streams are web streams and whose outcome is a promise', ({ base }) => {
    const child = start(base, cat());
    expect([child.stdout instanceof ReadableStream, child.stderr instanceof ReadableStream, child.outcome instanceof Promise]).toEqual([true, true, true]);
    void child.stdout.cancel();
  });

  t('gives a standard input of bytes to the command and its standard output as a stream', async ({ base }) => {
    const child = start(base, cat(), { stdin: new TextEncoder().encode('hello\n') });
    expect([text(await collect(child.stdout)), await child.outcome]).toEqual(['hello\n', { kind: 'exit', code: 0 }]);
  });

  t('gives a standard input that is a stream, chunk by chunk, to its end', async ({ base }) => {
    const parts = ['one ', 'two ', 'three'];
    const stdin = new ReadableStream<Uint8Array>({ pull(c) { const part = parts.shift(); if (part === undefined) c.close(); else c.enqueue(new TextEncoder().encode(part)); } }, { highWaterMark: 0 });
    const child = start(base, cat(), { stdin });
    expect(text(await collect(child.stdout))).toBe('one two three');
  });

  t('streams the standard error apart from the standard output', async ({ base }) => {
    const child = start(base, failing(), { stderr: 'pipe' });
    expect([text(await collect(child.stdout)), text(await collect(child.stderr)), await child.outcome]).toEqual(['', 'oops\n', { kind: 'exit', code: 3 }]);
  });

  t('delivers the output of a large write whole, written in pieces as the pipe takes it', async ({ base }) => {
    const child = start(base, writesMuch());
    const bytes = await collect(child.stdout);
    expect([bytes.length, text(bytes) === 'x'.repeat(SIZE)]).toEqual([SIZE, true]);
  });

  t('takes a single write of 100000 bytes whole, as a blocking write to a pipe does: a guest that does not loop loses nothing', async ({ base }) => {
    // n = write(1, text, 100000); exit_group(n): the status is the low byte of what the write returned, 100000 & 255
    const writesOnce = tinyElf([adr(1, 32), movz(0, 1), movz(2, 100000 & 0xffff), movk(2, 100000 >> 16, 1), movz(8, 64), SVC, movz(8, 94), SVC], 'x'.repeat(100000));
    const child = start(base, writesOnce);
    const bytes = await collect(child.stdout);
    expect([bytes.length, text(bytes) === 'x'.repeat(100000), await child.outcome]).toEqual([100000, true, { kind: 'exit', code: 100000 & 255 }]);
  });

  describe('a single write that is larger than the layer hands the host at once', () => {
    // n = write(1, area, SIZE) once, by a guest that does not loop; exit_group(n >> 20): the status is the number of MiB the write returned.
    for (const mib of [2, 16]) {
      t(`${mib} MiB are taken whole by a blocking write, as a blocking write to a pipe does, however slowly they are read`, async ({ base }) => {
        const child = start(base, writesOnce(mib << 20));
        const reader = child.stdout.getReader();
        let total = 0, reads = 0;
        for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) {
          total += chunk.value.length;
          if (++reads % 64 === 0) await turn();
        }
        expect([total, await child.outcome]).toEqual([mib << 20, { kind: 'exit', code: mib }]);
      });
    }

    t('a non-blocking write returns the count the pipe took, and then EAGAIN', async ({ base }) => {
      const size = 16 << 20;
      const child = start(base, writesOnce(size, true), { stderr: 'pipe' });
      const count = Number(Buffer.from(await collect(child.stderr)).readBigInt64LE());
      expect(count).toBeGreaterThan(0);
      expect(count).toBeLessThan(size);
      expect(await child.outcome).toEqual({ kind: 'exit', code: 11 });   // EAGAIN
      expect((await collect(child.stdout)).length).toBe(count);
    });
  });

  t('waits with its write, and then takes the whole of it, when the pipe is full: at most 65536 bytes and one write are held', async ({ base }) => {
    // write(1, text, 100000) twice, then exit_group(0); the second write finds the pipe full
    const twice = tinyElf([adr(1, 60), movz(0, 1), movz(2, 100000 & 0xffff), movk(2, 100000 >> 16, 1), movz(8, 64), SVC, adr(1, 36), movz(0, 1), movz(2, 100000 & 0xffff), movk(2, 100000 >> 16, 1), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC], 'y'.repeat(100000));
    const full = watchPipe();
    const child = start(base, twice);
    await full();
    const reader = child.stdout.getReader();
    let total = 0;
    for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) {
      expect(chunk.value.length).toBeLessThanOrEqual(65536);
      total += chunk.value.length;
    }
    expect([total, await child.outcome]).toEqual([200000, { kind: 'exit', code: 0 }]);
  });

  t('ends a command that nobody reads from when its output is small', async ({ base }) => {
    const child = start(base, cat(), { stdin: new TextEncoder().encode('small') });
    expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
    expect(text(await collect(child.stdout))).toBe('small');
  });

  describe('outcome', () => {
    t('is an exit with a status that is not zero, with the standard error kept', async ({ base }) => {
      const child = start(base, failing());
      expect(await child.outcome).toEqual({ kind: 'exit', code: 3 });
    });

    t('is a signal for a command that was killed', async ({ base }) => {
      expect(await start(base, killsItself()).outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL', signo: 9 });
    });

    t('is a yield when the budget ends the run', async ({ base }) => {
      expect(await start(base, tinyElf([B_SELF]), { budget: 100_000 }).outcome).toEqual({ kind: 'yield' });
    });

    t('is a stop, by name, for a system call that is not implemented', async ({ base }) => {
      // mremap(0x10000, 0, 4096, 0): an old size of 0, which the layer does not have.
      const unsupported = tinyElf([movz(0, 0), movk(0, 1, 1), movz(1, 0), movz(2, 4096), movz(3, 0), movz(8, 216), SVC]);
      expect(await start(base, unsupported).outcome).toMatchObject({ kind: 'stop', reason: 'unimplemented' });
    });

    t('is a yield when the budget ends a command that writes in many turns', async ({ base }) => {
      const child = start(base, alternates(), { stdin: counted(1_000_000).stream, budget: 3_000_000 });
      const output = collect(child.stdout);
      expect(await child.outcome).toEqual({ kind: 'yield' });
      expect((await output).length).toBeGreaterThan(0);
    });
  });

  describe('the program', () => {
    t('rejects the outcome and errors the streams for a path that is not in the root', async ({ base }) => {
      const child = spawn({ ...base, fs: new MemoryFs(), argv: ['/bin/none'] });
      await expect(child.outcome).rejects.toMatchObject({ code: 'ENOENT' });
      await expect(collect(child.stdout)).rejects.toMatchObject({ code: 'ENOENT' });
      await expect(collect(child.stderr)).rejects.toMatchObject({ code: 'ENOENT' });
    });

    t('rejects for a path that names a directory', async ({ base }) => {
      await expect(spawn({ ...base, fs: rootWith(cat()), argv: ['/bin'] }).outcome).rejects.toMatchObject({ code: 'ENOENT' });
    });

    t('rejects, as start does, for a file that is not an ELF file', async ({ base }) => {
      await expect(start(base, new Uint8Array(16)).outcome).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    });

    t('is named by its own path when argv[0] is another name', async ({ base }) => {
      const child = start(base, writesName(), { argv: ['some-name'], path: '/bin/prog' });
      expect(text(await collect(child.stdout))).toBe('some-name');
    });

    t('is argv[0] when no path is given', async ({ base }) => {
      expect(text(await collect(start(base, writesName(), { argv: ['/bin/prog'] }).stdout))).toBe('/bin/prog');
    });

    t('is read through fetchFile when the root declares it with its size', async ({ base }) => {
      const elf = cat(), fs = new MemoryFs();
      fs.add('/bin', 'dir');
      fs.add('/bin/prog', 'file', { later: elf.length });
      const asked: string[] = [];
      const child = spawn({ ...base, fs, fetchFile: async (path) => { asked.push(path); return elf; }, argv: ['/bin/prog'], stdin: new TextEncoder().encode('fetched') });
      expect([text(await collect(child.stdout)), asked]).toEqual(['fetched', ['/bin/prog']]);
    });

    t('is followed through a symbolic link of the root', async ({ base }) => {
      const fs = rootWith(cat());
      fs.add('/bin/link', 'link', { target: 'prog' });
      const child = spawn({ ...base, fs, argv: ['/bin/link'], stdin: new TextEncoder().encode('linked') });
      expect(text(await collect(child.stdout))).toBe('linked');
    });

    t('needs an absolute path: a relative argv[0] without a path is a TypeError', ({ base }) => {
      expect(() => spawn({ ...base, fs: rootWith(cat()), argv: ['prog'] })).toThrow(TypeError);
    });
  });

  describe('what the command is given', () => {
    t('the files of the root, their contents fetched when the guest reads them', async ({ base }) => {
      const fs = rootWith(readsData());
      fs.add('/data', 'file', { later: 4 });
      const child = spawn({ ...base, fs, fetchFile: async (path) => (path === '/data' ? new TextEncoder().encode('abcd') : new Uint8Array(0)), argv: ['/bin/prog'] });
      expect(text(await collect(child.stdout))).toBe('abcd');
    });

    t('the files of the root that have their bytes', async ({ base }) => {
      const fs = rootWith(readsData());
      fs.add('/data', 'file', { bytes: new TextEncoder().encode('here') });
      expect(text(await collect(spawn({ ...base, fs, argv: ['/bin/prog'] }).stdout))).toBe('here');
    });

    t('the environment strings', async ({ base }) => {
      expect(text(await collect(start(base, writesEnv(), { env: ['A=b'] }).stdout))).toBe('A=b');
    });

    t('the fingerprint of the module, which start checks', async ({ base }) => {
      await expect(start(base, cat(), { fingerprint: 'not a fingerprint' }).outcome).rejects.toBeInstanceOf(TypeError);
    });
  });

  describe('backpressure', () => {
    t('holds the guest back while its output is not read, and lets it go on as it is read', async ({ base }) => {
      const { input, stream } = counted(4096);
      const full = watchPipe();
      const child = start(base, alternates(), { stdin: stream });
      const reader = child.stdout.getReader();
      expect((await reader.read()).value?.length).toBeGreaterThan(0);
      await full();
      expect(input.pulls).toBeGreaterThan(0);
      const held = input.pulls * BLOCK;
      expect(held).toBeLessThan(400 * 1024);
      let seen = 0;
      for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) seen += chunk.value.length;
      expect([await child.outcome, seen > 15 * 1024 * 1024, input.pulls]).toEqual([{ kind: 'exit', code: 0 }, true, 4096]);
    });

    t('stays within a bound while a slow consumer reads, for the whole run', async ({ base }) => {
      const { input, stream } = counted(1024);
      const child = start(base, alternates(), { stdin: stream });
      const reader = child.stdout.getReader();
      let read = 0, worst = 0;
      for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) {
        read += chunk.value.length;
        if (read % (256 * 1024) < chunk.value.length) { await turn(); worst = Math.max(worst, input.pulls * BLOCK - read); }
      }
      expect(worst).toBeLessThan(400 * 1024);
      expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
    });

    t('holds the guest back for a standard error that nobody reads, and not for one that is ignored', async ({ base }) => {
      const loud = () => tinyElf([SUB_X1_SP_4096, movz(0, 2), movz(2, BLOCK), movz(8, 64), SVC, movz(0, 0), movz(2, 1), movz(8, 63), SVC, cbz(2), b(-9), movz(0, 0), movz(8, 94), SVC]);
      const held = counted(2000), ignored = counted(2000);
      const full = watchPipe();
      const a = start(base, loud(), { stdin: held.stream, stderr: 'pipe' });
      const c = start(base, loud(), { stdin: ignored.stream, stderr: 'ignore' });
      expect(await c.outcome).toEqual({ kind: 'exit', code: 0 });
      await full();
      expect(held.input.pulls).toBeGreaterThan(0);
      expect([held.input.pulls * BLOCK < 400 * 1024, ignored.input.pulls, text(await collect(c.stderr))]).toEqual([true, 2000, '']);
      await a.stderr.cancel();
      expect(await a.outcome).toMatchObject({ kind: 'signal', signal: 'SIGPIPE' });
    });
  });

  describe('cancelling and aborting', () => {
    const stopped = async (input: { pulls: number }) => {
      const before = input.pulls;
      await turn();
      return input.pulls === before;
    };

    t('cancelling the standard output closes the read end of a pipe: the next write is SIGPIPE, which ends the command and frees the guest', async ({ base }) => {
      const frees = counting();
      const { input, stream } = counted(1_000_000);
      const child = start(base, alternates(), { stdin: stream });
      const reader = child.stdout.getReader();
      await reader.read();
      await reader.cancel(new Error('enough'));
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGPIPE' });
      expect([await stopped(input), frees.count]).toEqual([true, 1]);
    });

    t('cancelling the standard error does not end a command that does not write to it, and an abort does', async ({ base }) => {
      const frees = counting();
      const controller = new AbortController();
      const child = start(base, alternates(), { stdin: counted(1_000_000).stream, stderr: 'pipe', signal: controller.signal });
      await child.stderr.cancel();
      const reader = child.stdout.getReader();
      for (let i = 0; i < 20; i++) await reader.read();
      controller.abort(new Error('enough'));
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
      expect(frees.count).toBe(1);
    });

    t('cancelling the standard error is SIGPIPE at the next write to it', async ({ base }) => {
      const loud = () => tinyElf([SUB_X1_SP_4096, movz(0, 2), movz(2, BLOCK), movz(8, 64), SVC, movz(0, 0), movz(2, 1), movz(8, 63), SVC, cbz(2), b(-9), movz(0, 0), movz(8, 94), SVC]);
      const frees = counting();
      const child = start(base, loud(), { stdin: counted(1_000_000).stream, stderr: 'pipe' });
      await child.stderr.cancel();
      expect([await child.outcome, frees.count]).toMatchObject([{ kind: 'signal', signal: 'SIGPIPE' }, 1]);
    });

    t('an abort sends SIGTERM: the outcome resolves with the signal and the streams close', async ({ base }) => {
      const { input, stream } = counted(1_000_000);
      const controller = new AbortController();
      const child = start(base, alternates(), { stdin: stream, signal: controller.signal });
      await child.stdout.getReader().read();
      controller.abort(new Error('too slow'));
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15 });
      expect(await collect(child.stderr)).toEqual(new Uint8Array());
      expect(await stopped(input)).toBe(true);
    });

    t('a signal that is aborted already starts nothing', async ({ base }) => {
      const { input, stream } = counted(10);
      const child = start(base, cat(), { stdin: stream, signal: AbortSignal.abort(new Error('before')) });
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15, pid: 0 });
      expect(input.pulls).toBe(0);
    });

    t('an abort ends a command that waits for a standard input that does not come', async ({ base }) => {
      const controller = new AbortController();
      const calls = counting();
      const child = start(base, cat(), { stdin: new ReadableStream<Uint8Array>(), signal: controller.signal });
      await calls.nextStep();
      controller.abort(new Error('waited enough'));
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
    });

    t('a standard input that fails is EIO to the guest, which here exits with it', async ({ base }) => {
      // n = read(0, buf, 4096); exit_group(n): -EIO is the status 251
      const readsOnce = tinyElf([SUB_X1_SP_4096, movz(0, 0), movz(2, 4096), movz(8, 63), SVC, movz(8, 94), SVC]);
      const stdin = new ReadableStream<Uint8Array>({ pull(c) { c.error(new Error('broken')); } }, { highWaterMark: 0 });
      expect(await start(base, readsOnce, { stdin }).outcome).toEqual({ kind: 'exit', code: 251 });
    });
  });
  describe('a command that computes on', () => {
    const SPIN_BUDGET = 4_000_000_000;
    const turning = () => {
      const seen = { turns: 0, stopped: false };
      const waiting: { at: number; resolve: () => void }[] = [];
      const turn = () => {
        seen.turns++;
        for (const w of waiting.filter((x) => x.at <= seen.turns)) { waiting.splice(waiting.indexOf(w), 1); w.resolve(); }
        if (!seen.stopped) setImmediate(turn);
      };
      setImmediate(turn);
      return { seen, reach: (turns: number) => new Promise<void>((resolve) => { if (seen.turns >= turns) resolve(); else waiting.push({ at: turns, resolve }); }), stop: () => { seen.stopped = true; } };
    };

    t('gives the event loop a turn while it computes, and is ended by an abort within a few turns of it', async ({ base }) => {
      const controller = new AbortController(), loop = turning();
      const child = start(base, tinyElf([B_SELF]), { signal: controller.signal, budget: SPIN_BUDGET });
      await loop.reach(50);
      const aborted = loop.seen.turns;
      controller.abort(new Error('enough'));
      const settled = await child.outcome;
      loop.stop();
      expect([settled, loop.seen.turns - aborted <= 5]).toEqual([expect.objectContaining({ kind: 'signal', signal: 'SIGTERM' }), true]);
    });

    t('gives the event loop turns while it reads an input that is always ready, which asks no turn of its own', async ({ base }) => {
      const { input, stream } = counted(64);
      vi.spyOn(performance, 'now').mockImplementation(() => input.pulls);
      const loop = turning();
      try {
        const child = start(base, cat(), { stdin: stream, stderr: 'ignore' });
        const output = collect(child.stdout);
        expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
        await output;
        expect(loop.seen.turns).toBeGreaterThanOrEqual(10);
      } finally {
        loop.stop();
      }
    });

    t('is not ended by the cancel of a stream, as a process that never writes again is not: an abort ends it within a few turns', async ({ base }) => {
      const loop = turning(), controller = new AbortController();
      const child = start(base, tinyElf([B_SELF]), { budget: SPIN_BUDGET, signal: controller.signal });
      let ended = false;
      void child.outcome.then(() => { ended = true; }, () => { ended = true; });
      await loop.reach(50);
      await child.stdout.cancel(new Error('enough'));
      await loop.reach(100);
      const stillRunning = !ended, aborted = loop.seen.turns;
      controller.abort(new Error('abort'));
      const settled = await child.outcome;
      loop.stop();
      expect([stillRunning, settled, loop.seen.turns - aborted <= 5]).toEqual([true, expect.objectContaining({ kind: 'signal', signal: 'SIGTERM' }), true]);
    });
  });

  describe('the output nobody reads', () => {
    t('stays within the bound whatever the guest writes: 1 MiB a call, and nobody reading', async ({ base }) => {
      const arrays = () => process.memoryUsage().arrayBuffers;
      const full = watchPipe(), calls = counting();
      const before = arrays();
      const quiet = start(base, cat(), { stdin: new ReadableStream<Uint8Array>() });
      await calls.nextStep();
      const baseline = arrays() - before;
      await quiet[Symbol.asyncDispose]();
      const flooding = arrays();
      const flood = start(base, floodElf());
      await full();
      const held = arrays() - flooding;
      await flood.stdout.cancel(new Error('enough'));
      await Promise.allSettled([flood.outcome, quiet.outcome]);
      expect(held - baseline).toBeLessThan(2 * 1024 * 1024);
    });

    t('is held back at 64 KiB for each stream, as a pipe: reading what is held lets the guest write more, in pieces', async ({ base }) => {
      const full = watchPipe();
      const child = start(base, floodElf());
      await full();
      const reader = child.stdout.getReader();
      const sizes: number[] = [];
      let total = 0;
      while (total < 4 * 1024 * 1024) {
        const { value } = await reader.read();
        sizes.push(value!.length);
        total += value!.length;
      }
      await reader.cancel(new Error('enough'));
      await child.outcome.catch(() => {});
      expect([Math.max(...sizes) <= 64 * 1024, total >= 4 * 1024 * 1024]).toEqual([true, true]);
    });
  });

  describe('cancelling one stream', () => {
    t('leaves what the other holds after the command has ended', async ({ base }) => {
      const child = start(base, failing(), { stderr: 'pipe' });
      await child.outcome;
      await child.stdout.cancel();
      expect(text(await collect(child.stderr))).toBe('oops\n');
    });

    t('leaves what the other holds when the command ended in the meantime', async ({ base }) => {
      const child = start(base, failing(), { stderr: 'pipe' });
      await child.outcome;
      await child.stderr.cancel();
      expect([text(await collect(child.stdout)), await child.outcome]).toEqual(['', { kind: 'exit', code: 3 }]);
    });
  });

  describe('the guest', () => {
    t('is freed when the command ends', async ({ base }) => {
      const frees = counting();
      await start(base, failing()).outcome;
      expect(frees).toMatchObject({ count: 1, instances: 1 });
    });

    t('is freed when a stream is cancelled, and when the signal aborts', async ({ base }) => {
      const frees = counting();
      const { stream } = counted(1_000_000), controller = new AbortController();
      const cancelled = start(base, alternates(), { stdin: stream });
      const reader = cancelled.stdout.getReader();
      await reader.read();
      await reader.cancel(new Error('enough'));
      await cancelled.outcome;
      const aborted = start(base, alternates(), { stdin: counted(1_000_000).stream, signal: controller.signal });
      await aborted.stdout.getReader().read();
      controller.abort(new Error('enough'));
      await aborted.outcome;
      expect(frees).toMatchObject({ count: 2, instances: 2 });
    });
  });

  describe('the standard error', () => {
    const MAX_LINE = 1024;
    const writesLongLine = (end = '') => tinyElf([movz(0, 2), adr(1, 28), movz(2, 3000 + end.length), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC], 'x'.repeat(3000) + end);
    const loud = () => tinyElf([SUB_X1_SP_4096, movz(0, 2), movz(2, BLOCK), movz(8, 64), SVC, movz(0, 0), movz(2, 1), movz(8, 63), SVC, cbz(2), b(-9), movz(0, 0), movz(8, 94), SVC]);

    t('goes to console.error, line by line, by default, and the stream of it is empty', async ({ base }) => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      const child = start(base, failing());
      expect([await child.outcome, text(await collect(child.stderr)), log.mock.calls]).toEqual([{ kind: 'exit', code: 3 }, '', [['oops']]]);
    });

    t('never stalls the command, however much it writes and nobody reads', async ({ base }) => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      const { input, stream } = counted(2000);
      const child = start(base, loud(), { stdin: stream });
      expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
      expect([input.pulls, log.mock.calls.length > 0]).toEqual([2000, true]);
    });

    t('is cut into lines of at most 1024 characters, and what is left at the end of the run is written then', async ({ base }) => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      await start(base, writesLongLine()).outcome;
      expect(log.mock.calls.map(([line]) => (line as string).length)).toEqual([MAX_LINE, MAX_LINE, 3000 - 2 * MAX_LINE]);
    });

    t('cuts a line that a newline ended as well', async ({ base }) => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      await start(base, writesLongLine('\n')).outcome;
      expect(log.mock.calls.map(([line]) => (line as string).length)).toEqual([MAX_LINE, MAX_LINE, 3000 - 2 * MAX_LINE]);
    });

    t("is dropped with 'ignore', and given as a stream with 'pipe'", async ({ base }) => {
      const log = vi.spyOn(console, 'error').mockImplementation(() => {});
      const ignored = start(base, failing(), { stderr: 'ignore' }), piped = start(base, failing(), { stderr: 'pipe' });
      expect([await ignored.outcome, text(await collect(ignored.stderr)), text(await collect(piped.stderr)), log.mock.calls]).toEqual([{ kind: 'exit', code: 3 }, '', 'oops\n', []]);
    });
  });

  describe('waiting', () => {
    const stepsDuring = async (calls: ReturnType<typeof counting>) => {
      await calls.nextStep();
      await turn();
      const before = calls.steps;
      await turn();
      return [before > 0, calls.steps - before];
    };

    t('a command that reads a standard input with nothing in it is not stepped, and goes on when a chunk comes', async ({ base }) => {
      const calls = counting();
      let feed!: ReadableStreamDefaultController<Uint8Array>;
      const stdin = new ReadableStream<Uint8Array>({ start(c) { feed = c; } });
      const child = start(base, cat(), { stdin });
      expect(await stepsDuring(calls)).toEqual([true, 0]);
      feed.enqueue(new TextEncoder().encode('late'));
      feed.close();
      expect([text(await collect(child.stdout)), await child.outcome]).toEqual(['late', { kind: 'exit', code: 0 }]);
    });

    t('a command that writes to a full pipe is not stepped, and goes on when the pipe is read', async ({ base }) => {
      const calls = counting();
      const child = start(base, writesMuch());
      expect(await stepsDuring(calls)).toEqual([true, 0]);
      expect((await collect(child.stdout)).length).toBe(SIZE);
    });

    t('two commands, the first reading and the second writing to a full pipe, are not stepped', async ({ base }) => {
      const calls = counting();
      const reader = start(base, cat(), { stdin: new ReadableStream<Uint8Array>() });
      const writer = start(base, writesMuch());
      expect(await stepsDuring(calls)).toEqual([true, 0]);
      await reader[Symbol.asyncDispose]();
      await writer[Symbol.asyncDispose]();
      await Promise.allSettled([reader.outcome, writer.outcome]);
    });
  });

  describe('disposal', () => {
    const spinning = (base: { module: SpawnOptions['module'] }) => start(base, tinyElf([B_SELF]), { budget: 4_000_000_000 });

    t('ends a command that is running, frees the guest, and resolves when that is done', async ({ base }) => {
      const calls = counting();
      const child = spinning(base);
      await calls.nextStep();
      await child[Symbol.asyncDispose]();
      expect(calls).toMatchObject({ count: 1, instances: 1 });
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL', signo: 9 });
    });

    t('is what `await using` runs at the end of its scope', async ({ base }) => {
      const calls = counting();
      let outcome: Promise<unknown>;
      {
        await using child = spinning(base);
        outcome = child.outcome;
        await calls.nextStep();
      }
      expect(calls).toMatchObject({ count: 1, instances: 1 });
      expect(await outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('runs when the scope is left by an exception, which goes on', async ({ base }) => {
      const calls = counting();
      let outcome!: Promise<unknown>;
      const leave = async () => {
        await using child = spinning(base);
        outcome = child.outcome;
        await calls.nextStep();
        throw new Error('left');
      };
      await expect(leave()).rejects.toThrow('left');
      expect(calls).toMatchObject({ count: 1, instances: 1 });
      expect(await outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('is safe twice, and after a normal end, which it leaves as it was', async ({ base }) => {
      const calls = counting();
      const child = start(base, failing(), { stderr: 'ignore' });
      expect(await child.outcome).toEqual({ kind: 'exit', code: 3 });
      await child[Symbol.asyncDispose]();
      await child[Symbol.asyncDispose]();
      expect([calls.count, await child.outcome]).toEqual([1, { kind: 'exit', code: 3 }]);
      const running = spinning(base);
      await calls.nextStep();
      await Promise.all([running[Symbol.asyncDispose](), running[Symbol.asyncDispose]()]);
      await running[Symbol.asyncDispose]();
      expect(calls.count).toBe(2);
    });
  });

  describe('kill', () => {
    const ready = async (child: ReturnType<typeof start>) => {
      const reader = child.stdout.getReader();
      expect(text((await reader.read()).value ?? new Uint8Array())).toBe('p');
      reader.releaseLock();
    };

    t('ends a command that waits for a signal and nothing else, with SIGTERM by default, as a command in pause() is ended, not named a deadlock', async ({ base }) => {
      const child = start(base, parks());
      await ready(child);
      expect(child.kill()).toBe(true);
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15, pid: 100 });
    });

    t('sends the signal by name or by number', async ({ base }) => {
      const named = start(base, parks()), numbered = start(base, parks());
      await Promise.all([ready(named), ready(numbered)]);
      named.kill('SIGKILL');
      numbered.kill(1);
      expect([await named.outcome, await numbered.outcome]).toMatchObject([{ signal: 'SIGKILL', signo: 9 }, { signal: 'SIGHUP', signo: 1 }]);
    });

    t('leaves a command that ignores the signal running, and SIGKILL ends it', async ({ base }) => {
      const child = start(base, ignoresSigterm());
      await ready(child);
      expect(child.kill('SIGTERM')).toBe(true);
      child.kill('SIGKILL');
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('lets a handler choose: the command exits', async ({ base }) => {
      const child = start(base, exitsOnSigterm());
      await ready(child);
      child.kill();
      expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
    });

    t('answers false once the command has ended, and from the free of its guest, before the outcome settles', async ({ base }) => {
      const calls = counting();
      const child = start(base, failing(), { stderr: 'ignore' });
      const during: boolean[] = [];
      calls.onFree = () => { during.push(child.kill()); };
      await child.outcome;
      expect([during, child.kill(), child.kill(0)]).toEqual([[false], false, false]);
    });

    t('with 0 only tells that the command can be signalled', async ({ base }) => {
      const child = start(base, parks());
      await ready(child);
      expect(child.kill(0)).toBe(true);
      child.kill('SIGKILL');
      expect(await child.outcome).toMatchObject({ signal: 'SIGKILL' });
    });

    t('refuses what is not a signal, and the signals that stop a process', async ({ base }) => {
      const child = start(base, parks());
      expect(() => child.kill(65)).toThrow(RangeError);
      expect(() => child.kill(1.5)).toThrow(RangeError);
      expect(() => child.kill('NOPE')).toThrow(TypeError);
      expect(() => child.kill({} as never)).toThrow(TypeError);
      expect(() => child.kill('SIGSTOP')).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNIMPL' }));
      await ready(child);
      expect(() => child.kill('SIGSTOP')).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNIMPL' }));
      expect(() => child.kill('SIGTSTP')).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNIMPL' }));
      child.kill('SIGKILL');
      await child.outcome;
    });

    t('leaves what the command wrote before it was killed readable to its end, and then the streams close', async ({ base }) => {
      const calls = counting();
      const child = start(base, writesThenComputes(), { stderr: 'pipe' });
      await calls.nextStep();
      child.kill('SIGKILL');
      expect([text(await collect(child.stdout)), text(await collect(child.stderr)), await child.outcome]).toMatchObject(['ab', '', { kind: 'signal', signal: 'SIGKILL' }]);
    });

    describe('before the program is loaded', () => {
      const unloaded = { kind: 'signal', signal: 'SIGTERM', signo: 15, coreDumped: false, pid: 0, message: 'the command received SIGTERM before its program was loaded' };

      t('is a process before exec: a signal that ends it resolves the outcome and no guest is made', async ({ base }) => {
        const calls = counting();
        const child = start(base, cat());
        expect(child.kill()).toBe(true);
        expect(await child.outcome).toEqual(unloaded);
        expect([text(await collect(child.stdout)), calls.instances]).toEqual(['', 0]);
      });

      t('sends a signal that arrives while the program is being loaded into the new guest at its first instruction', async ({ base }) => {
        const entered = Promise.withResolvers<void>(), gate = Promise.withResolvers<void>();
        const original = WebAssembly.instantiate.bind(WebAssembly) as (m: WebAssembly.Module, i: WebAssembly.Imports) => Promise<WebAssembly.Instance>;
        vi.spyOn(WebAssembly, 'instantiate').mockImplementation((async (module: WebAssembly.Module, imports: WebAssembly.Imports) => {
          entered.resolve();
          await gate.promise;
          return original(module, imports);
        }) as never);
        const child = start(base, parks());
        await entered.promise;
        expect(child.kill()).toBe(true);
        gate.resolve();
        expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM', pid: 100 });
      });

      t('takes the first of two signals', async ({ base }) => {
        const child = start(base, cat());
        child.kill('SIGTERM');
        child.kill('SIGKILL');
        expect(await child.outcome).toMatchObject({ signal: 'SIGTERM' });
      });

      t('ignores 0 and the signals that are ignored by default, and refuses the ones that stop', async ({ base }) => {
        const child = start(base, cat(), { stdin: new TextEncoder().encode('go') });
        expect([child.kill(0), child.kill('SIGCHLD'), child.kill('SIGCONT'), child.kill('SIGURG'), child.kill('SIGWINCH')]).toEqual([true, true, true, true, true]);
        expect(() => child.kill('SIGTTIN')).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_UNIMPL' }));
        expect([text(await collect(child.stdout)), await child.outcome]).toEqual(['go', { kind: 'exit', code: 0 }]);
      });

      t('is the outcome of an abort that is already aborted, with nothing fetched or started', async ({ base }) => {
        const calls = counting();
        const fs = rootWith(cat());
        const asked: string[] = [];
        fs.add('/later', 'file', { later: 1 });
        const child = spawn({ ...base, fs, argv: ['/later'], fetchFile: async (path) => { asked.push(path); return new Uint8Array(1); }, signal: AbortSignal.abort() });
        expect([await child.outcome, asked, calls.instances]).toEqual([unloaded, [], 0]);
      });

      t('lets go of the fetch of the program, whatever it does later', async ({ base }) => {
        const fs = new MemoryFs();
        fs.add('/bin', 'dir');
        fs.add('/bin/prog', 'file', { later: 8 });
        const fetched = Promise.withResolvers<Uint8Array>();
        const signals: AbortSignal[] = [];
        const child = spawn({ ...base, fs, argv: ['/bin/prog'], fetchFile: (_path, signal) => { signals.push(signal); return fetched.promise; } });
        await turn();
        expect(signals).toHaveLength(1);
        child.kill();
        expect([await child.outcome, signals[0]!.aborted]).toEqual([unloaded, true]);
        fetched.reject(new Error('late'));
        await turn();
      });
    });
  });

  describe('disposal and a fetch that does not end', () => {
    const lazyData = (base: { module: SpawnOptions['module'] }, fetchFile: SpawnOptions['fetchFile']) => {
      const fs = rootWith(readsData());
      fs.add('/data', 'file', { later: 4 });
      return spawn({ ...base, fs, fetchFile, argv: ['/bin/prog'] });
    };

    t('lets go of a fetchFile that ignores its signal and never settles, which the guest waits for', async ({ base }) => {
      const asked = Promise.withResolvers<void>();
      const child = lazyData(base, () => { asked.resolve(); return new Promise<Uint8Array>(() => {}); });
      await asked.promise;
      await child[Symbol.asyncDispose]();
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('lets go of a fetch that delivers its bytes in pieces and stalls', async ({ base }) => {
      const asked = Promise.withResolvers<void>();
      const stalled: AsyncIterable<Uint8Array> = { [Symbol.asyncIterator]: () => ({ next: () => { asked.resolve(); return new Promise<IteratorResult<Uint8Array>>(() => {}); } }) };
      const child = lazyData(base, () => Promise.resolve(stalled));
      await asked.promise;
      await child[Symbol.asyncDispose]();
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('does not cancel the fetch of a running guest for an abort', async ({ base }) => {
      const asked = Promise.withResolvers<AbortSignal>();
      const bytes = Promise.withResolvers<Uint8Array>();
      const controller = new AbortController();
      const fs = rootWith(readsData());
      fs.add('/data', 'file', { later: 4 });
      const child = spawn({ ...base, fs, argv: ['/bin/prog'], signal: controller.signal, fetchFile: (_path, signal) => { asked.resolve(signal); return bytes.promise; } });
      const fetchSignal = await asked.promise;
      controller.abort();
      expect(fetchSignal.aborted).toBe(false);
      bytes.resolve(new TextEncoder().encode('abcd'));
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
    });

    t('is a SIGKILL that follows an abort', async ({ base }) => {
      const controller = new AbortController();
      const child = start(base, ignoresSigterm(), { signal: controller.signal });
      const reader = child.stdout.getReader();
      await reader.read();
      controller.abort();
      await child[Symbol.asyncDispose]();
      expect(await child.outcome).toMatchObject({ kind: 'signal', signal: 'SIGKILL' });
    });

    t('leaves what the command wrote readable to its end', async ({ base }) => {
      const calls = counting();
      const child = start(base, writesThenComputes());
      await calls.nextStep();
      await child[Symbol.asyncDispose]();
      expect(text(await collect(child.stdout))).toBe('ab');
    });
  });

  describe('the budget', () => {
    t('is refused when it is not a positive whole number of units: 0, a negative, a fraction, NaN or infinite', ({ base }) => {
      for (const budget of [0, -1, 1.5, Number.NaN, Infinity]) expect(() => start(base, cat(), { budget }), String(budget)).toThrow(RangeError);
    });
  });
});

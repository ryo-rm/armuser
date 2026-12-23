import { afterEach, describe, expect, vi } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { spawn } from '@armuser/linux/host-memory';
import { B_SELF, tinyElf } from '../../../tests/support/guest.ts';
import { cat, catStrict, collect, computes, counted, counting, failing, handlesSigpipe, headByte, turn, ignoresSigpipe, launch, pattern, rootWith, text, writesName, writesThenComputes, yes } from './spawn_guests.ts';

const exit0 = { kind: 'exit', code: 0 };
// The streams of the web platform take any BufferSource, and give Uint8Array.
const bytesTransform = (stream: CompressionStream | DecompressionStream) => stream as unknown as ReadableWritablePair<Uint8Array, Uint8Array>;
const rejected = (promise: Promise<unknown>) => promise.then(() => 'resolved', () => 'rejected');
const sigpipe = { kind: 'signal', signal: 'SIGPIPE' };
const sigkill = { kind: 'signal', signal: 'SIGKILL' };

describe('commands connected on the host', () => {
  afterEach(() => { vi.restoreAllMocks(); });
  const t = test.extend('base', ({ module }) => ({ module }));

  t('two commands: the standard output of the first is the standard input of the second', async ({ base }) => {
    const first = launch(base, cat(), { stdin: new TextEncoder().encode('hello\n') });
    const second = launch(base, cat(), { stdin: first.stdout });
    expect([text(await collect(second.stdout)), await first.outcome, await second.outcome]).toEqual(['hello\n', exit0, exit0]);
  });

  t('three commands pass what a stream feeds the first, chunk by chunk, to the end', async ({ base }) => {
    const { made, stream } = pattern(1 << 20);
    const a = launch(base, cat(), { stdin: stream }), b = launch(base, cat(), { stdin: a.stdout }), c = launch(base, cat(), { stdin: b.stdout });
    const bytes = await collect(c.stdout);
    let sum = 0;
    for (const x of bytes) sum += x;
    expect([bytes.length, sum === made.sum, await a.outcome, await b.outcome, await c.outcome]).toEqual([1 << 20, true, exit0, exit0, exit0]);
  });

  t('when the first ends, the next reads the end of file and ends', async ({ base }) => {
    const first = launch(base, writesName(), { argv: ['/bin/prog'] });
    const second = launch(base, cat(), { stdin: first.stdout });
    expect([text(await collect(second.stdout)), await first.outcome, await second.outcome]).toEqual(['/bin/prog', exit0, exit0]);
  });

  t('a command that is given a stream that is locked is a TypeError', ({ base }) => {
    const stream = new ReadableStream<Uint8Array>();
    stream.getReader();
    expect(() => launch(base, cat(), { stdin: stream })).toThrow(TypeError);
  });

  describe('ending the last', () => {
    const three = (base: { module: Parameters<typeof launch>[0]['module'] }, signal?: AbortSignal) => {
      const { input, stream } = counted(1_000_000_000);
      const a = launch(base, cat(), { stdin: stream }), b = launch(base, cat(), { stdin: a.stdout });
      const c = launch(base, cat(), { stdin: b.stdout, signal });
      return { input, a, b, c };
    };
    const stopped = async (input: { pulls: number }) => {
      const before = input.pulls;
      await turn();
      return input.pulls === before;
    };

    t('an abort of the last ends it, and the commands upstream die of SIGPIPE one after the other at their next write; every guest is freed', async ({ base }) => {
      const calls = counting(), controller = new AbortController();
      const { input, a, b, c } = three(base, controller.signal);
      await c.stdout.getReader().read();
      controller.abort(new Error('enough'));
      expect(await c.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
      expect([await a.outcome, await b.outcome]).toMatchObject([sigpipe, sigpipe]);
      expect([calls.count, calls.instances, await stopped(input)]).toEqual([3, 3, true]);
    });

    t('the cancel of the last output is SIGPIPE for it at its next write, and the chain collapses command by command; every guest is freed', async ({ base }) => {
      const calls = counting();
      const { input, a, b, c } = three(base);
      const reader = c.stdout.getReader();
      await reader.read();
      await reader.cancel(new Error('enough'));
      expect([await a.outcome, await b.outcome, await c.outcome]).toMatchObject([sigpipe, sigpipe, sigpipe]);
      expect([calls.count, calls.instances, await stopped(input)]).toEqual([3, 3, true]);
    });

    t('`await using` on each command ends them all when the scope is left, by an exception as well', async ({ base }) => {
      const calls = counting();
      const { input, stream } = counted(1_000_000_000);
      let outcomes: Promise<unknown>[] = [];
      const leave = async () => {
        await using a = launch(base, cat(), { stdin: stream });
        await using b = launch(base, cat(), { stdin: a.stdout });
        await using c = launch(base, cat(), { stdin: b.stdout });
        outcomes = [a.outcome, b.outcome, c.outcome];
        await c.stdout.getReader().read();
        throw new Error('left');
      };
      await expect(leave()).rejects.toThrow('left');
      expect(await Promise.all(outcomes)).toMatchObject([sigkill, sigkill, sigkill]);
      expect([calls.count, calls.instances, await stopped(input)]).toEqual([3, 3, true]);
    });
  });

  describe('a reader that went away is a pipe whose read end was closed', () => {
    const calls = () => counting();

    t('yes | head: head exits 0, yes is killed by SIGPIPE, as a shell shows it', async ({ base }) => {
      const frees = calls();
      const a = launch(base, yes()), b = launch(base, headByte(), { stdin: a.stdout });
      expect([text(await collect(b.stdout)), await b.outcome, await a.outcome, frees.count]).toMatchObject(['y', exit0, sigpipe, 2]);
    });

    t('yes | cat | head: both commands upstream die of SIGPIPE, and the last exits 0', async ({ base }) => {
      const frees = calls();
      const a = launch(base, yes()), b = launch(base, cat(), { stdin: a.stdout }), c = launch(base, headByte(), { stdin: b.stdout });
      expect([text(await collect(c.stdout)), await c.outcome, await b.outcome, await a.outcome, frees.count]).toMatchObject(['y', exit0, sigpipe, sigpipe, 3]);
    });

    t('a writer that ignores SIGPIPE sees EPIPE, goes on, and ends with its own status', async ({ base }) => {
      const frees = calls();
      const a = launch(base, ignoresSigpipe()), b = launch(base, headByte(), { stdin: a.stdout });
      expect([await collect(b.stdout).then(text), await b.outcome, await a.outcome, frees.count]).toEqual(['y', exit0, { kind: 'exit', code: 7 }, 2]);
    });

    t('a writer with a SIGPIPE handler runs the handler, sees EPIPE, goes on, and ends with its own status', async ({ base }) => {
      const frees = calls();
      const a = launch(base, handlesSigpipe(), { stderr: 'pipe' }), b = launch(base, headByte(), { stdin: a.stdout });
      expect([await collect(b.stdout).then(text), await b.outcome, await a.outcome, text(await collect(a.stderr)), frees.count]).toEqual(['y', exit0, { kind: 'exit', code: 9 }, 'H', 2]);
    });

    t('a command that computes for ever after its reader went away keeps running, until an abort ends it; its guest is freed', async ({ base }) => {
      const frees = calls();
      const stop = new AbortController();
      const a = launch(base, writesThenComputes(), { signal: stop.signal }), b = launch(base, headByte(), { stdin: a.stdout });
      expect([await collect(b.stdout).then(text), await b.outcome]).toEqual(['a', exit0]);
      let ended = false;
      void a.outcome.then(() => { ended = true; }, () => { ended = true; });
      await frees.nextStep();
      expect([ended, frees.count]).toEqual([false, 1]);
      stop.abort(new Error('enough'));
      expect(await a.outcome).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
      expect(frees.count).toBe(2);
    });

    t('a command that was killed leaves its output to the next command, which reads it and then the end of file, as after kill -9', async ({ base }) => {
      const frees = calls();
      const a = launch(base, writesThenComputes()), b = launch(base, cat(), { stdin: a.stdout });
      await frees.nextStep();
      a.kill('SIGKILL');
      expect([await collect(b.stdout).then(text), await a.outcome, await b.outcome]).toMatchObject(['ab', sigkill, exit0]);
    });

    t('a command that never writes again is not ended by a cancelled stdout, disposal ends it', async ({ base }) => {
      const frees = calls();
      const a = launch(base, computes());
      await a.stdout.cancel();
      let ended = false;
      void a.outcome.then(() => { ended = true; }, () => { ended = true; });
      await frees.nextStep();
      expect(ended).toBe(false);
      await a[Symbol.asyncDispose]();
      expect([await a.outcome, frees.count]).toMatchObject([sigkill, 1]);
    });
  });

  describe('a middle command that fails', () => {
    t('that exits at once leaves none waiting: the first is cancelled, the last reads the end of file', async ({ base }) => {
      const calls = counting();
      const { input, stream } = counted(1_000_000_000);
      const a = launch(base, cat(), { stdin: stream }), b = launch(base, failing(), { stdin: a.stdout, stderr: 'ignore' }), c = launch(base, cat(), { stdin: b.stdout });
      expect([await b.outcome, text(await collect(c.stdout)), await c.outcome, await a.outcome]).toMatchObject([{ kind: 'exit', code: 3 }, '', exit0, sigpipe]);
      const pulls = input.pulls;
      await turn();
      expect([calls.count, input.pulls === pulls]).toEqual([3, true]);
    });

    t('that cannot be loaded makes the last read an error, and cancels the first', async ({ base }) => {
      const calls = counting();
      const { input, stream } = counted(1_000_000_000);
      const a = launch(base, cat(), { stdin: stream });
      const b = spawn({ ...base, fs: rootWith(cat()), argv: ['/bin/none'], stdin: a.stdout });
      const c = launch(base, catStrict(), { stdin: b.stdout });
      expect([await rejected(b.outcome), await c.outcome, await a.outcome]).toMatchObject(['rejected', { kind: 'exit', code: 251 }, sigpipe]);
      const pulls = input.pulls;
      await turn();
      expect([calls.count, input.pulls === pulls]).toEqual([2, true]);
    });
  });

  t('64 MiB through three commands, with what is in flight bounded by the pipes', async ({ base }) => {
    const TOTAL = 64 << 20;
    const { made, stream } = pattern(TOTAL);
    const a = launch(base, cat(), { stdin: stream }), b = launch(base, cat(), { stdin: a.stdout }), c = launch(base, cat(), { stdin: b.stdout });
    const reader = c.stdout.getReader();
    let read = 0, sum = 0, worst = 0;
    for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) {
      read += chunk.value.length;
      for (const x of chunk.value) sum += x;
      worst = Math.max(worst, made.bytes - read);
    }
    expect([read, sum === made.sum, await a.outcome, await b.outcome, await c.outcome]).toEqual([TOTAL, true, exit0, exit0, exit0]);
    expect(worst).toBeLessThan(1 << 20);
  });

  describe('with a web-standard TransformStream between two commands', () => {
    t('CompressionStream and DecompressionStream: the second command gets what the first wrote, compressed, and the result is the same bytes', async ({ base }) => {
      const { made, stream } = pattern(300_000);
      const a = launch(base, cat(), { stdin: stream });
      const zipped = a.stdout.pipeThrough(bytesTransform(new CompressionStream('gzip')));
      const b = launch(base, cat(), { stdin: zipped });
      const back = b.stdout.pipeThrough(bytesTransform(new DecompressionStream('gzip')));
      const bytes = await collect(back);
      let sum = 0;
      for (const x of bytes) sum += x;
      expect([bytes.length, sum === made.sum, await a.outcome, await b.outcome]).toEqual([300_000, true, exit0, exit0]);
    });

    t('TextDecoderStream and TextEncoderStream with a function of text between: the lines are changed in flight', async ({ base }) => {
      const a = launch(base, cat(), { stdin: new TextEncoder().encode('one\ntwo\nthree\n') });
      const upper = new TransformStream<string, string>({ transform(chunk, controller) { controller.enqueue(chunk.toUpperCase()); } });
      const b = launch(base, cat(), { stdin: a.stdout.pipeThrough(new TextDecoderStream() as unknown as ReadableWritablePair<string, Uint8Array>).pipeThrough(upper).pipeThrough(new TextEncoderStream()) });
      expect(text(await collect(b.stdout))).toBe('ONE\nTWO\nTHREE\n');
    });

    t('ending the second ends the first through the transform, and frees both guests', async ({ base }) => {
      const calls = counting();
      const { input, stream } = counted(1_000_000_000);
      const a = launch(base, cat(), { stdin: stream });
      const b = launch(base, failing(), { stdin: a.stdout.pipeThrough(bytesTransform(new CompressionStream('gzip'))), stderr: 'ignore' });
      expect([await b.outcome, await a.outcome]).toMatchObject([{ kind: 'exit', code: 3 }, sigpipe]);
      const pulls = input.pulls;
      await turn();
      expect([calls.count, input.pulls === pulls]).toEqual([2, true]);
    });
  });

  describe('fairness', () => {
    const PIPE_BYTES = 4 << 20;
    const pipeline = async (base: { module: Parameters<typeof launch>[0]['module'] }) => {
      const { made, stream } = pattern(PIPE_BYTES);
      const a = launch(base, cat(), { stdin: stream }), b = launch(base, cat(), { stdin: a.stdout });
      const bytes = await collect(b.stdout);
      expect([bytes.length, made.bytes, await a.outcome, await b.outcome]).toEqual([PIPE_BYTES, PIPE_BYTES, exit0, exit0]);
    };

    t('a pipeline of two commands completes while another command computes', async ({ base }) => {
      const calls = counting();
      let spinning = true;
      const stop = new AbortController();
      const spinner = launch(base, tinyElf([B_SELF]), { signal: stop.signal });
      void spinner.outcome.then(() => { spinning = false; }, () => { spinning = false; });
      try {
        await calls.nextStep();
        await pipeline(base);
        expect(spinning).toBe(true);
      } finally {
        stop.abort(new Error('done'));
        await spinner.outcome.catch(() => {});
      }
    });
  });
});

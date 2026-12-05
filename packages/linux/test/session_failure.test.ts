// A host function that a step calls, and what it may do: it cannot call the session back while the step runs (the call is refused, and the run goes on), and an
// exception that leaves it fails the session. The guests are assembled in step_guests.ts and run on the module the package ships, on each of the two hosts.
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { drive, run, start, type RunOptions, type Session } from '@armuser/linux';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { WRITE_TWICE } from './step_guests.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

const BUSY = /^ERR_ARMUSER_BUSY: a step of the session is running/;
// What a call of the session answers: the code and the message of its refusal, or "ran".
const answer = async (call: () => unknown): Promise<string> => {
  try { await call(); return 'ran'; } catch (e) { return `${(e as { code: string }).code}: ${(e as Error).message}`; }
};

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hosts = hostFactory(kind);
  const options = (host: RunOptions['host']): RunOptions => ({ module, elf: WRITE_TWICE, argv: ['guest'], host });

  describe('a method of the session that a host function calls while a step runs', () => {
    test.each([
      ['step', (s: Session) => s.step(1000)],
      ['free', (s: Session) => s.free()],
      ['snapshot', (s: Session) => s.snapshot()],
      ['memoryReport', (s: Session) => s.memoryReport()],
      ['firstTouch', (s: Session) => s.firstTouch()],
      ['save', (s: Session) => s.save(() => {})],
    ])('%s is refused with ERR_ARMUSER_BUSY, and the run goes on', async (_, call) => {
      let session!: Session;
      const answers: Promise<string>[] = [];
      session = await start(options(hosts({ stdout: () => { answers.push(answer(() => call(session))); } })));
      try {
        await expect(drive(session)).resolves.toEqual({ kind: 'exit', code: 0 });
        expect(answers).toHaveLength(2);
        for (const a of await Promise.all(answers)) expect(a).toMatch(BUSY);
        expect(session.state).toBe('running');
      } finally {
        session.free();
      }
    });
  });

  describe('an exception of a host function', () => {
    const bug = () => hosts({ stdout: () => { throw new TypeError('a bug of the embedder'); } });
    let session: Session;
    beforeEach(async () => { session = await start(options(bug())); });
    afterEach(() => session.free());

    test('leaves the step with the exception, and the session failed', () => {
      expect(() => session.step(1 << 22)).toThrow(new TypeError('a bug of the embedder'));
      expect(session.state).toBe('failed');
    });

    describe('fails the session: nothing runs or copies the half-run module again', () => {
      beforeEach(() => {
        expect(() => session.step(1 << 22)).toThrow(TypeError);
        expect(session.state).toBe('failed');
      });

      test('so it does not step', () => {
        expect(() => session.step(1000)).toThrow(/failed/);
      });

      test('so it does not snapshot', () => {
        expect(() => session.snapshot()).toThrow(/failed/);
      });

      test('and free leaves it freed', () => {
        session.free();
        expect(session.state).toBe('freed');
      });
    });

    test('rejects run with the exception', async () => {
      await expect(run(options(bug()))).rejects.toThrow(new TypeError('a bug of the embedder'));
    });
  });
});

// A host function that a step calls, and what it may do: it cannot call the session back while the step runs (the call is refused, and the run goes on), and an
// exception that leaves it fails the session. The guests are assembled in step_guests.ts and run on the module the package ships, on each of the two hosts.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, run, start, type RunOptions, type Session } from '@armuser/linux';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';
import { WRITE_TWICE } from './step_guests.ts';

const BUSY = /^ERR_ARMUSER_BUSY: a step of the session is running/;
// What a call of the session answers: the code and the message of its refusal, or "ran".
const answer = async (call: () => unknown): Promise<string> => {
  try { await call(); return 'ran'; } catch (e) { return `${(e as { code: string }).code}: ${(e as Error).message}`; }
};

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const optionsTest = test
    .extend('hosts', ({ hostsFor }) => hostsFor(kind))
    .extend('options', ({ module }) => (host: RunOptions['host']): RunOptions => ({ module, elf: WRITE_TWICE, argv: ['guest'], host }));

  describe('a method of the session that a host function calls while a step runs', () => {
    optionsTest.for([
      ['step', (s: Session) => s.step(1000)],
      ['free', (s: Session) => s.free()],
      ['Symbol.dispose', (s: Session) => s[Symbol.dispose]()],
      ['snapshot', (s: Session) => s.snapshot()],
      ['memoryReport', (s: Session) => s.memoryReport()],
      ['firstTouch', (s: Session) => s.firstTouch()],
      ['save', (s: Session) => s.save(() => {})],
    ] as const)('%s is refused with ERR_ARMUSER_BUSY, and the run goes on', async ([_, call], { options, hosts }) => {
      const answers: Promise<string>[] = [];
      using session: Session = await start(options(hosts({ stdout: () => { answers.push(answer(() => call(session))); } })));
      await expect(drive(session)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(answers).toHaveLength(2);
      for (const a of await Promise.all(answers)) expect(a).toMatch(BUSY);
      expect(session.state).toBe('running');
    });
  });

  describe('an exception of a host function', () => {
    optionsTest('stops before the next host call in the same step', async ({ hosts, options }) => {
      let calls = 0;
      using session = await start(options(hosts({ stdout: () => { calls++; throw new Error('first write'); } })));
      expect(() => session.step(1 << 22)).toThrow('first write');
      expect(calls).toBe(1);
    });

    const bugTest = optionsTest
      .extend('bug', ({ hosts }) => () => hosts({ stdout: () => { throw new TypeError('a bug of the embedder'); } }));

    bugTest('leaves the step with the exception, and the session failed', async ({ bug, options }) => {
      using session = await start(options(bug()));
      expect(() => session.step(1 << 22)).toThrow(new TypeError('a bug of the embedder'));
      expect(session.state).toBe('failed');
    });

    describe('fails the session: nothing runs or copies the half-run module again', () => {
      const failedTest = bugTest.extend('failed', async ({ options, bug, resources }) => {
        const session = resources.use(await start(options(bug())));
        expect(() => session.step(1 << 22)).toThrow(TypeError);
        expect(session.state).toBe('failed');
        return session;
      });

      failedTest('so it does not step', ({ failed }) => {
        expect(() => failed.step(1000)).toThrow(/failed/);
      });

      failedTest('so it does not snapshot', ({ failed }) => {
        expect(() => failed.snapshot()).toThrow(/failed/);
      });

      failedTest('and free leaves it freed', ({ failed }) => {
        failed.free();
        expect(failed.state).toBe('freed');
      });
    });

    bugTest('rejects run with the exception', async ({ options, bug }) => {
      await expect(run(options(bug()))).rejects.toThrow(new TypeError('a bug of the embedder'));
    });
  });
});

// A signal from outside (Session.sendSignal) is in the pending set before the step that follows begins, so a guest in a compiled loop takes it at once:
// that step enters no compiled code and is charged what a signal acted on is charged, and no instruction of the loop runs (include/armuser/linux.h, "Signals from outside").
import { expect } from 'vitest';
import { jitTest as test } from './fixtures.ts';
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';

const CALL_COST = 1024;
const SLICE = 100_000;

test('a guest in a compiled loop that makes no call takes a signal from outside at the next step without running an instruction of the loop', async ({ compiledLinux, jitElf }) => {
  using session = await start({ ...compiledLinux.jit, elf: jitElf, argv: ['/g', 'loop'], host: memoryHost(), jit: { threshold: 0 } });
  expect(session.step(SLICE).kind).toBe('yield');
  expect(session.jitStats().pagesCompiled).toBeGreaterThan(0);
  const insns = session.jitStats().insns;
  expect(session.step(SLICE).kind).toBe('yield');
  expect(session.jitStats().insns).toBeGreaterThan(insns);
  expect(session.charged()).toBeGreaterThan(CALL_COST);

  const before = session.jitStats().insns;
  expect(session.sendSignal('SIGTERM')).toBe(true);
  expect(session.step(SLICE)).toMatchObject({ kind: 'signal', signal: 'SIGTERM', signo: 15 });
  expect(session.charged()).toBe(CALL_COST);
  expect(session.jitStats().insns).toBe(before);
});

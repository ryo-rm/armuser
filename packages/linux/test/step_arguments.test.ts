// The numbers a session takes: a budget of a step and a port of a connection are whole numbers in a range, and one that is not is refused by name, not wrapped
// into another one. The run is a guest that exits at once, on the module the package ships.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { start } from '@armuser/linux';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { EXIT_ZERO } from './step_guests.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  test.for([2 ** 32, -1, 1.5, NaN, Infinity, '5'])('a step with the budget %s is a RangeError', async (budget, { module, hostsFor }) => {
    using session = await start({ module, elf: EXIT_ZERO, argv: ['guest'], host: hostsFor(kind)() });
    expect(() => session.step(budget as number)).toThrow(RangeError);
  });

  test.for([0, 65536, 2 ** 32 + 80, -1, 80.5, NaN])('a connection to the port %s rejects with a RangeError', async (port, { module, hostsFor }) => {
    using session = await start({ module, elf: EXIT_ZERO, argv: ['guest'], host: hostsFor(kind)() });
    await expect(session.connect(port)).rejects.toThrow(RangeError);
  });

  test('a refusal does not touch the run', async ({ module, hostsFor }) => {
    using session = await start({ module, elf: EXIT_ZERO, argv: ['guest'], host: hostsFor(kind)() });
    expect(() => session.step(-1)).toThrow(RangeError);
    await expect(session.connect(0)).rejects.toThrow(RangeError);
    expect(session.state).toBe('running');
  });

  test('a connection on a freed session rejects with ERR_ARMUSER_STATE, as its type says, instead of throwing', async ({ module, hostsFor }) => {
    using session = await start({ module, elf: EXIT_ZERO, argv: ['guest'], host: hostsFor(kind)() });
    session.free();
    await expect(session.connect(80)).rejects.toMatchObject({ name: 'ArmuserError', code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/the session is freed/) });
  });
});

test('using releases a session when the block throws', async ({ module }) => {
  using session = await start({ module, elf: EXIT_ZERO, argv: ['guest'], host: hostFactory('memory')() });
  expect(() => {
    using resource = session;
    expect(resource.state).toBe('running');
    throw new Error('end the block');
  }).toThrow('end the block');
  expect(session.state).toBe('freed');
  expect(() => session.step()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
  session[Symbol.dispose]();
  session.free();
});

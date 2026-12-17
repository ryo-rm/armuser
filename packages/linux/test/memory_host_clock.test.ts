// The virtual clock of the memory host and a reader that has not yet taken what the guest wrote: a guest that polls a full socket for room, with a limit,
// is not timed out by a clock that moved while the embedder only had not read yet. A reader that never reads does time it out.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, start, type Connection, type Session } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { SLOW_READER_SENDER } from './step_guests.ts';

const SENT = 256 * 1024;

const turn = () => new Promise<void>((resolve) => setImmediate(resolve));
async function dial(session: Session): Promise<Connection> {
  for (;;) {
    try { return await session.connect(8080); } catch (e) {
      if ((e as { code?: string }).code !== 'ECONNREFUSED') throw e;
      await turn();
    }
  }
}

describe('the clock of the memory host while the embedder has not read', () => {
  // The embedder is late by turns of the event loop, by a timer, or by I/O of its own between two reads: none of these is a reason to time the guest out.
  test.for([
    ['one turn', () => turn()],
    ['three turns', async () => { await turn(); await turn(); await turn(); }],
    ['a timer of 20 ms', () => new Promise<void>((resolve) => setTimeout(resolve, 20))],
  ] as const)('a socket that is full because the reader is late by %s does not time the guest out', async ([_, late], { module }) => {
    using session = await start({ module, elf: SLOW_READER_SENDER, argv: ['guest'], host: memoryHost() });
    const driving = drive(session);
    const reader = (await dial(session)).readable.getReader();
    let received = 0;
    for (;;) {
      await late();
      const { done, value } = await reader.read();
      if (done) break;
      received += value.length;
    }
    expect(received).toBe(SENT);
    expect(await driving).toMatchObject({ kind: 'exit', code: 0 });
  });

  test('a socket that stays full because nobody reads times the guest out', async ({ module }) => {
    using session = await start({ module, elf: SLOW_READER_SENDER, argv: ['guest'], host: memoryHost() });
    const driving = drive(session);
    await dial(session);
    expect(await driving).toMatchObject({ kind: 'exit', code: 1 });
  });
});

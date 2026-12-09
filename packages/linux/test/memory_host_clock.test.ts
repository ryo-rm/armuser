// The virtual clock of the memory host and a reader that has not yet taken what the guest wrote: a guest that polls a full socket for room, with a limit,
// is not timed out by a clock that moved while the embedder only had not read yet. A reader that never reads does time it out.
import { afterEach, beforeAll, describe, expect, test } from 'vitest';
import { drive, start, type Connection, type Session } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { SLOW_READER_SENDER } from './step_guests.ts';
import { shippedModule } from './module.ts';

const SENT = 256 * 1024;
let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });
const sessions: Session[] = [];
afterEach(() => { for (const s of sessions.splice(0)) s.free(); });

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
  test.each([
    ['one turn', () => turn()],
    ['three turns', async () => { await turn(); await turn(); await turn(); }],
    ['a timer of 20 ms', () => new Promise<void>((resolve) => setTimeout(resolve, 20))],
  ])('a socket that is full because the reader is late by %s does not time the guest out', async (_, late) => {
    const session = await start({ module, elf: SLOW_READER_SENDER, argv: ['guest'], host: memoryHost() });
    sessions.push(session);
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

  test('a socket that stays full because nobody reads times the guest out', async () => {
    const session = await start({ module, elf: SLOW_READER_SENDER, argv: ['guest'], host: memoryHost() });
    sessions.push(session);
    const driving = drive(session);
    await dial(session);
    expect(await driving).toMatchObject({ kind: 'exit', code: 1 });
  });
});

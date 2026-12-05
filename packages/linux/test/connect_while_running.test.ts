// A connection that the embedder makes (Session.connect) to a server of the guest while drive steps the run: the guest is the echo server of step_guests.ts, with a
// process that computes for ever, or one that waits for standard input, beside it. Run on the module the package ships, on each of the two hosts.
import { afterEach, beforeAll, describe, expect, test } from 'vitest';
import { drive, start, type Connection, type Session } from '@armuser/linux';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { SERVER_AND_SPIN, SERVER_AND_STDIN } from './step_guests.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

// Connects once the guest listens: until then the connect is refused, as it is for a client of a server that has not started. Each try gives the event loop a turn, which drive needs to run the guest.
async function dial(session: Session, port: number): Promise<Connection> {
  for (;;) {
    try {
      return await session.connect(port);
    } catch (e) {
      if ((e as { code?: string }).code !== 'ECONNREFUSED') throw e;
      await new Promise((resolve) => setImmediate(resolve));
    }
  }
}

const sessions: Session[] = [];
afterEach(() => { for (const s of sessions.splice(0)) s.free(); });

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hosts = hostFactory(kind);

  test('a connection made while another process of the guest computes is served', async () => {
    const session = await start({ module, elf: SERVER_AND_SPIN, argv: ['guest'], host: hosts() });
    sessions.push(session);
    const controller = new AbortController();
    const ended = drive(session, { signal: controller.signal });
    const connection = await dial(session, 8080);
    const writer = connection.writable.getWriter(), reader = connection.readable.getReader();
    await writer.write(new TextEncoder().encode('hello\n'));
    const { value } = await reader.read();
    expect(new TextDecoder().decode(value)).toBe('hello\n');
    controller.abort();
    await expect(ended).rejects.toMatchObject({ name: 'AbortError' });
  });

  // A host function may write to a connection from outside while a step runs (Session.notify): the bytes move after the step, and drive must step again for them
  // and not wait for the host, which has nothing more to say.
  test('bytes written to a connection from a host function during a step are not left unread by a drive that waits', async () => {
    let writer: WritableStreamDefaultWriter<Uint8Array> | null = null;
    let feed!: (text: string) => void;
    const stdin = new ReadableStream<Uint8Array>({ start(c) { feed = (text) => c.enqueue(new TextEncoder().encode(text)); } });
    const host = hosts({ stdin, stdout: (b) => { if (Buffer.from(b).toString('latin1').includes('go')) writer?.write(new TextEncoder().encode('hello\n')); } });
    const session = await start({ module, elf: SERVER_AND_STDIN, argv: ['guest'], host });
    sessions.push(session);
    const driving = drive(session);
    const connection = await dial(session, 8080);
    writer = connection.writable.getWriter();
    const reader = connection.readable.getReader();
    feed('x\n');
    const { value } = await reader.read();
    expect(Buffer.from(value!).toString('latin1')).toBe('hello\n');
    await writer.close();
    await expect(driving).resolves.toEqual({ kind: 'exit', code: 0 });
  });
});

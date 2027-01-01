import { expect } from 'vitest';
import { HostError, decodeTape, encodeTape, record, replay, run, start, type Tape } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { replayTest as test } from './fixtures.ts';
import { CAT, EXIT_ZERO, GROUP_OF_TWO, SERVER_AND_STDIN, WRITE_LOOP } from './step_guests.ts';
import { roundTrip } from './replay.ts';

test('replays time, random bytes, a file, terminal input and resize across fork and wait', async ({ moduleBytes }) => {
  await roundTrip(moduleBytes, moduleBytes);
});

const divergence = expect.objectContaining({ code: 'ERR_ARMUSER_DIVERGENCE' });

test('checks writes including the bytes, their order and the end of the tape', async ({ loaded }) => {
  const options = { ...loaded, argv: ['cat'], elf: CAT };
  const host = record(memoryHost({ stdin: Buffer.from('input') }));
  using session = await start({ ...options, host });
  session.step();
  const read = async (tape: Tape) => {
    const reader = replay(tape);
    using again = await start({ ...options, host: reader });
    return reader.play(again);
  };
  const tape = host.tape();
  const write = tape.entries.find((e) => e.kind === 'host' && e.name === 'write');
  if (write?.kind !== 'host' || !(write.args[1] instanceof Uint8Array)) throw new Error('missing write');
  write.args[1][0]++;
  await expect(read(tape)).rejects.toThrow(divergence);
  const different = host.tape();
  const readCall = different.entries.find((e) => e.kind === 'host' && e.name === 'read');
  if (readCall?.kind !== 'host') throw new Error('missing read');
  readCall.name = 'write';
  await expect(read(different)).rejects.toThrow(divergence);
  const short = host.tape();
  short.entries.pop();
  await expect(read(short)).rejects.toThrow(divergence);
  const extra = host.tape();
  extra.entries.push({ ...extra.entries.at(-1)!, step: 1 });
  await expect(read(extra)).rejects.toThrow(divergence);
});

test('refuses a different program, configuration, module, compiled engine or unknown format', async ({ loaded }) => {
  const options = { ...loaded, argv: ['guest'], elf: EXIT_ZERO };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  s.step();
  const tape = host.tape();
  for (const change of [{ argv: ['changed'] }, { env: ['LANG=C'] }, { elf: CAT }, { exactBudget: true }, { uid: 9 }]) {
    await expect(start({ ...options, ...change, host: replay(tape) })).rejects.toThrow(divergence);
  }
  await expect(start({ ...options, fingerprint: '0'.repeat(64), host: replay(tape) })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FINGERPRINT' });
  for (const change of [{ jit: {} }, { aot: [] }]) {
    await expect(start({ ...options, ...change, host: replay(tape) })).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  }
  expect(() => decodeTape(new TextEncoder().encode('{"format":2}'))).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT' }));
});

test('refuses workers and deadlines on a recording', async ({ sharedLinux }) => {
  using session = await start({ ...sharedLinux, elf: EXIT_ZERO, argv: [], host: record(memoryHost()) });
  await expect(session.attachWorkers([])).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  await expect(session.wait(new AbortController().signal)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
});

test('delivers a signal at the wait of the parent', async ({ loaded }) => {
  const options = { ...loaded, elf: GROUP_OF_TWO, argv: [], waitForSignal: true };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  expect(s.step()).toMatchObject({ kind: 'wait' });
  s.sendSignal(10, { pgid: 101 });
  expect(s.step()).toEqual({ kind: 'exit', code: 20 });
  const reader = replay(host.tape());
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 20 });
});

test('replays a held host call, a register change and a memory write', async ({ loaded }) => {
  const elf = tinyElf([movz(16, 16), 0xf2d00010, 0xd63f0200, 0x39400000, movz(8, 94), SVC]);
  const options = { ...loaded, elf, argv: [], hostcallRegionSize: 4096 };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  expect(s.step()).toMatchObject({ kind: 'hostcall' });
  const { state, pid, tid } = s.hostcall()!;
  expect(s.hostcallHold(tid)).toBe(true);
  state!.setX(0, 25n);
  const prefix = replay(host.tape());
  using parked = await start({ ...options, host: prefix });
  expect(prefix.play(parked)).toMatchObject({ kind: 'hostcall', tid });
  expect(parked.hostcallState(tid)!.x(0)).toBe(25n);
  state!.setX(0, state!.sp - 8n);
  s.memWrite(pid, state!.x(0), Uint8Array.of(37));
  expect(s.hostcallResume(tid)).toBe(true);
  expect(s.step()).toEqual({ kind: 'exit', code: 37 });
  const reader = replay(host.tape());
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 37 });
});

test('replays a connection through its last read without opening a live stream', async ({ loaded }) => {
  const options = { ...loaded, elf: SERVER_AND_STDIN, argv: [] };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  expect(s.step()).toMatchObject({ kind: 'wait' });
  const conn = await s.connect(8080), writer = conn.writable.getWriter();
  await writer.write(Buffer.from('echo'));
  await writer.close();
  expect(s.step()).toEqual({ kind: 'exit', code: 0 });
  expect((await conn.readable.getReader().read()).value).toEqual(Uint8Array.from(Buffer.from('echo')));
  const reader = replay(host.tape());
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 0 });
});

test('replays terminal writes that read the clock and drains the same output', async ({ loaded }) => {
  const options = { ...loaded, elf: CAT, argv: [], stdioPty: { rows: 24, columns: 80 } };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  expect(s.step()).toMatchObject({ kind: 'wait' });
  const master = s.ptyMaster!;
  master.resize(44, 100);
  master.setattr(master.getattr());
  master.write(Buffer.from('hello\n\x04'));
  expect(s.step()).toEqual({ kind: 'exit', code: 0 });
  expect(await new Response(master.readable).text()).toContain('hello');
  const reader = replay(host.tape());
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 0 });
});

test('loads a deferred executable and replays EAGAIN without fetching or waiting again', async ({ loaded }) => {
  const fs = new MemoryFs();
  fs.add('/cat', 'file', { later: CAT.length, mode: 0o755 });
  let fetched = 0, waits = 0;
  const live = memoryHost({ fs, fetchFile: async () => { fetched++; return CAT; } });
  const read = live.read;
  live.read = (fd, bytes) => fd === 0 && !waits ? -11 : read(fd, bytes);
  const options = { ...loaded, path: '/cat', argv: ['cat'] };
  const host = record({ ...live, wait: async () => { waits++; } });
  using s = await start({ ...options, host });
  expect(s.step()).toMatchObject({ kind: 'wait' });
  await s.wait();
  expect(s.step()).toEqual({ kind: 'exit', code: 0 });
  const reader = replay(decodeTape(encodeTape(host.tape())));
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 0 });
  expect([fetched, waits]).toEqual([1, 1]);
});

test('repeats a host error without repeating the failed write', async ({ loaded }) => {
  const options = { ...loaded, elf: CAT, argv: [] };
  let writes = 0;
  const host = record({ ...memoryHost({ stdin: Buffer.from('x') }), write() { writes++; throw new HostError('broken output'); } });
  using session = await start({ ...options, host });
  expect(() => session.step()).toThrow(HostError);
  const reader = replay(decodeTape(encodeTape(host.tape())));
  using again = await start({ ...options, host: reader });
  expect(() => reader.play(again)).toThrow(HostError);
  expect(writes).toBe(1);
});

test('run checks the total budget and drops repeated output', async ({ loaded }) => {
  let written = 0;
  const host = record(memoryHost({ stdout: (b) => { written += b.length; } }));
  const options = { ...loaded, elf: WRITE_LOOP, argv: [], budget: 4096 };
  await expect(run({ ...options, host })).resolves.toEqual({ kind: 'yield' });
  const count = written;
  expect(count).toBeGreaterThan(0);
  await expect(run({ ...options, host: replay(host.tape()) })).resolves.toEqual({ kind: 'yield' });
  expect(written).toBe(count);
  await expect(run({ ...options, budget: 8192, host: replay(host.tape()) })).rejects.toThrow(divergence);
});

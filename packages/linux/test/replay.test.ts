import { expect } from 'vitest';
import { HostError, decodeTape, encodeTape, packTape, unpackTape, record, replay, run, start, type Tape } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { replayTest as test } from './fixtures.ts';
import { CAT, EXIT_ZERO, GROUP_OF_TWO, SERVER_AND_STDIN, WRITE_LOOP } from './step_guests.ts';
import { roundTrip, seekReplay } from './replay.ts';

test('replays time, random bytes, a file, terminal input and resize across fork and wait', async ({ moduleBytes }) => {
  await roundTrip({ module: moduleBytes }, [{ module: moduleBytes }]);
});

const format = expect.objectContaining({ code: 'ERR_ARMUSER_FORMAT' });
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
  expect(() => replay(short)).toThrow(format);
  expect(() => decodeTape(encodeTape(short))).toThrow(format);
  expect(() => decodeTape(encodeTape(host.tape()).slice(0, -1))).toThrow(format);
  const moved = host.tape();
  const end = moved.entries.at(-1);
  if (end?.kind !== 'end') throw new Error('missing end');
  end.instructions++;
  await expect(read(moved)).rejects.toThrow(divergence);
  const extra = host.tape();
  extra.entries.splice(-1, 0, { ...extra.entries.at(-2)!, step: 1 });
  await expect(read(extra)).rejects.toThrow(divergence);
});

test('cannot seal a step that is still running or failed unexpectedly', async ({ loaded }) => {
  const state = expect.objectContaining({ code: 'ERR_ARMUSER_STATE' });
  const host = record({
    ...memoryHost({ stdin: Buffer.from('one') }),
    write() {
      expect(() => host.tape()).toThrow(state);
      throw new Error('interrupted');
    },
  });
  using s = await start({ ...loaded, host, argv: ['cat'], elf: CAT });
  expect(() => s.step()).toThrow('interrupted');
  expect(() => host.tape()).toThrow(state);
});

test('reads independent gzip chunks and verifies separately supplied input bytes', async ({ loaded }) => {
  const stdin = new Uint8Array(8192).fill(71);
  const options = { ...loaded, argv: ['cat'], elf: CAT };
  const host = record(memoryHost({ stdin }));
  using session = await start({ ...options, host });
  expect(session.step()).toEqual({ kind: 'exit', code: 0 });
  const tape = host.tape();
  expect(encodeTape(await unpackTape(await packTape(tape)))).toEqual(encodeTape(tape));
  const inputs = new Map<string, Uint8Array>();
  const chunks = await packTape(tape, inputs);
  expect(chunks.length).toBeGreaterThan(1);
  expect(inputs.size).toBe(1);
  await expect(unpackTape(chunks.slice(0, -1), inputs)).rejects.toThrow(format);
  await expect(unpackTape(chunks)).rejects.toThrow(format);
  const reader = replay(await unpackTape(chunks, inputs));
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 0 });
  for (const bytes of inputs.values()) bytes[0]++;
  await expect(unpackTape(chunks, inputs)).rejects.toThrow(format);
});

test('refuses a different program, configuration, module fingerprint or counting version', async ({ loaded, moduleBytes }) => {
  const options = { ...loaded, argv: ['guest'], elf: EXIT_ZERO };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  s.step();
  const tape = host.tape();
  for (const change of [{ argv: ['changed'] }, { env: ['LANG=C'] }, { elf: CAT }, { exactBudget: true }, { uid: 9 }]) {
    await expect(start({ ...options, ...change, host: replay(tape) })).rejects.toThrow(divergence);
  }
  await expect(start({ ...options, module: moduleBytes, fingerprint: '0'.repeat(64), host: replay(tape) })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FINGERPRINT' });
  Object.assign(tape.header, { counting: 0 });
  expect(() => replay(tape)).toThrow(format);
  expect(() => decodeTape(new TextEncoder().encode('{"format":1}'))).toThrow(format);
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
  for (const key of ['pc', 'instructions'] as const) {
    const tape = host.tape();
    const action = tape.entries.find((e) => e.kind === 'sendSignal')!;
    expect(action[key]).toBeGreaterThan(0n);
    action[key]++;
    const wrong = replay(tape);
    using other = await start({ ...options, host: wrong });
    expect(() => wrong.play(other)).toThrow(divergence);
  }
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
  const addr = state!.x(0);
  s.memWrite(pid, addr, Uint8Array.of(37));
  const data = new Uint8Array(1);
  expect(s.memRead(pid, addr, data)).toBe(1);
  expect(data[0]).toBe(37);
  expect(s.hostcallResume(tid)).toBe(true);
  expect(s.step()).toEqual({ kind: 'exit', code: 37 });
  const tape = host.tape();
  const reader = replay(tape);
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 37 });
  using held = await reader.seekTo(options, { entry: tape.entries.findIndex(e => e.kind === 'hostcallHold') });
  const checkpoint = reader.checkpoint(held);
  using written = await reader.seekTo(options, { entry: tape.entries.findIndex(e => e.kind === 'memWrite') }, [checkpoint]);
  data.fill(0);
  expect(written.memRead(pid, addr, data)).toBe(1);
  expect(data[0]).toBe(37);
  const saved = reader.checkpoint(written, { previous: checkpoint });
  expect(reader.checkpoint(written, { previous: saved }).bytes).toBe(0);
  using resumed = await reader.seekTo(options, { entry: tape.entries.findIndex(e => e.kind === 'hostcallResume') }, [saved]);
  expect(reader.play(resumed)).toEqual({ kind: 'exit', code: 37 });
  expect(reader.play(written)).toEqual({ kind: 'exit', code: 37 });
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

test('seeks through steps, host entries and instructions on the interpreter', async ({ moduleBytes }) => {
  await seekReplay({ module: moduleBytes });
});

test('checks successful device calls before replaying the next device result', async ({ loaded }) => {
  const elf = tinyElf([
    movz(0, 1), movz(1, 0x7654), movz(2, 21), movz(8, 29), SVC,
    movz(0, 1), movz(2, 22), SVC,
    movz(0, 1), movz(2, 23), SVC, movz(8, 94), SVC,
  ]);
  const options = { ...loaded, elf, argv: [] };
  const seen: bigint[] = [];
  const host = record({ ...memoryHost(), ioctl(_fd, call) { seen.push(call.arg); return call.arg === 23n ? 11 : 0; } });
  using s = await start({ ...options, host });
  expect(s.step()).toEqual({ kind: 'exit', code: 11 });
  const tape = host.tape();
  const reader = replay(tape);
  using again = await start({ ...options, host: reader });
  expect(reader.play(again)).toEqual({ kind: 'exit', code: 11 });
  expect(seen).toEqual([21n, 22n, 23n]);
  const range = tape.entries.find(e => e.kind === 'check');
  if (!range) throw new Error('missing device checks');
  range.hash ^= 1;
  const bad = replay(tape);
  using other = await start({ ...options, host: bad });
  expect(() => bad.play(other)).toThrow(divergence);
});

test('checks a folded range even when resuming from inside it', async ({ loaded }) => {
  const elf = tinyElf([movz(16, 16), 0xf2d00010, movz(0, 5), 0xd63f0200, 0xf1000400, 0x54ffffc1, movz(8, 94), SVC]);
  const options = { ...loaded, elf, argv: [], hostcallRegionSize: 4096 };
  const host = record(memoryHost());
  using s = await start({ ...options, host });
  for (let i = 5; i; i--) {
    expect(s.step().kind).toBe('hostcall');
    expect(s.hostcall()!.state!.x(0)).toBe(BigInt(i));
  }
  expect(s.step()).toEqual({ kind: 'exit', code: 0 });
  const tape = host.tape();
  const reader = replay(tape);
  using middle = await reader.seekTo(options, { step: 3 });
  expect(middle.hostcall()!.state!.x(0)).toBe(3n);
  const checkpoint = reader.checkpoint(middle);
  const { instructions, pc } = checkpoint;
  using parked = await reader.seekTo(options, { instructions, pc });
  expect(parked.hostcall()!.state!.x(0)).toBe(3n);
  using later = await reader.seekTo(options, { step: 5 }, [checkpoint]);
  expect(later.hostcall()!.state!.x(0)).toBe(1n);
  expect(reader.play(later)).toEqual({ kind: 'exit', code: 0 });
  const range = tape.entries.find(e => e.kind === 'step' && e.count === 5);
  if (range?.kind !== 'step' || range.hash === undefined) throw new Error('missing hostcall range');
  range.hash ^= 1;
  const bad = replay(tape);
  using before = await bad.seekTo(options, { step: 2 });
  await expect(bad.seekTo(options, { step: 5 }, [bad.checkpoint(before)])).rejects.toThrow(divergence);
});

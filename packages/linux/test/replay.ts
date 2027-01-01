import { createHash } from 'node:crypto';
import { Profile } from 'pprof-format';
import { expect } from 'vitest';
import { decodeTape, encodeTape, record, replay, restore, start, type ReplayCheckpoint, type ReplayTarget, type CompiledCodeOptions, type Session } from '@armuser/linux';
import { terminal, withDevices } from '@armuser/linux/devices';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { REPLAY } from './step_guests.ts';

export function state(session: Session): { instructions: number; core: string } {
  const profile = Profile.decode(session.profile({ raw: true })!);
  const instructions = profile.sample.reduce((n, sample) => n + Number(sample.value[0]), 0);
  const hash = createHash('sha256');
  let at = 0;
  const end = session.writeCore(100, (offset, bytes) => {
    hash.update(Buffer.alloc(Number(offset) - at));
    hash.update(bytes);
    at = Number(offset) + bytes.length;
  });
  hash.update(Buffer.alloc(Number(end) - at));
  return { instructions, core: hash.digest('hex') };
}

type Engine = { module: Uint8Array } & CompiledCodeOptions;

function compiled(s: Session, engine: Engine): void {
  if (engine.jit || engine.aot) expect(s.jitStats().insns).toBeGreaterThan(0);
  if (engine.aot) expect(s.jitStats().aotMatches).toBeGreaterThan(0);
}

export async function roundTrip(source: Engine, targets: Engine[]): Promise<void> {
  const fs = new MemoryFs(), out: Buffer[] = [];
  fs.add('/file', 'file', { bytes: Buffer.from('disk') });
  let changed = false;
  const device = terminal({ output() {}, signal() {}, changed() {} });
  const live = withDevices(memoryHost({
    fs,
    random: (b) => b.fill(changed ? 0xff : 0x43),
  }), { streams: device });
  const clock = live.clock;
  live.clock = (id) => id === 0 ? 12_000_000_034n : clock(id);
  const write = live.write;
  live.write = (fd, bytes) => { out.push(Buffer.from(bytes)); return write(fd, bytes); };
  const options = { elf: REPLAY, argv: ['guest'], env: ['A=B'], profilePeriod: 1_000_000 };
  const host = record(live);
  const tty = host.terminal(device);
  using session = await start({ ...options, ...source, host });
  expect(session.step(4097)).toEqual({ kind: 'yield' });
  session.notify();
  expect(session.step()).toMatchObject({ kind: 'wait' });
  tty.input(Buffer.from('red\n'));
  session.notify();
  expect(session.step()).toMatchObject({ kind: 'wait' });
  tty.resize(103, 41);
  tty.advance(5);
  expect(session.sendSignal('SIGWINCH')).toBe(true);
  tty.input(Buffer.from('blue\n'));
  expect(session.step()).toEqual({ kind: 'exit', code: 0 });
  compiled(session, source);
  const first = state(session);
  expect(first.instructions).toBeGreaterThan(0);
  const time = Buffer.alloc(16);
  time.writeBigInt64LE(12n);
  time.writeBigInt64LE(34n, 8);
  const expected = Buffer.concat([time, Buffer.from('CCCCdiskred\nblue\n'), Buffer.from([41, 0, 103, 0, 0, 0, 0, 0])]);
  expect(Buffer.concat(out)).toEqual(expected);

  const tape = await decodeTape(encodeTape(structuredClone(host.tape())));
  expect(tape.entries.at(-1)).toMatchObject({ kind: 'end', instructions: BigInt(first.instructions) });
  expect(tape.entries.find((e) => e.kind === 'notify')).toMatchObject({ step: 1, instructions: 4097n, pc: 0x40007cn });
  changed = true;
  live.read = () => -5;
  live.open = () => -2;
  live.clock = () => 0n;
  tty.resize(1, 1);
  tty.input(Buffer.from('other\n'));
  for (const target of targets) {
    const played: Buffer[] = [];
    const reader = replay(tape);
    const drop = reader.write;
    reader.write = (fd, bytes) => { played.push(Buffer.from(bytes)); return drop(fd, bytes); };
    using again = await start({ ...options, ...target, host: reader });
    expect(reader.play(again)).toEqual({ kind: 'exit', code: 0 });
    expect(Buffer.concat(played)).toEqual(expected);
    expect(Buffer.concat(out)).toEqual(expected);
    expect(state(again)).toEqual(first);
    compiled(again, target);
  }
}

export async function seekReplay(engine: Engine): Promise<void> {
  const options = { ...engine, elf: REPLAY, argv: ['guest'], profilePeriod: 1_000_000 };
  const recordTo = async (budget: number) => {
    const writer = record(memoryHost({ random: b => b.fill(37) }));
    using session = await start({ ...options, host: writer });
    expect(session.step(4097)).toEqual({ kind: 'yield' });
    if (budget) expect(session.step(budget)).toEqual({ kind: 'yield' });
    return writer.tape();
  };
  // A core dump reads the clock. Inspect a separate copy so that the inspection consumes no tape entries.
  const inspect = async (session: Session) => {
    using copy = await restore({ ...engine, host: memoryHost(), snapshot: session.snapshot() });
    return state(copy);
  };
  const straight = async (budget: number) => {
    const reader = replay(await recordTo(budget));
    using session = await start({ ...options, host: reader });
    expect(reader.play(session)).toEqual({ kind: 'yield' });
    compiled(session, engine);
    return inspect(session);
  };
  const tape = await recordTo(120000);
  const reader = replay(await decodeTape(encodeTape(tape)));
  const entry = tape.entries.findIndex(e => e.kind === 'host' && e.name === 'write');
  // The first write follows clock_gettime. Each syscall adds 1024 to the step charge.
  const cases: [ReplayTarget, number, bigint][] = [
    [{ step: 1 }, 0, 4097n],
    [{ instructions: 8193n, pc: 0x40007cn }, 8193 - 4097, 8193n],
    [{ entry }, 120011 - 4097 + 1024, 120011n],
    [{ instructions: 120013n, pc: 0x4000b4n }, 120013 - 4097 + 2048, 120013n],
    [{ step: 2 }, 120000, 120021n],
  ];
  const expected = [];
  for (const [, budget] of cases) expected.push(await straight(budget));
  const saved: ReplayCheckpoint[] = [];
  for (const i of [0, 1, 2, 3, 4, 2, 1, 0, 3, 4]) {
    const [target, , count] = cases[i];
    for (const checkpoints of [[], saved]) {
      using s = await reader.seekTo(options, target, checkpoints);
      expect(await inspect(s)).toEqual(expected[i]);
      const checkpoint = reader.checkpoint(s, { previous: checkpoints[0] });
      expect(checkpoint.instructions).toBe(count);
      if (checkpoints === saved && saved.length === i) {
        if (saved.length) expect(checkpoint.bytes).toBeLessThan(saved.at(-1)!.bytes);
        saved.unshift(checkpoint);
      }
      expect(reader.play(s)).toEqual({ kind: 'yield' });
      expect(await inspect(s)).toEqual(expected[4]);
    }
  }
  saved.splice(1, 2);
  for (const i of [4, 1, 3, 4]) {
    using s = await reader.seekTo(options, cases[i][0], saved);
    expect(await inspect(s)).toEqual(expected[i]);
  }
  using copy = await restore({ ...engine, host: memoryHost(), snapshot: saved[0].snapshot });
  expect(state(copy)).toEqual(expected[4]);
  await expect(reader.seekTo(options, { instructions: 8193n, pc: 0n })).rejects.toMatchObject({ code: 'ERR_ARMUSER_DIVERGENCE' });
}

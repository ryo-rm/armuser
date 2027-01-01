import { createHash } from 'node:crypto';
import { Profile } from 'pprof-format';
import { expect } from 'vitest';
import { decodeTape, encodeTape, record, replay, start, type CompiledCodeOptions, type Session } from '@armuser/linux';
import { terminal, withDevices } from '@armuser/linux/devices';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { REPLAY } from './step_guests.ts';

function state(session: Session) {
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

  const tape = decodeTape(encodeTape(structuredClone(host.tape())));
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

import fs from 'node:fs';
import path from 'node:path';
import { Worker } from 'node:worker_threads';
import { Profile, type Sample } from 'pprof-format';
import { describe, expect } from 'vitest';
import { drive, start } from '@armuser/linux';
import * as diagnostics from '@armuser/linux/diagnostics';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { linuxTest as base } from './fixtures.ts';

const test = base
  .extend('assemble', ({ llvmBin, runChild, tempDir }) => async (name: string, body: string, buildId?: string) => {
    const file = path.join(tempDir, name);
    await runChild(path.join(llvmBin, 'clang'), ['--target=aarch64-linux-gnu', '-x', 'assembler', '-c', '-', '-o', file + '.o'],
      { input: '.text\n.global _start\n_start:\n' + body });
    await runChild(path.join(llvmBin, 'lld'), ['-flavor', 'gnu', '-static', ...(buildId ? ['--build-id=0x' + buildId] : []), '-o', file, file + '.o']);
    return fs.readFileSync(file);
  })
  .extend('workers', ({ onTestFinished }) => {
    const workers: Worker[] = [];
    onTestFinished(async () => { await Promise.all(workers.map((w) => w.terminate())); });
    for (let i = 0; i < 2; ++i) workers.push(new Worker(new URL(import.meta.resolve('@armuser/linux/worker'))));
    return workers;
  });

function label(profile: Profile, sample: Sample, key: string) {
  return sample.label.find((l) => profile.stringTable.strings[Number(l.key)] === key);
}

const COMPUTE_MS = 60000;
async function threadsProfile(module: WebAssembly.Module, threads: Uint8Array, raw: boolean): Promise<Uint8Array> {
  using session = await start({ module, elf: threads, argv: ['threads', 'compute'], host: memoryHost(), profilePeriod: 10007 });
  expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  return session.profile({ raw })!;
}

function byFunction(profile: Profile) {
  const strings = profile.stringTable.strings;
  const locations = new Map(profile.location.map((l) => [BigInt(l.id), l]));
  const functions = new Map(profile.function.map((fn) => [BigInt(fn.id), strings[Number(fn.name)]!]));
  const names = new Map<string, bigint>();
  for (const sample of profile.sample) {
    const line = locations.get(BigInt(sample.locationId[0]!))!.line[0];
    const leaf = line ? functions.get(BigInt(line.functionId))! : '(none)';
    names.set(leaf, (names.get(leaf) ?? 0n) + BigInt(sample.value[0]!));
  }
  const mapped = new Map(profile.mapping.map((m) => [strings[Number(m.filename)], m.hasFunctions]));
  return { names, mapped };
}

describe('the names of a profile', () => {
  test('come from the symbol table of the program: the threads guest spends its instructions in compute', { timeout: COMPUTE_MS }, async ({ module, threads }) => {
    const profile = Profile.decode(await threadsProfile(module, threads, false));
    expect(profile.stringTable.strings[0]).toBe('');
    const idsOf = (records: { id: number | bigint }[]) => {
      const ids = new Set(records.map((r) => BigInt(r.id)));
      expect(ids.size).toBe(records.length);
      expect(ids).not.toContain(0n);
      return ids;
    };
    const maps = idsOf(profile.mapping), locations = idsOf(profile.location), functions = idsOf(profile.function);
    for (const loc of profile.location) {
      if (BigInt(loc.mappingId) !== 0n) expect(maps).toContain(BigInt(loc.mappingId));
      for (const line of loc.line) expect(functions).toContain(BigInt(line.functionId));
    }
    for (const sample of profile.sample) {
      expect(sample.value).toHaveLength(profile.sampleType.length);
      for (const id of sample.locationId) expect(locations).toContain(BigInt(id));
    }
    const { names, mapped } = byFunction(profile);
    const total = [...names.values()].reduce((a, b) => a + b, 0n);
    expect(names.get('compute')! * 100n / total, 'percent of the instructions in compute').toBeGreaterThanOrEqual(99n);
    expect(mapped.get('threads'), 'has_functions of the program').toBe(true);
  });

  test('are absent with raw', { timeout: COMPUTE_MS }, async ({ module, threads }) => {
    expect(Profile.decode(await threadsProfile(module, threads, true)).function).toEqual([]);
  });

  test('of a stripped file are the file and the offset', { timeout: COMPUTE_MS }, async ({ module, threads, tempDir, runChild, llvmBin, threadsPath }) => {
    const stripped = path.join(tempDir, 'threads');
    await runChild(path.join(llvmBin, 'llvm-strip'), ['--strip-all', threadsPath, '-o', stripped]);
    const named = diagnostics.symbolizeProfile(await threadsProfile(module, threads, true), (p) => (p === 'threads' ? new Uint8Array(fs.readFileSync(stripped)) : null));
    const { names, mapped } = byFunction(Profile.decode(named));
    expect([...names.keys()].every((n) => /^threads\+0x[0-9a-f]+$/.test(n)), [...names.keys()].join(' ')).toBe(true);
    expect(mapped.get('threads'), 'has_functions of the program').toBe(false);
  });
});

describe('the profile of the touch guest', () => {
  test('is null for a run without profilePeriod', async ({ loaded, touch }) => {
    using session = await start({ ...loaded, elf: touch, argv: ['touch'], host: memoryHost() });
    await drive(session);
    expect(session.profile()).toBeNull();
  });

  test('holds its instructions by function, its system calls by name, and the mapping of the program', async ({ loaded, touch }) => {
    const host = memoryHost({ stdin: new TextEncoder().encode('hello') });
    using session = await start({ ...loaded, elf: touch, argv: ['touch'], host, profilePeriod: 50 });
    await drive(session);
    const profile = Profile.decode(session.profile({ raw: true })!);
    const strings = profile.stringTable.strings;
    expect(profile.sampleType.map((t) => [strings[Number(t.type)], strings[Number(t.unit)]])).toEqual([
      ['instructions', 'count'], ['cpu', 'nanoseconds'], ['syscalls', 'count'], ['syscall', 'nanoseconds'],
    ]);
    expect(strings[Number(profile.periodType!.type)]).toBe('instructions');
    expect(strings[Number(profile.defaultSampleType)]).toBe('instructions');
    expect(BigInt(profile.period)).toBe(50n);
    expect(profile.comment).toEqual([]);
    expect(profile.mapping.map((m) => strings[Number(m.filename)])).toContain('touch');
    const where = new Map(profile.location.map((l) => [BigInt(l.id), Number(l.address)]));
    const symbolize = diagnostics.symbolizer(session.memoryReport(), (p) => p === 'touch' ? touch : null);
    let instructions = 0n, inMain = 0n, calls = 0n;
    const names = new Set<string>();
    for (const sample of profile.sample) {
      const values = sample.value.map(BigInt);
      instructions += values[0]!;
      calls += values[2]!;
      if (sample.locationId.some((id) => symbolize(where.get(BigInt(id))!) === 'main')) inMain += values[0]!;
      const syscall = label(profile, sample, 'syscall');
      if (syscall) names.add(strings[Number(syscall.str)]!);
    }
    expect(instructions).toBeGreaterThan(0n);
    expect(inMain, 'samples whose chain reaches main').toBeGreaterThan(0n);
    expect(calls).toBeGreaterThan(0n);
    expect(names).toContain('exit_group');
  });
});

const exit = [movz(0, 0), movz(8, 94), SVC];
const raw = { raw: true };

test('test_the_instructions_of_a_profile_add_up_to_those_the_run_ran', async ({ loaded }) => {
  const iterations = 65001;
  const code = [movz(0, iterations), 0xf1000400, 0x54ffffe1, ...exit];
  for (const exactBudget of [false, true]) {
    for (const profilePeriod of [1, 997, 10007, 1000000]) {
      using session = await start({ ...loaded, exactBudget, profilePeriod, elf: tinyElf(code), argv: ['guest'], host: memoryHost() });
      let total = 0n, windows = 0, steps = 0;
      const syscalls: bigint[] = [];
      for (;;) {
        const outcome = session.step(3001);
        if (++steps % 7 !== 0 && outcome.kind === 'yield') continue;
        const window = Profile.decode(session.profile({ raw: true, clear: true })!);
        windows++;
        for (const sample of window.sample) {
          const leaf = window.location.find((l) => BigInt(l.id) === BigInt(sample.locationId[0]!))!;
          const map = window.mapping.find((m) => BigInt(m.id) === BigInt(leaf.mappingId))!;
          expect(window.stringTable.strings[Number(map.filename)]).toBe('guest');
          total += BigInt(sample.value[0]!);
          if (label(window, sample, 'syscall')) syscalls.push(BigInt(leaf.address));
        }
        if (outcome.kind === 'yield') continue;
        expect(outcome).toEqual({ kind: 'exit', code: 0 });
        break;
      }
      expect(windows).toBeGreaterThan(2);
      expect(total).toBe(BigInt(2 * iterations + code.length - 2));
      expect(syscalls).toEqual([0x400078n + 4n * BigInt(code.length - 1)]);
      const cleared = Profile.decode(session.profile(raw)!);
      expect([cleared.sample, cleared.location, cleared.mapping, cleared.comment]).toEqual([[], [], [], []]);
      expect(cleared.sampleType).toHaveLength(4);
      expect(BigInt(cleared.period)).toBe(BigInt(profilePeriod));
    }
  }
});

test('test_the_profile_of_a_run_holds_at_most_its_limit', async ({ loaded }) => {
  const count = 5000;
  const again = 0x54000001 | ((-count - 1) & 0x7ffff) << 5; // b.ne back to the first nop
  const elf = tinyElf([movz(1, 2), ...Array<number>(count).fill(0xd503201f), 0xf1000421, again, ...exit]);
  for (const profileLimitBytes of [2048, 65536]) {
    using session = await start({ ...loaded, elf, argv: ['guest'], host: memoryHost(), profilePeriod: 1, exactBudget: true, profileLimitBytes });
    const drops = (p: Profile): bigint => {
      expect(p.comment).toHaveLength(1);
      const comment = p.stringTable.strings[Number(p.comment[0])]!;
      expect(p.stringTable.strings.filter((s) => s.includes('dropped'))).toEqual([comment]);
      const n = BigInt(comment.split(' ')[0]!);
      expect(comment).toBe(`${n} samples dropped: the profile reached its limit of ${profileLimitBytes} bytes`);
      return n;
    };
    expect(session.step(2000).kind).toBe('yield');
    const first = Profile.decode(session.profile(raw)!);
    const before = drops(first);
    expect(before).toBeGreaterThan(0n);
    expect(BigInt(first.sample.length) + before).toBe(2000n);
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    const bytes = session.profile(raw)!;
    expect(session.profile(raw)).toEqual(bytes);
    const last = Profile.decode(bytes);
    const after = drops(last);
    expect(after).toBeGreaterThan(before);
    expect(last.sample.length).toBe(first.sample.length);
    if (profileLimitBytes === 65536) expect(last.sample.some((s) => BigInt(s.value[0]!) === 2n)).toBe(true);
    expect(last.sample.reduce((n, s) => n + BigInt(s.value[0]!) + BigInt(s.value[2]!), after)).toBe(BigInt(1 + 2 * (count + 2) + exit.length + 1));
  }
});

const exitGroup = 'mov x0, #0\nmov x8, #94\nsvc #0\n';
const execPath = 'mov x1, #0\nmov x2, #0\nmov x8, #221\nsvc #0\n';
const loop = `
  ldr x0, =300000
hot:
  subs x0, x0, #1
  b.ne hot
`;

function leaves(p: Profile) {
  const locations = new Map(p.location.map((l) => [BigInt(l.id), l]));
  const mappings = new Map(p.mapping.map((m) => [BigInt(m.id), m]));
  return p.sample.map((s) => {
    const loc = locations.get(BigInt(s.locationId[0]!))!;
    return { pc: BigInt(loc.address), mapping: mappings.get(BigInt(loc.mappingId)), instructions: BigInt(s.value[0]!) };
  });
}

test('test_the_mappings_of_a_program_carry_its_build_id', async ({ loaded, assemble }) => {
  const first = await assemble('first', loop + 'adr x0, path\n' + execPath + 'path: .asciz "/p"\n', 'abcdef01');
  const next = await assemble('next', loop + exitGroup, '12345678');
  const files = new MemoryFs();
  files.add('/p', 'file', { bytes: next, mode: 0o755 });
  using session = await start({ ...loaded, elf: first, argv: ['/p'], host: memoryHost({ fs: files }), profilePeriod: 1009 });
  expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  const p = Profile.decode(session.profile(raw)!);
  const byId = new Map<string, bigint>();
  for (const { mapping, instructions } of leaves(p)) {
    expect(p.stringTable.strings[Number(mapping!.filename)]).toBe('/p');
    const id = p.stringTable.strings[Number(mapping!.buildId)]!;
    byId.set(id, (byId.get(id) ?? 0n) + instructions);
  }
  expect([...byId.keys()].sort()).toEqual(['12345678', 'abcdef01']);
  for (const n of byId.values()) expect(n).toBeGreaterThan(599000n);
});

const waitChild = 'mov x0, #-1\nmov x1, #0\nmov x2, #0\nmov x3, #0\nmov x8, #260\nsvc #0\n';

test('test_the_samples_of_each_program_of_a_run_carry_its_own_file', async ({ loaded, assemble }) => {
  const sh = await assemble('sh', `
    mov x0, #17
    mov x1, #0
    mov x2, #0
    mov x3, #0
    mov x4, #0
    mov x8, #220
    svc #0
    adr x1, a
    adr x2, b
    cmp x0, #0
    csel x0, x1, x2, eq
    ${execPath}
    a: .asciz "/a"
    b: .asciz "/b"
  `);
  const a = await assemble('a', loop + exitGroup);
  const b = await assemble('b', '.rept 16\nnop\n.endr\n' + loop + waitChild + exitGroup);
  const files = new MemoryFs();
  files.add('/a', 'file', { bytes: a, mode: 0o755 });
  files.add('/b', 'file', { bytes: b, mode: 0o755 });
  using session = await start({ ...loaded, elf: sh, argv: ['sh'], host: memoryHost({ fs: files }), profilePeriod: 1009 });
  expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  const p = Profile.decode(session.profile(raw)!);
  const samples = leaves(p);
  for (const [file, elf] of [['/a', a], ['/b', b]] as const) {
    const hot = BigInt(diagnostics.elfSymbols(elf)!.symbols.find((s) => s[2] === 'hot')![0]);
    let own = 0n, shell = 0n;
    for (const { pc, instructions, mapping } of samples) {
      if (pc < hot || pc >= hot + 12n) continue;
      const name = p.stringTable.strings[Number(mapping!.filename)];
      if (name === 'sh') shell += instructions;
      else { expect(name).toBe(file); own += instructions; }
    }
    expect(own).toBeGreaterThan(599000n);
    expect(shell).toBeLessThan(100n);
  }
});

test('test_a_sample_takes_the_mapping_that_held_its_address_when_it_was_taken', async ({ loaded, assemble }) => {
  const elf = await assemble('remap', `
    adr x19, a
    mov x20, #0x2000000
    bl mapped
    adr x19, b
    add x20, x20, #64
    bl mapped
    ${exitGroup}
  mapped:
    mov x21, x30
    mov x0, #-100
    mov x1, x19
    mov x2, #0
    mov x8, #56
    svc #0
    mov x4, x0
    mov x0, #0x2000000
    mov x1, #4096
    mov x2, #5
    mov x3, #0x12
    mov x5, #0
    mov x8, #222
    svc #0
    ldr x0, =300000
    blr x20
    mov x0, #0x2000000
    mov x1, #4096
    mov x8, #215
    svc #0
    ret x21
  a: .asciz "/A"
  b: .asciz "/B"
  `);
  const files = new MemoryFs();
  const body = [0xf1000400, 0x54ffffe1, 0xd65f03c0]; // subs x0, x0, #1; b.ne .-4; ret
  for (const [name, pad] of [['/A', 0], ['/B', 16]] as const) {
    files.add(name, 'file', { bytes: tinyElf([...Array<number>(pad).fill(0xd503201f), ...body]).subarray(120) });
  }
  using session = await start({ ...loaded, elf, argv: ['remap'], host: memoryHost({ fs: files }), profilePeriod: 1009 });
  expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  const p = Profile.decode(session.profile(raw)!);
  const samples = leaves(p);
  for (const [name, start] of [['/A', 0x2000000n], ['/B', 0x2000040n]] as const) {
    let total = 0n;
    for (const { pc, instructions, mapping } of samples) {
      if (pc < start || pc >= start + 12n) continue;
      expect(p.stringTable.strings[Number(mapping!.filename)]).toBe(name);
      total += instructions;
    }
    expect(total).toBeGreaterThan(599000n);
  }
});

const spread = test.extend('spreadGuest', ({ assemble }) => assemble('spread', `
  mov x19, #0
spawn:
  adr x1, stacks
  add x1, x1, x19, lsl #12
  add x1, x1, #4096
  adr x2, tids
  add x2, x2, x19, lsl #2
  mov x4, x2
  mov x3, #0
  ldr x0, =0x3d0f00
  mov x8, #220
  svc #0
  cbz x0, work
  add x19, x19, #1
  cmp x19, #2
  b.ne spawn
work:
  ldr x0, =300000
  bl f
after_f:
  ldr x0, =100000
  bl g
  cmp x19, #2
  b.eq join
  mov x0, #0
  mov x8, #93
  svc #0
join:
  adr x20, tids
join_thread:
  ldr w2, [x20]
  cbz w2, joined
  mov x0, x20
  mov x1, #0
  mov x3, #0
  mov x8, #98
  svc #0
  b join_thread
joined:
  add x20, x20, #4
  subs x19, x19, #1
  b.ne join_thread
  ${exitGroup}
  .macro loop_function name
  .type \\name,%function
\\name:
  stp x29, x30, [sp, #-16]!
  mov x29, sp
1:
  subs x0, x0, #1
  b.ne 1b
  ldp x29, x30, [sp], #16
  ret
  .size \\name, . - \\name
  .endm
  loop_function f
  loop_function g
  .bss
  .balign 16
stacks: .skip 8192
tids:   .skip 8
`));

function expectSpread(p: Profile, elf: Uint8Array): void {
  const symbols = diagnostics.elfSymbols(elf)!.symbols;
  const address = (name: string) => BigInt(symbols.find((s) => s[2] === name)![0]);
  const f = address('f'), g = address('g'), afterF = address('after_f');
  const locations = new Map(p.location.map((l) => [BigInt(l.id), l]));
  const calls = new Map<string, bigint>();
  const period = BigInt(p.period);
  expect(period).toBe(10007n);
  for (const tid of [100n, 101n, 102n]) {
    let total = 0n, cpu = 0n, inF = 0n, inG = 0n, chained = false;
    for (const sample of p.sample) {
      if (BigInt(label(p, sample, 'tid')!.num) !== tid) continue;
      const leaf = locations.get(BigInt(sample.locationId[0]!))!;
      const pc = BigInt(leaf.address);
      const [instructions, ns, count] = sample.value.map(BigInt);
      total += instructions!;
      cpu += ns!;
      if (pc >= f && pc < f + 24n) inF += instructions!;
      if (pc >= g && pc < g + 24n) inG += instructions!;
      if (pc >= f + 8n && pc < f + 16n) {
        const caller = locations.get(BigInt(sample.locationId[1]!))!;
        expect(BigInt(caller.address)).toBe(afterF - 1n);
        const m = p.mapping.find((m) => BigInt(m.id) === BigInt(leaf.mappingId))!;
        expect(pc).toBeGreaterThanOrEqual(BigInt(m.memoryStart));
        expect(pc).toBeLessThan(BigInt(m.memoryLimit));
        chained = true;
      }
      const syscall = label(p, sample, 'syscall');
      if (syscall) {
        const name = p.stringTable.strings[Number(syscall.str)]!;
        calls.set(name, (calls.get(name) ?? 0n) + count!);
        expect(instructions).toBe(0n);
      }
    }
    expect(total).toBeGreaterThan(800000n);
    expect(total).toBeLessThanOrEqual(800200n);
    expect(cpu).toBeGreaterThan(0n);
    expect(inF).toBeGreaterThanOrEqual(600000n - 2n * period);
    expect(inF).toBeLessThanOrEqual(600000n + 2n * period);
    expect(inG).toBeGreaterThanOrEqual(200000n - 2n * period);
    expect(inG).toBeLessThanOrEqual(200000n + 2n * period);
    expect(chained).toBe(true);
  }
  expect([calls.get('clone'), calls.get('exit'), calls.get('exit_group')]).toEqual([2n, 2n, 1n]);
}

spread('test_a_profile_of_a_run_attributes_the_instructions_of_each_thread_to_its_functions', async ({ loaded, spreadGuest: elf }) => {
  for (const exactBudget of [false, true]) {
    using session = await start({ ...loaded, elf, argv: ['spread'], host: memoryHost(), profilePeriod: 10007, exactBudget });
    let outcome = session.step(50000);
    while (outcome.kind === 'yield') outcome = session.step(50000);
    expect(outcome).toEqual({ kind: 'exit', code: 0 });
    expectSpread(Profile.decode(session.profile(raw)!), elf);
  }
});

spread('test_a_profile_of_a_run_on_workers_attributes_the_instructions_of_each_thread_to_its_functions', async ({ sharedLinux, spreadGuest: elf, workers }) => {
  using session = await start({ ...sharedLinux, elf, argv: ['spread'], host: memoryHost(), profilePeriod: 10007 });
  await session.attachWorkers(workers);
  expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  await session.detachWorkers();
  expectSpread(Profile.decode(session.profile(raw)!), elf);
});

test('test_a_profile_holds_what_a_thread_on_a_worker_ran_when_the_program_ends_or_is_replaced', async ({ assemble, sharedLinux, threadsCores, workers, skip }) => {
  const files = new MemoryFs();
  files.add('/a', 'file', { bytes: tinyElf(exit), mode: 0o755 });
  for (const exec of [false, true]) {
    const elf = await assemble('cut', `
      mov x0, #0xf00
      movk x0, #1, lsl #16
      mov x1, #0
      mov x8, #220
      svc #0
      cbnz x0, parent
      b child
    parent:
      adrp x9, ready
      add x9, x9, :lo12:ready
    wait:
      ldr x2, [x9]
      cbz x2, wait
      ${exec ? 'adr x0, path\n' + execPath : ''}
      ${exitGroup}
    path: .asciz "/a"
    .balign 4
    child:
      adrp x9, ready
      add x9, x9, :lo12:ready
      mov x10, #1
      str x10, [x9]
    nops:
      .fill 0xc0000, 4, 0xd503201f
    nops_end:
      mov x0, #0
      mov x8, #93
      svc #0
    .bss
    .balign 8
    ready: .skip 8
    `);
    using session = await start({ ...sharedLinux, elf, argv: ['cut'], host: memoryHost({ fs: files }), profilePeriod: 2 ** 40 });
    await session.attachWorkers(workers);
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    await session.detachWorkers();
    const p = Profile.decode(session.profile(raw)!);
    const samples = p.sample.filter((s) => BigInt(label(p, s, 'tid')!.num) === 101n && BigInt(s.value[0]!) !== 0n);
    expect(samples).toHaveLength(1);
    const s = samples[0]!;
    const pc = BigInt(p.location.find((l) => BigInt(l.id) === BigInt(s.locationId[0]!))!.address);
    const symbols = diagnostics.elfSymbols(elf)!.symbols;
    const addr = (name: string) => BigInt(symbols.find((s) => s[2] === name)![0]);
    expect(BigInt(s.value[0]!)).toBe(2n + (pc - addr('child')) / 4n);
    expect(BigInt(s.value[1]!)).toBeGreaterThan(0n);
    if (threadsCores >= 3) {
      expect(pc).toBeGreaterThan(addr('nops'));
      expect(pc).toBeLessThan(addr('nops_end'));
    }
  }
  skip(threadsCores < 3, 'Checking the sampled instruction range needs three cores');
});

test.for([64, 2 ** 32])('rejects a profile limit of %i bytes on wasm32', async (profileLimitBytes, { loaded, touch }) => {
  await expect(start({ ...loaded, elf: touch, argv: ['touch'], host: memoryHost(), profilePeriod: 1, profileLimitBytes })).rejects.toThrow(RangeError);
});

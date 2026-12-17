// A cpu through the loader: a run to each kind of event, and its state.
import { describe, expect, vi } from 'vitest';
import type { Cpu, Engine } from '@armuser/core';
import { B_SELF } from '../../../tests/support/guest.ts';
import { test } from '../../../tests/support/fixtures.ts';
import { ADD_X0_X1_3, CODE, LDR_X0_X1, RWX, SVC_123, UDF, words } from './module.ts';

function mappedCpu(engine: Engine): Cpu {
  engine.mapDirect(CODE, 4096n, RWX);
  const cpu = engine.newCpu();
  cpu.state.pc = CODE;
  return cpu;
}

const dead = { name: 'ArmuserError', code: 'ERR_ARMUSER_STATE' };
const keys = (event: object) => Object.keys(event).sort();

describe('a run', () => {
  test('ends at a system call with the event { kind: "syscall", imm }, the registers written and the pc after the svc', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    cpu.state.setX(1, 10n);
    expect(cpu.run()).toEqual({ kind: 'syscall', imm: 0x123 });
    expect([cpu.state.x(0), cpu.state.pc]).toEqual([13n, CODE + 8n]);
  });

  test('a load from an unmapped page is a fault that names the address, the size and the instruction, which has not run', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(LDR_X0_X1, SVC_123));
    cpu.state.setX(1, 0x10000n);
    expect(cpu.run()).toEqual({ kind: 'fault', fault: 'read', protection: false, addr: 0x10000n, size: 8, insn: LDR_X0_X1 });
    expect(cpu.state.pc).toBe(CODE);
  });

  test('after the page is mapped the next run repeats the instruction', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(LDR_X0_X1, SVC_123));
    cpu.state.setX(1, 0x10000n);
    cpu.run();
    engine.map(0x10000n, 4096n, { read: true, write: true });
    engine.write(0x10000n, new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]));
    expect(cpu.run()).toEqual({ kind: 'syscall', imm: 0x123 });
    expect(cpu.state.x(0)).toBe(0x0807060504030201n);
  });

  test('an exact budget ends it with { kind: "yield", reason: "budget" }', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(B_SELF));
    expect(cpu.run({ budget: 100n, exact: true })).toEqual({ kind: 'yield', reason: 'budget' });
  });

  test('a stop request ends the next run with { kind: "yield", reason: "stop-request" }', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(B_SELF));
    cpu.requestStop();
    expect(cpu.run()).toEqual({ kind: 'yield', reason: 'stop-request' });
  });

  test('a breakpoint stops it before the fetch of the address', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    engine.setBreakpoints([CODE + 4n]);
    expect(cpu.run()).toEqual({ kind: 'breakpoint', addr: CODE + 4n });
    expect(cpu.state.pc).toBe(CODE + 4n);
  });

  test('the empty list clears the breakpoints', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    engine.setBreakpoints([CODE + 4n]);
    engine.setBreakpoints([]);
    expect(cpu.run()).toEqual({ kind: 'syscall', imm: 0x123 });
  });

  test('an instruction the core does not know is a fault of kind undefined, and the text of the event names it', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(UDF));
    expect(cpu.run()).toMatchObject({ kind: 'fault', fault: 'undefined' });
    expect(cpu.eventText()).not.toBe('');
  });

  test('a branch into the hostcall region is { kind: "hostcall", addr }, and the pc is x30', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.setHostcallRegion(0x500000n, 0x1000n);
    cpu.state.pc = 0x500000n;
    cpu.state.setX(30, CODE);
    expect(cpu.run()).toEqual({ kind: 'hostcall', addr: 0x500000n });
    expect(cpu.state.pc).toBe(CODE);
  });

  test('with blockEvents it ends after each block with { kind: "block", addr, size }', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    expect(cpu.run({ blockEvents: true })).toEqual({ kind: 'block', addr: CODE, size: 8 });
  });
});

// An event is what the C event defines for its kind, under the name of the kind: a union a program narrows on `kind`, with no member of another kind.
describe('an event has the members of its kind and no others', () => {
  test('a system call', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(SVC_123));
    expect(keys(cpu.run())).toEqual(['imm', 'kind']);
  });

  test('a fault', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    cpu.state.pc = 0x7f00n;
    expect(keys(cpu.run())).toEqual(['addr', 'fault', 'insn', 'kind', 'protection', 'size']);
  });

  test('a block', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    engine.write(CODE, words(ADD_X0_X1_3, SVC_123));
    expect(keys(cpu.run({ blockEvents: true }))).toEqual(['addr', 'kind', 'size']);
  });
});

describe('the state of a cpu', () => {
  test('is saved as 1024 bytes', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    expect(cpu.state.save()).toHaveLength(1024);
  });

  test('is restored whole from what was saved', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    cpu.state.setX(5, 77n);
    cpu.state.setV(3, new Uint8Array(16).fill(9));
    const saved = cpu.state.save();
    cpu.state.setX(5, 0n);
    cpu.state.setV(3, new Uint8Array(16));
    cpu.state.restore(saved);
    expect([cpu.state.x(5), [...cpu.state.v(3)]]).toEqual([77n, new Array(16).fill(9)]);
  });

  test('holds the last registers: X30 and V31', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    cpu.state.setX(30, 5n);
    cpu.state.setV(31, new Uint8Array(16).fill(1));
    expect([cpu.state.x(30), [...cpu.state.v(31)]]).toEqual([5n, new Array(16).fill(1)]);
  });

  // A number outside the state is no write into the memory of the module.
  describe.each([-1, 31, 200, 1.5, NaN])('X%d', (n) => {
    test('x is a RangeError', ({ core }) => {
      using engine = core.newEngine();
      using cpu = mappedCpu(engine);
      expect(() => cpu.state.x(n)).toThrow(RangeError);
    });
    test('setX is a RangeError', ({ core }) => {
      using engine = core.newEngine();
      using cpu = mappedCpu(engine);
      expect(() => cpu.state.setX(n, 1n)).toThrow(RangeError);
    });
  });

  describe.each([-1, 32, 200, 1.5])('V%d', (n) => {
    test('v is a RangeError', ({ core }) => {
      using engine = core.newEngine();
      using cpu = mappedCpu(engine);
      expect(() => cpu.state.v(n)).toThrow(RangeError);
    });
    test('setV is a RangeError', ({ core }) => {
      using engine = core.newEngine();
      using cpu = mappedCpu(engine);
      expect(() => cpu.state.setV(n, new Uint8Array(16))).toThrow(RangeError);
    });
  });

  test('setV with 17 bytes is a RangeError', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    expect(() => cpu.state.setV(0, new Uint8Array(17))).toThrow(RangeError);
  });

  test('sysregRead of a register the core does not know is a RangeError with a message', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    expect(() => cpu.sysregRead(0xffff)).toThrow(expect.objectContaining({ name: 'RangeError', message: expect.stringMatching(/./) }));
  });
});

// The block of a freed cpu may be another cpu's by then: its state reads and writes nothing.
describe('the state of a freed cpu', () => {
  test.for([
    ['a write of the pc', (state: Cpu['state']) => { state.pc = 0xdeadbeefn; }],
    ['a read of the pc', (state: Cpu['state']) => state.pc],
    ['a read of a register', (state: Cpu['state']) => state.x(0)],
    ['save', (state: Cpu['state']) => state.save()],
  ] as const)('%s throws ERR_ARMUSER_STATE', ([, access], { core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    const state = cpu.state;
    cpu.free();
    expect(() => access(state)).toThrow(expect.objectContaining(dead));
  });

  test('a write through it does not reach the cpu that took its block', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    const state = cpu.state;
    cpu.free();
    using next = engine.newCpu();
    next.state.pc = 0x1000n;
    expect(() => { state.pc = 0xdeadbeefn; }).toThrow(expect.objectContaining(dead));
    expect(next.state.pc).toBe(0x1000n);
  });

  test('the cpus that are left when their engine is freed die with it', ({ core }) => {
    using other = core.newEngine();
    using child = other.newCpu();
    const state = child.state;
    other.free();
    expect(() => state.sp).toThrow(expect.objectContaining(dead));
  });

  test('the engine releases only CPUs that are still live', ({ core }) => {
    using engine = core.newEngine();
    using cpu = mappedCpu(engine);
    cpu.free();
    using repeatedFree = vi.spyOn(cpu, 'free');
    using live = engine.newCpu();
    engine.free();
    expect(repeatedFree).not.toHaveBeenCalled();
    expect(() => live.state.save()).toThrow(expect.objectContaining(dead));
  });
});

test('using releases a CPU at scope exit', ({ core }) => {
  using engine = core.newEngine();
  const run = () => {
    using owned = engine.newCpu();
    return owned;
  };
  const released = run();
  expect(() => released.state.pc).toThrow(expect.objectContaining(dead));
  released[Symbol.dispose]();
  released.free();
});

test('using releases an engine and its CPUs when the block throws', ({ core }) => {
  using owned = core.newEngine();
  using child = owned.newCpu();
  expect(() => {
    using resource = owned;
    expect(resource).toBe(owned);
    throw new Error('end the block');
  }).toThrow('end the block');
  expect(() => child.state.pc).toThrow(expect.objectContaining(dead));
  expect(() => owned.newCpu()).toThrow();
  owned[Symbol.dispose]();
  owned.free();
});

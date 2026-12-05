import type { CpuState } from './core.js';

/** The size in bytes of the registers of a cpu (armu_cpu_state in cpu.h). */
export const STATE_SIZE = 1024;
const u64 = (n: bigint | number): bigint => BigInt.asUintN(64, BigInt(n));

// The number of a register of the state, which is an offset into the memory of the module: one outside the state would read or write past it.
function register(n: number, last: number, name: string): number {
  if (!Number.isInteger(n) || n < 0 || n > last) throw new RangeError(`${name}${n} is no register: ${name}0 to ${name}${last}`);
  return n;
}

/**
 * The registers of a cpu (armu_cpu_state in cpu.h), read and written in place: the one class of both loaders, the core's (core.ts: the state of a cpu
 * between runs) and the Linux layer's (`@armuser/linux` imports it by the name of this package: the state of a thread that is parked in a host call).
 * Registers are `bigint`; pstate, fpcr and fpsr are `number`.
 */
export class CpuStateImpl implements CpuState {
  view: () => DataView;
  #at: number | null;
  #gone: () => Error;
  // view() is a DataView of the memory that holds the state, asked for at each access (a memory that grows has a new buffer), and at is the offset of
  // the state in it. Once the block of the state belongs to something else, kill() makes every access throw what gone() makes.
  constructor(view: () => DataView, at: number, gone: () => Error = () => new Error('the registers of this state are gone')) {
    this.view = view;
    this.#at = at;
    this.#gone = gone;
  }
  get at(): number {
    if (this.#at === null) throw this.#gone();
    return this.#at;
  }
  kill(): void { this.#at = null; }
  x(n: number): bigint { return this.view().getBigUint64(this.at + 8 * register(n, 30, 'X'), true); }
  setX(n: number, value: bigint | number): void { this.view().setBigUint64(this.at + 8 * register(n, 30, 'X'), u64(value), true); }
  get sp(): bigint { return this.view().getBigUint64(this.at + 248, true); }
  set sp(value: bigint | number) { this.view().setBigUint64(this.at + 248, u64(value), true); }
  get pc(): bigint { return this.view().getBigUint64(this.at + 256, true); }
  set pc(value: bigint | number) { this.view().setBigUint64(this.at + 256, u64(value), true); }
  get tpidrEl0(): bigint { return this.view().getBigUint64(this.at + 264, true); }
  set tpidrEl0(value: bigint | number) { this.view().setBigUint64(this.at + 264, u64(value), true); }
  get tpidrroEl0(): bigint { return this.view().getBigUint64(this.at + 272, true); }
  set tpidrroEl0(value: bigint | number) { this.view().setBigUint64(this.at + 272, u64(value), true); }
  get pstate(): number { return this.view().getUint32(this.at + 280, true); }
  set pstate(value: number) { this.view().setUint32(this.at + 280, value >>> 0, true); }
  get fpcr(): number { return this.view().getUint32(this.at + 284, true); }
  set fpcr(value: number) { this.view().setUint32(this.at + 284, value >>> 0, true); }
  get fpsr(): number { return this.view().getUint32(this.at + 288, true); }
  set fpsr(value: number) { this.view().setUint32(this.at + 288, value >>> 0, true); }
  // n bytes of the state, in place.
  span(offset: number, n: number): Uint8Array {
    const at = this.at, v = this.view();
    return new Uint8Array(v.buffer, v.byteOffset + at + offset, n);
  }
  // V0..V31 as 16 little-endian bytes: a copy.
  v(n: number): Uint8Array { return this.span(304 + 16 * register(n, 31, 'V'), 16).slice(); }
  setV(n: number, bytes: Uint8Array): void {
    if (bytes.length !== 16) throw new RangeError('a V register is 16 bytes');
    this.span(304 + 16 * register(n, 31, 'V'), 16).set(bytes);
  }
  // All 1024 bytes, as a copy, for saving a state and restoring it whole (cpu.h: fields added later travel with old callers).
  save(): Uint8Array { return this.span(0, STATE_SIZE).slice(); }
  restore(bytes: Uint8Array): void {
    if (bytes.length !== STATE_SIZE) throw new RangeError(`a state is ${STATE_SIZE} bytes`);
    this.span(0, STATE_SIZE).set(bytes);
  }
}

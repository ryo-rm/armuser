import { vi } from 'vitest';
import { MemoryFs, spawn, type SpawnOptions } from '@armuser/linux/host-memory';
import { B_SELF, SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';

export const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
export const collect = (stream: ReadableStream<Uint8Array>) => new Response(stream).bytes();
export const turn = () => new Promise<void>(resolve => setImmediate(resolve));
export const adr = (rd: number, bytes: number) => (0x10000000 | ((bytes >> 2) << 5) | rd) >>> 0;
export const SUB_X1_SP_4096 = 0xd14007e1;   // sub x1, sp, #1, lsl #12: a buffer below the stack pointer
const MOV_X2_X0 = 0xaa0003e2;
const MOVN_X0_99 = (0x92800000 | (99 << 5)) >>> 0;   // x0 = -100, AT_FDCWD
const LDR_X1_SP_8 = (0xf9400000 | (1 << 10) | (31 << 5) | 1) >>> 0;   // x1 = argv[0]
const LDR_X1_SP_24 = (0xf9400000 | (3 << 10) | (31 << 5) | 1) >>> 0;  // x1 = envp[0] of a command with one argument (argc, argv[0], NULL, envp[0])
export const cbz = (words: number) => (0xb4000000 | (words << 5)) >>> 0;   // cbz x0, +words
export const b = (words: number) => (0x14000000 | (words & 0x3ffffff)) >>> 0;

// n = read(0, buf, 4096) until it returns 0; write(1, buf, n); exit_group(0)
export const cat = () => tinyElf([SUB_X1_SP_4096, movz(0, 0), movz(2, 4096), movz(8, 63), SVC, cbz(6), MOV_X2_X0, movz(0, 1), movz(8, 64), SVC, b(-9), movz(0, 0), movz(8, 94), SVC]);
// write(2, "oops\n", 5); exit_group(3)
export const failing = () => tinyElf([movz(0, 2), adr(1, 28), movz(2, 5), movz(8, 64), SVC, movz(0, 3), movz(8, 94), SVC], 'oops\n');
export const killsItself = () => tinyElf([movz(8, 172), SVC, movz(1, 9), movz(8, 129), SVC, B_SELF]);   // getpid(); kill(pid, 9)
export const SIZE = 200_000;
const ADD_X1_X1_X0 = 0x8b000021, SUB_X2_X2_X0 = 0xcb000042;
const cbnzX2 = (words: number) => (0xb5000000 | ((words & 0x7ffff) << 5) | 2) >>> 0;
// n = SIZE; do { w = write(1, text, n); text += w; n -= w } while (n != 0); exit_group(0): a write that the pipe took only a part of is written on, as a program does
export const writesMuch = () => tinyElf([adr(1, 48), movz(2, SIZE & 0xffff), movk(2, SIZE >> 16, 1), movz(0, 1), movz(8, 64), SVC, ADD_X1_X1_X0, SUB_X2_X2_X0, cbnzX2(-5), movz(0, 0), movz(8, 94), SVC], 'x'.repeat(SIZE));
// write(1, envp[0], 3); exit_group(0): the first of the environment strings, which is 3 bytes long in the test
export const writesEnv = () => tinyElf([LDR_X1_SP_24, movz(0, 1), movz(2, 3), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC]);
// write(1, argv[0], 9); exit_group(0)
export const writesName = () => tinyElf([LDR_X1_SP_8, movz(0, 1), movz(2, 9), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC]);
// fd = openat(AT_FDCWD, "/data", 0); n = read(fd, buf, 4096); write(1, buf, n); exit_group(0)
export const readsData = () => tinyElf([MOVN_X0_99, adr(1, 60), movz(2, 0), movz(8, 56), SVC, SUB_X1_SP_4096, movz(2, 4096), movz(8, 63), SVC, MOV_X2_X0, movz(0, 1), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC], '/data\0');
// loop { write(1, buf, 4096); n = read(0, buf, 1) } until n is 0; exit_group(0). Each turn of the loop is one read of standard input.
export const BLOCK = 4096;
export const alternates = () => tinyElf([SUB_X1_SP_4096, movz(0, 1), movz(2, BLOCK), movz(8, 64), SVC, movz(0, 0), movz(2, 1), movz(8, 63), SVC, cbz(2), b(-9), movz(0, 0), movz(8, 94), SVC]);

export const rootWith = (elf: Uint8Array, path = '/bin/prog') => {
  const fs = new MemoryFs();
  fs.add('/bin', 'dir');
  fs.add(path, 'file', { bytes: elf });
  return fs;
};
export function counted(total: number) {
  const input = { pulls: 0 };
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (input.pulls >= total) { controller.close(); return; }
      input.pulls++;
      controller.enqueue(Uint8Array.of(1));
    },
  }, { highWaterMark: 0 });
  return { input, stream };
}


export const counting = () => {
  const original = WebAssembly.instantiate.bind(WebAssembly) as (m: WebAssembly.Module, i: WebAssembly.Imports) => Promise<WebAssembly.Instance>;
  let stepped = Promise.withResolvers<void>();
  const calls = { count: 0, instances: 0, steps: 0, nextStep: () => stepped.promise, onFree: undefined as (() => void) | undefined };
  vi.spyOn(WebAssembly, 'instantiate').mockImplementation((async (module: WebAssembly.Module, imports: WebAssembly.Imports) => {
    const instance = await original(module, imports);
    calls.instances++;
    const table = { ...instance.exports } as Record<string, unknown>;
    const free = table.armu_wasm_linux_free as (...a: unknown[]) => unknown, step = table.armu_wasm_linux_step as (...a: unknown[]) => unknown;
    table.armu_wasm_linux_free = (...args: unknown[]) => { calls.count++; const result = free(...args); calls.onFree?.(); return result; };
    table.armu_wasm_linux_step = (...args: unknown[]) => {
      const result = step(...args);
      calls.steps++;
      stepped.resolve();
      stepped = Promise.withResolvers<void>();
      return result;
    };
    return { exports: table };
  }) as never);
  return calls;
};

const tbnzX0Bit63 = (words: number) => (0xb7f80000 | ((words & 0x3fff) << 5)) >>> 0;   // tbnz x0, #63, +words: the read failed
/** Like `cat`, but it ends when a read fails: exit_group(-errno), so that the status is the errno's two's complement (EIO, 5, is 251). */
export const catStrict = () => tinyElf([SUB_X1_SP_4096, movz(0, 0), movz(2, 4096), movz(8, 63), SVC, cbz(7), tbnzX0Bit63(9), MOV_X2_X0, movz(0, 1), movz(8, 64), SVC, b(-11), movz(0, 0), movz(8, 94), SVC, movz(8, 94), SVC]);

export const launch = (base: { module: SpawnOptions['module'] }, elf: Uint8Array, options: Partial<SpawnOptions> = {}) => spawn({ ...base, fs: rootWith(elf), argv: ['/bin/prog'], ...options });

export function pattern(total: number, chunk = 65536) {
  const made = { bytes: 0, sum: 0 };
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (made.bytes >= total) { controller.close(); return; }
      const bytes = new Uint8Array(Math.min(chunk, total - made.bytes));
      for (let i = 0; i < bytes.length; i++) { bytes[i] = (made.bytes + i) % 251; made.sum += bytes[i]; }
      made.bytes += bytes.length;
      controller.enqueue(bytes);
    },
  }, { highWaterMark: 0 });
  return { made, stream };
}

const tbnzX0 = (words: number) => (0xb7f80000 | ((words & 0x3fff) << 5)) >>> 0;
const str = (rt: number, rn: number, bytes: number) => (0xf9000000 | ((bytes / 8) << 10) | (rn << 5) | rt) >>> 0;
const RET = 0xd65f03c0;
/** loop { write(1, "y\n", 2) }: no exit of its own, as `yes`. */
export const yes = () => tinyElf([adr(1, 24), movz(0, 1), movz(2, 2), movz(8, 64), SVC, b(-4)], 'y\n');
/** read(0, buf, 1); write(1, buf, 1); exit_group(0): one byte of its input, as `head -c1`. */
export const headByte = () => tinyElf([SUB_X1_SP_4096, movz(0, 0), movz(2, 1), movz(8, 63), SVC, MOV_X2_X0, movz(0, 1), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC]);
/** signal(SIGPIPE, SIG_IGN); loop { if write(1, "y\n", 2) fails: exit_group(7) }: it goes on after the EPIPE and ends by its own choice. */
export const ignoresSigpipe = () => tinyElf([
  adr(1, 64), movz(0, 13), movz(2, 0), movz(3, 8), movz(8, 134), SVC,
  adr(1, 72), movz(0, 1), movz(2, 2), movz(8, 64), SVC, tbnzX0(2), b(-6), movz(0, 7), movz(8, 94), SVC,
], '\x01\0\0\0\0\0\0\0' + '\0'.repeat(24) + 'y\n');
/**
 * A handler of SIGPIPE that writes "H" to standard error and returns; then loop { if write(1, "y\n", 2) fails: exit_group(9) }: the handler runs, and the program goes
 * on after the EPIPE and ends by its own choice.
 */
export const handlesSigpipe = () => tinyElf([
  adr(4, 92), adr(5, 112), SUB_X1_SP_4096, str(4, 1, 0), (movz(6, 0x0400) | (1 << 21)) >>> 0, str(6, 1, 8), str(5, 1, 16), str(31, 1, 24),   // the action: handler, SA_RESTORER, restorer, mask
  movz(0, 13), movz(2, 0), movz(3, 8), movz(8, 134), SVC,
  adr(1, 72), movz(0, 1), movz(2, 2), movz(8, 64), SVC, tbnzX0(2), b(-6), movz(0, 9), movz(8, 94), SVC,
  adr(1, 36), movz(0, 2), movz(2, 1), movz(8, 64), SVC, RET,   // the handler
  movz(8, 139), SVC,   // the restorer: rt_sigreturn
], 'y\n\0\0H');
export const computes = () => tinyElf([B_SELF]);
/** write(1, "ab", 2) once, then a loop that never calls the system. */
export const writesThenComputes = () => tinyElf([adr(1, 24), movz(0, 1), movz(2, 2), movz(8, 64), SVC, B_SELF], 'ab');
/**
 * One write of `bytes` bytes by a guest that does not loop: mmap an area of that size, write it once, exit_group(n >> 20) with n what the write returned. `nonBlocking` first
 * sets O_NONBLOCK on standard output, reports n on stderr, writes one byte more and exits with the errno of that write.
 */
export const writesOnce = (bytes: number, nonBlocking = false) => tinyElf([
  ...(nonBlocking ? [movz(0, 1), movz(1, 4), movz(2, 0x800), movz(8, 25), SVC] : []),   // fcntl(1, F_SETFL, O_NONBLOCK)
  movz(0, 0), movz(1, bytes & 0xffff), movk(1, (bytes >>> 16) & 0xffff, 1), movz(2, 3), movz(3, 0x22), 0x92800004, movz(5, 0), movz(8, 222), SVC, MOV_X1_X0,
  movz(0, 1), movz(2, bytes & 0xffff), movk(2, (bytes >>> 16) & 0xffff, 1), movz(8, 64), SVC,
  ...(nonBlocking ? [
    str(0, 1, 0), movz(0, 2), movz(2, 8), movz(8, 64), SVC,
    movz(0, 1), movz(2, 1), movz(8, 64), SVC, NEG_X0,
  ] : [LSR_X0_20]),
  movz(8, 94), SVC,
]);
const MOV_X1_X0 = 0xaa0003e1;
const LSR_X0_20 = 0xd354fc00;   // lsr x0, x0, #20
const NEG_X0 = 0xcb0003e0;   // sub x0, xzr, x0

const MARK = 'p\0\0\0\0\0\0\0' + '\0'.repeat(8);   // "p", then the empty set that rt_sigsuspend waits with
/** write(1, "p", 1); rt_sigsuspend(empty set): it is ready, and it waits for nothing but a signal, as pause() does. */
export const parks = () => tinyElf([adr(1, 40), movz(0, 1), movz(2, 1), movz(8, 64), SVC, adr(0, 28), movz(1, 8), movz(8, 133), SVC, B_SELF], MARK);
/** Sets the action of SIGTERM (`handler`: the word of the instruction that loads the handler into x4), then it does what `parks` does. The handler is exit_group(0). */
const parksWith = (handler: number) => tinyElf([
  SUB_X1_SP_4096, handler, adr(5, 96), str(4, 1, 0), (movz(6, 0x0400) | (1 << 21)) >>> 0, str(6, 1, 8), str(5, 1, 16), str(31, 1, 24),
  movz(0, 15), movz(2, 0), movz(3, 8), movz(8, 134), SVC,
  adr(1, 60), movz(0, 1), movz(2, 1), movz(8, 64), SVC, adr(0, 48), movz(1, 8), movz(8, 133), SVC, B_SELF,
  movz(0, 0), movz(8, 94), SVC,   // the handler
  movz(8, 139), SVC,   // the restorer: rt_sigreturn
], MARK);
/** A handler of SIGTERM that exits with status 0; the guest writes "p" when it is set, and then waits for a signal. */
export const exitsOnSigterm = () => parksWith(adr(4, 88));
/** SIGTERM is ignored; the guest writes "p" when that is set, and then waits for a signal. */
export const ignoresSigterm = () => parksWith(movz(4, 1));

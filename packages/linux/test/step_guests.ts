// Small AArch64 programs, assembled here, for the tests of the stepped entry: each does one thing with the host (writes, sleeps, polls, reads standard input,
// serves a socket, forks) and the test asserts what the API shows of it. The assembler has labels for branches and for the text that follows the code.
import type { Session } from '@armuser/linux';
import { SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';

type Item = number | string | readonly ['b', string] | readonly ['b.ne', string] | readonly ['b.le', string] | readonly ['cbz', number, string] | readonly ['cbnz', number, string] | readonly ['adr', number, number];

// A string is a label if it ends in a colon; `adr` loads the address of the text after the code, at the offset in it.
function assemble(items: Item[]): number[] {
  const at = new Map<string, number>();
  let n = 0;
  for (const item of items) {
    if (typeof item === 'string') at.set(item.slice(0, -1), n);
    else n++;
  }
  const target = (label: string, from: number): number => {
    const to = at.get(label);
    if (to === undefined) throw new Error(`no label ${label}`);
    return to - from;
  };
  const count = n, words: number[] = [];
  for (const item of items) {
    if (typeof item === 'string') continue;
    const here = words.length;
    if (typeof item === 'number') words.push(item);
    else if (item[0] === 'b') words.push((0x14000000 | (target(item[1], here) & 0x3ffffff)) >>> 0);
    else if (item[0] === 'b.ne' || item[0] === 'b.le') words.push((0x54000000 | ((target(item[1], here) & 0x7ffff) << 5) | (item[0] === 'b.ne' ? 1 : 0xd)) >>> 0);
    else if (item[0] === 'cbz' || item[0] === 'cbnz') words.push(((item[0] === 'cbz' ? 0xb4000000 : 0xb5000000) | ((target(item[2], here) & 0x7ffff) << 5) | item[1]) >>> 0);
    else {
      const [, register, offset] = item;
      const bytes = (count - here) * 4 + offset;
      words.push((0x10000000 | ((bytes & 3) << 29) | (((bytes >> 2) & 0x7ffff) << 5) | register) >>> 0);
    }
  }
  return words;
}

const movn = (reg: number, imm: number): number => (0x92800000 | (imm << 5) | reg) >>> 0;   // movn: the register is -1 - imm
const mov = (to: number, from: number): number => (0xaa0003e0 | (from << 16) | to) >>> 0;
const movSp = (to: number): number => (0x910003e0 | to) >>> 0;   // mov xN, sp
const SUB_SP_16 = 0xd10043ff;
const CMP_X0_0 = 0xf100001f;
const sys = (number: number): number[] => [movz(8, number), SVC];
const EXIT = [movz(0, 0), ...sys(94)];
const STR_SP = (reg: number): number => (0xf90003e0 | reg) >>> 0;   // str xN, [sp]

// write(1, sp, 1)
const WRITE_ONE = [movz(0, 1), movSp(1), movz(2, 1), ...sys(64)];
// A loop of read(in) then write(out) of what was read, until the read returns 0 or fails, with the buffer at sp (16 bytes).
const pump = (name: string, from: number, to: number): Item[] => [`${name}:`, mov(0, from), movSp(1), movz(2, 16), ...sys(63), CMP_X0_0, ['b.le', `${name}_end`], mov(2, 0), mov(0, to), movSp(1), ...sys(64), ['b', name], `${name}_end:`];
const FORK = [movz(0, 17), movz(1, 0), movz(2, 0), movz(3, 0), movz(4, 0), ...sys(220)];   // clone(SIGCHLD)
const WAIT_CHILD = [movn(0, 0), movz(1, 0), movz(2, 0), movz(3, 0), ...sys(260)];   // wait4(-1, 0, 0, 0)
// Listens at port 8080 (an address of 0.0.0.0), accepts one connection and echoes what it reads until the client ends it.
const ECHO_SERVER: Item[] = [
  movz(0, 2), movz(1, 1), movz(2, 0), ...sys(198), mov(19, 0),   // socket(AF_INET, SOCK_STREAM, 0)
  SUB_SP_16, movz(9, 2), movk(9, 0x901f, 1), STR_SP(9), 0xf90007ff,   // sockaddr_in { AF_INET, port 8080 in network order, 0.0.0.0 } at sp
  mov(0, 19), movSp(1), movz(2, 16), ...sys(200),   // bind
  mov(0, 19), movz(1, 1), ...sys(201),   // listen
  mov(0, 19), movz(1, 0), movz(2, 0), ...sys(202), mov(20, 0),   // accept
  ...pump('echo', 20, 20), ...EXIT,
];
const nanoseconds = (reg: number, ns: number): number[] => [movz(reg, ns & 0xffff), movk(reg, ns >>> 16, 1)];

// clock_gettime(CLOCK_BOOTTIME, sp - 16), exit_group(tv_sec).
export const BOOTTIME = tinyElf([movz(0, 7), 0xd10043e1, movz(8, 113), SVC, 0xf9400020, movz(8, 94), SVC]);

/** Writes one byte to standard output in a loop that never ends. */
export const WRITE_LOOP = tinyElf(assemble(['loop:', movz(8, 64), movz(0, 1), movSp(1), movz(2, 1), SVC, ['b', 'loop']]));
/** Adds 1 to 100 and exits with the sum modulo 256, which is 186. */
export const SUM_TO_100 = tinyElf(assemble([movz(0, 0), movz(1, 100), 'sum:', 0x8b010000, 0xf1000421, ['b.ne', 'sum'], ...sys(94)]));
/** Sleeps for a whole number of seconds and a number of milliseconds below 1000, then exits with 0. */
export const sleeper = (seconds: number, milliseconds = 0): Buffer =>
  tinyElf(assemble([SUB_SP_16, movz(9, seconds), ...nanoseconds(10, milliseconds * 1000000), 0xa9002be9, movSp(0), movz(1, 0), ...sys(101), ...EXIT]));
/** Copies standard input to standard output until its end, 16 bytes at a time. */
export const CAT = tinyElf(assemble([SUB_SP_16, movz(21, 0), movz(22, 1), ...pump('cat', 21, 22), ...EXIT]));
const FUTEX_WAIT_SP = [movSp(0), movz(1, 0), movz(2, 0), movz(3, 0), ...sys(98)];
/** Waits on a futex word that nobody writes, without a timeout: nothing in the run and no host event can end the wait. */
export const FUTEX_FOR_EVER = tinyElf(assemble([SUB_SP_16, ...FUTEX_WAIT_SP, ...EXIT]));
/** The parent and its 64 children wait on private futex words. */
export const WAITING_FAMILY = tinyElf(assemble([
  movz(19, 64), 'fork:', ...FORK, ['cbz', 0, 'wait'], 0xf1000673, ['b.ne', 'fork'], // subs x19, x19, #1
  'wait:', SUB_SP_16, ...FUTEX_WAIT_SP, ...EXIT,
]));
/** Writes struct sysinfo followed by /proc/meminfo. */
export const MEMORY_INFO = tinyElf(assemble([
  0xd11003ff, movSp(0), ...sys(179), // sub sp, sp, #1024
  movz(0, 1), movSp(1), movz(2, 112), ...sys(64),
  movn(0, 99), ['adr', 1, 0], movz(2, 0), ...sys(56),
  movSp(1), movz(2, 1024), ...sys(63), mov(2, 0), movz(0, 1), movSp(1), ...sys(64), ...EXIT,
]), '/proc/meminfo\0');
/** Writes "ready" and a newline, then copies standard input to standard output. */
export const READY_THEN_CAT = tinyElf(assemble([SUB_SP_16, movz(0, 1), ['adr', 1, 0], movz(2, 6), ...sys(64), movz(21, 0), movz(22, 1), ...pump('cat', 21, 22), ...EXIT]), 'ready\n');
/** Opens "/later" and writes the 6 bytes it reads from it. */
export const READ_LATER = tinyElf(assemble([
  SUB_SP_16, movn(0, 99), ['adr', 1, 0], movz(2, 0), ...sys(56), mov(19, 0),   // openat(AT_FDCWD, "/later", O_RDONLY)
  mov(0, 19), movSp(1), movz(2, 6), ...sys(63), mov(2, 0), movz(0, 1), movSp(1), ...sys(64), ...EXIT,
]), '/later\0');
/**
 * Polls standard input for 50 milliseconds, writes "a", polls it for 600 seconds, and exits with 2 * (the first result) + (the second): 1 when the first
 * poll ran out of time and the second found a byte.
 */
export const POLL_TWICE = tinyElf(assemble([
  SUB_SP_16, 0xd10083ff, (0xd2800000 | (2 << 21) | (1 << 5) | 9) >>> 0, STR_SP(9),   // sp: struct pollfd { fd 0, POLLIN }
  movz(10, 0xf080), movk(10, 0x02fa, 1), 0xa9012bff,   // sp + 16: struct timespec { 0 s, 50 ms }
  movSp(0), movz(1, 1), 0x910043e2, movz(3, 0), movz(4, 0), ...sys(73), mov(19, 0),
  movz(0, 1), ['adr', 1, 0], movz(2, 1), ...sys(64),
  movz(11, 600), 0xa9017feb, STR_SP(9),   // sp + 16: { 600 s, 0 }, and the pollfd again
  movSp(0), movz(1, 1), 0x910043e2, movz(3, 0), movz(4, 0), ...sys(73), mov(20, 0),
  0x8b130680, ...sys(94),   // add x0, x20, x19, lsl 1
]), 'a');
export const CROSSING_CAT = tinyElf(assemble([
  movz(1, 0xfffc), movk(1, 0x1ff, 1), movz(2, 8), movz(0, 0), ...sys(63),
  0xf9400023, movk(1, 0x1fd, 1), 0xf9000023,  // ldr x3, [x1]; str x3, [x1] at the second boundary
  movz(0, 1), ...sys(64), ...EXIT,
]));
export const FORKED_CAT = tinyElf(assemble([
  ...FORK, ['cbnz', 0, 'first'], ...FORK, ['cbnz', 0, 'second'],
  SUB_SP_16, movz(21, 0), movz(22, 1), ...pump('cat', 21, 22), ...EXIT,
  'second:', ...WAIT_CHILD, ...EXIT, 'first:', ...WAIT_CHILD, ...EXIT,
]));
/**
 * Forks two children (101 and 102) that wait on a futex nobody writes, puts both in the process group 101, waits for each, and exits with the sum of
 * their wait statuses: 20 when a signal 10 ended both.
 */
export const GROUP_OF_TWO = tinyElf(assemble([
  SUB_SP_16, ...FORK, ['cbnz', 0, 'first'], ...FUTEX_WAIT_SP, ...EXIT,
  'first:', mov(19, 0), ...FORK, ['cbnz', 0, 'second'], ...FUTEX_WAIT_SP, ...EXIT,
  'second:', mov(20, 0),
  mov(0, 19), mov(1, 19), ...sys(154), mov(0, 20), mov(1, 19), ...sys(154),   // setpgid(101, 101), setpgid(102, 101)
  mov(0, 19), movSp(1), movz(2, 0), movz(3, 0), ...sys(260), 0xb94003f5,     // wait4(101, sp, 0, 0); ldr w21, [sp]
  mov(0, 20), movSp(1), movz(2, 0), movz(3, 0), ...sys(260), 0xb94003e0,     // wait4(102, sp, 0, 0); ldr w0, [sp]
  0x0b150000, ...sys(94),                                                     // add w0, w0, w21; exit(w0)
]));
/** Stops the child, peeks at or consumes its stop, and stops the parent. After CONT the parent exits with the result of a nonblocking wait. */
export function stoppedChild(peek: boolean): Buffer<ArrayBuffer> {
  return tinyElf(assemble([
    ...FORK, ['cbnz', 0, 'parent'], movz(0, 101), movz(1, 19), ...sys(129), ...EXIT,
    'parent:', movz(0, 1), movz(1, 101), movz(2, 0), movz(3, 2), movk(3, peek ? 256 : 0, 1), movz(4, 0), ...sys(95),
    movz(0, 100), movz(1, 19), ...sys(129),
    movz(0, 101), movz(1, 0), movz(2, 3), movz(3, 0), ...sys(260), ...sys(94),
  ]));
}
/** Writes one byte, twice, and exits with 0. */
export const WRITE_TWICE = tinyElf(assemble([SUB_SP_16, ...WRITE_ONE, ...WRITE_ONE, ...EXIT]));
/** Exits with 0. */
export const EXIT_ZERO = tinyElf(assemble(EXIT));
/** Creates "/a" and links "/b" to it. */
export const LINK = tinyElf(assemble([
  movn(0, 99), ['adr', 1, 0], movz(2, 0x41), movz(3, 0o644), ...sys(56),   // openat(AT_FDCWD, "/a", O_WRONLY | O_CREAT, 0644)
  movn(0, 99), ['adr', 1, 0], movn(2, 99), ['adr', 3, 3], movz(4, 0), ...sys(37), ...EXIT,   // linkat(AT_FDCWD, "/a", AT_FDCWD, "/b", 0)
]), '/a\0/b\0');

const MAP_FILE: Item[] = [
  movn(0, 99), ['adr', 1, 0], movz(2, 2), movz(3, 0), ...sys(56),   // openat(AT_FDCWD, "/f", O_RDWR)
  mov(4, 0), movz(0, 0), movz(1, 4096), movz(2, 3), movz(3, 1), movz(5, 0), ...sys(222),   // mmap shared, read and write
];
/** Maps /f on both sides of utimensat and prints the byte each mapping reads from the other. */
export const RETIMED_FILE = tinyElf(assemble([
  ...MAP_FILE, mov(19, 0),
  movn(0, 99), ['adr', 1, 0], ['adr', 2, 8], movz(3, 0), ...sys(88), ['cbnz', 0, 'exit'],
  ...MAP_FILE, SUB_SP_16,
  movz(1, 65), 0x39000261, 0x39400002, 0x390003e2,   // strb w1, [x19], ldrb w2, [x0], strb w2, [sp]
  movz(1, 66), 0x39000001, 0x39400262, 0x390007e2,   // strb w1, [x0], ldrb w2, [x19], strb w2, [sp, #1]
  movz(0, 1), movSp(1), movz(2, 2), ...sys(64), movz(0, 0), 'exit:', ...sys(94),
]), '/f'.padEnd(8, '\0') + '\x01'.padEnd(16, '\0').repeat(2));

/**
 * Listens at port 8080 and accepts one connection without blocking, then writes 256 KiB to it: before each write it polls the socket for room with a limit
 * of 10 seconds (as a server does that waits for the client to read), and exits with 1 if the poll ran out of time, with 0 when everything was written.
 */
export const SLOW_READER_SENDER = tinyElf(assemble([
  SUB_SP_16, 0xd10083ff,
  movz(0, 2), movz(1, 1), movz(2, 0), ...sys(198), mov(19, 0),   // socket(AF_INET, SOCK_STREAM, 0)
  movz(9, 2), movk(9, 0x901f, 1), STR_SP(9), 0xf90007ff,   // sockaddr_in { AF_INET, port 8080, 0.0.0.0 } at sp
  mov(0, 19), movSp(1), movz(2, 16), ...sys(200),   // bind
  mov(0, 19), movz(1, 1), ...sys(201),   // listen
  mov(0, 19), movz(1, 0), movz(2, 0), movz(3, 0x800), ...sys(242), mov(20, 0),   // accept4(SOCK_NONBLOCK)
  movz(0, 0), movz(1, 0), movk(1, 4, 1), movz(2, 3), movz(3, 0x22), movn(4, 0), movz(5, 0), ...sys(222), mov(21, 0),   // mmap(0, 256 KiB, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS)
  movz(22, 0), movk(22, 4, 1),   // 256 KiB left to write
  'again:',
  (0xd2800000 | (2 << 21) | (4 << 5) | 9) >>> 0, 0xaa140129, STR_SP(9),   // sp: struct pollfd { fd, POLLOUT }
  movz(10, 10), 0xa9017fea,   // sp + 16: struct timespec { 10 s, 0 }
  movSp(0), movz(1, 1), 0x910043e2, movz(3, 0), movz(4, 0), ...sys(73),   // ppoll
  ['cbz', 0, 'late'],
  mov(0, 20), mov(1, 21), mov(2, 22), ...sys(64),   // write(socket, buffer, what is left)
  CMP_X0_0, ['b.le', 'again'],
  0xcb0002d6, ['cbnz', 22, 'again'],   // sub x22, x22, x0
  mov(0, 20), ...sys(57), ...EXIT,
  'late:', movz(0, 1), ...sys(94),
]));
/** A process that serves the echo at port 8080 and one that computes for ever. */
export const SERVER_AND_SPIN = tinyElf(assemble([...FORK, ['cbnz', 0, 'spin'], ...ECHO_SERVER, 'spin:', ['b', 'spin']]));
/** The echo server at port 8080, and a process that reads a line of standard input, writes "go", and waits for the server to end. */
export const SERVER_AND_STDIN = tinyElf(assemble([
  SUB_SP_16, ...FORK, ['cbnz', 0, 'reader'], ...ECHO_SERVER,
  'reader:', movz(0, 0), movSp(1), movz(2, 16), ...sys(63), movz(0, 1), ['adr', 1, 0], movz(2, 2), ...sys(64), ...WAIT_CHILD, ...EXIT,
]), 'go');
/** A program with an interpreter and no code: the layer reads the interpreter through the host while it loads the program. */
export function elfWithInterpreter(interpreter: string): Uint8Array {
  const text = new TextEncoder().encode(`${interpreter}\0`), headers = 64 + 2 * 56, b = new Uint8Array(headers + text.length), v = new DataView(b.buffer);
  b.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  v.setUint16(16, 2, true); v.setUint16(18, 183, true); v.setUint32(20, 1, true); v.setBigUint64(24, 0x400000n + BigInt(headers), true); v.setBigUint64(32, 64n, true);
  v.setUint16(52, 64, true); v.setUint16(54, 56, true); v.setUint16(56, 2, true);
  const header = (at: number, type: number, flags: number, offset: number, vaddr: number, size: number, align: number): void => {
    v.setUint32(at, type, true); v.setUint32(at + 4, flags, true); v.setBigUint64(at + 8, BigInt(offset), true); v.setBigUint64(at + 16, BigInt(vaddr), true);
    v.setBigUint64(at + 24, BigInt(vaddr), true); v.setBigUint64(at + 32, BigInt(size), true); v.setBigUint64(at + 40, BigInt(size), true); v.setBigUint64(at + 48, BigInt(align), true);
  };
  header(64, 3, 4, headers, 0x400000 + headers, text.length, 1);   // PT_INTERP
  header(120, 1, 5, 0, 0x400000, b.length, 0x1000);               // PT_LOAD, read and execute
  b.set(text, headers);
  return b;
}

/** Steps until the outcome is not "the budget ran out". Every step must return: that is what is tested. */
export function stepPastYields(session: Session): ReturnType<Session['step']> {
  for (let steps = 0; steps < 1000; steps++) {
    const outcome = session.step(1 << 22);
    if (outcome.kind !== 'yield') return outcome;
  }
  throw new Error('the guest did not stop computing');
}
// ldr x1, [x20]; str w2, [x20, #8]; ldr w2, [x20, #8]
const LOAD_X20 = 0xf9400281, STORE_DONE = 0xb9000a82, LOAD_DONE = 0xb9400a82;
/**
 * Two threads that each load from one page of a new mapping that nothing has touched, after a yield and a byte of their name: the thread writes
 * "c", then the process writes "p". The process exits with 0 once the thread has loaded.
 */
export const FIRST_LOAD_BY_TWO = tinyElf(assemble([
  movz(0, 0), movz(1, 0), movk(1, 8, 1), movz(2, 3), movz(3, 0x22), movn(4, 0), movz(5, 0), ...sys(222),   // mmap 512 KiB, private and anonymous: in the direct region
  0x91410014,   // add x20, x0, #0x40000
  movz(0, 0x0f00), movk(0, 1, 1), movz(1, 0), movz(2, 0), movz(3, 0), movz(4, 0), ...sys(220), ['cbnz', 0, 'parent'],   // a thread
  movz(0, 1), ['adr', 1, 0], movz(2, 1), ...sys(64), ...sys(124), LOAD_X20, movz(2, 1), STORE_DONE, movz(0, 0), ...sys(93),
  'parent:', ...sys(124), movz(0, 1), ['adr', 1, 1], movz(2, 1), ...sys(64), LOAD_X20, 'wait:', LOAD_DONE, ['cbz', 2, 'wait'], ...EXIT,
]), 'cp');

/** Prints realtime, random bytes and /file. Waits for its child to echo two terminal reads, then prints the window size. */
export const REPLAY = tinyElf(assemble([
  movz(9, 60000), 'loop:', 0xf1000529, ['b.ne', 'loop'],   // subs x9, x9, #1
  SUB_SP_16, movz(0, 0), movSp(1), ...sys(113), movz(0, 1), movSp(1), movz(2, 16), ...sys(64),
  movSp(0), movz(1, 4), movz(2, 0), ...sys(278), movz(0, 1), movSp(1), movz(2, 4), ...sys(64),
  movn(0, 99), ['adr', 1, 0], movz(2, 0), movz(3, 0), ...sys(56), movSp(1), movz(2, 16), ...sys(63),
  mov(2, 0), movz(0, 1), movSp(1), ...sys(64),
  ...FORK, ['cbnz', 0, 'parent'],
  ...[0, 1].flatMap(() => [movz(0, 0), movSp(1), movz(2, 16), ...sys(63), mov(2, 0), movz(0, 1), movSp(1), ...sys(64)]),
  ...EXIT,
  'parent:', ...WAIT_CHILD, movz(0, 0), movz(1, 0x5413), movSp(2), ...sys(29),
  movz(0, 1), movSp(1), movz(2, 8), ...sys(64), ...EXIT,
]), '/file\0');

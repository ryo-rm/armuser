// A guest on a terminal: the static BusyBox of the tests with its standard streams and /dev/tty on terminal().
import path from 'node:path';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { run, start, type Session, type StartOptions } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { terminal, withDevices } from '@armuser/linux/devices';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';
import fs from 'node:fs';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { elf as armElf, words } from '../../../tests/support/arm_guest.ts';

// An ELF32 program of these instructions.
function armImage(code: readonly number[]): Uint8Array {
  const image = armElf.slice();
  words(image, 256, [...code]);
  return image;
}

// The pid of the first process of a run, which leads the foreground group of the terminal.
const FIRST_PID = 100;
// Far above what a command of these tests costs: a guest that never waits fails the test instead of hanging it.
const STEP_LIMIT = 500_000_000;

const test = base
  .extend('busybox', async ({ tempDir, runChild }) => {
    await runChild('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', tempDir, 'bin/busybox.static']);
    return new Uint8Array(fs.readFileSync(path.join(tempDir, 'bin', 'busybox.static')));
  })
  .extend('onTerminal', ({ module, busybox }) => async (argv: string[], typed = '', size?: [number, number]) => {
    const chunks: string[] = [], signals: [number, number][] = [];
    const term = terminal({ output: (b) => chunks.push(new TextDecoder().decode(b)), signal: (s, g) => signals.push([s, g]), changed: () => {}, group: FIRST_PID });
    if (size) term.resize(...size);
    term.input(new TextEncoder().encode(typed));
    const files = new MemoryFs();
    files.add('/bin', 'dir');
    files.add('/bin/busybox', 'file', { bytes: busybox, mode: 0o755 });
    const host = withDevices(memoryHost({ fs: files }), { streams: term, '/dev/tty': term });
    const outcome = await run({ module, fingerprint: moduleFingerprint, elf: busybox, argv: ['busybox', ...argv], host });
    return { outcome, output: chunks.join(''), signals };
  })
  // A run in steps with the terminal wired to its session. `type` is the user typing; `untilWait` steps until the guest waits for the host alone.
  .extend('interactive', ({ module, busybox, resources }) => async (argv: string[]) => {
    const chunks: string[] = [];
    let session: Session | undefined;
    const term = terminal({
      output: (b) => chunks.push(new TextDecoder().decode(b)), signal: (s, pgid) => session!.sendSignal(s, { pgid }),
      changed: () => session?.notify(), group: FIRST_PID,
    });
    const files = new MemoryFs();
    files.add('/bin', 'dir');
    files.add('/bin/busybox', 'file', { bytes: busybox, mode: 0o755 });
    const host = withDevices(memoryHost({ fs: files }), { streams: term, '/dev/tty': term });
    const started = await start({ module, fingerprint: moduleFingerprint, elf: busybox, argv: ['busybox', ...argv], host });
    resources.defer(() => started[Symbol.dispose]());
    session = started;
    return {
      session: started, term,
      type: (text: string): void => term.input(new TextEncoder().encode(text)),
      untilWait: (): void => expect(started.step(STEP_LIMIT)).toEqual({ kind: 'wait', timeoutNs: null }),
      // What the terminal showed since the last call.
      shown: (): string => chunks.splice(0).join(''),
    };
  });

describe('busybox on a terminal', () => {
  test('stty size reads the window size', async ({ onTerminal }) => {
    expect(await onTerminal(['stty', 'size'], '', [100, 40])).toMatchObject({ outcome: { kind: 'exit', code: 0 }, output: '40 100\r\n' });
  });

  test('a shell finds standard input a terminal', async ({ onTerminal }) => {
    expect((await onTerminal(['sh', '-c', '[ -t 0 ] && echo tty || echo notty'])).output).toBe('tty\r\n');
  });

  test('/dev/tty opened by path answers the window size', async ({ onTerminal }) => {
    expect(await onTerminal(['sh', '-c', '/bin/busybox stty size < /dev/tty'], '', [90, 30])).toMatchObject({ outcome: { kind: 'exit', code: 0 }, output: '30 90\r\n' });
  });

  test('TCSETS reaches the terminal and TCGETS reads it back', async ({ onTerminal }) => {
    const { output } = await onTerminal(['sh', '-c', '/bin/busybox stty -icanon -echo min 1; /bin/busybox stty -a']);
    expect(output).toContain('-icanon');
    expect(output).toContain('-echo');
  });

  test('the settings start as a terminal opened on Linux has them', async ({ onTerminal }) => {
    const { output } = await onTerminal(['stty', '-a']);
    expect(output).toContain('intr = ^C');
    expect(output).toContain(' icanon');
  });

  test('a line typed before the run is echoed and read by head', async ({ onTerminal }) => {
    expect(await onTerminal(['head', '-n', '1'], 'hello\n')).toMatchObject({ outcome: { kind: 'exit', code: 0 }, output: 'hello\r\nhello\r\n' });
  });

  test('erase of the discipline edits the line the shell reads', async ({ onTerminal }) => {
    expect((await onTerminal(['sh', '-c', 'read x; echo got $x'], 'ab\x7fc\n')).output).toBe('ab\b \bc\r\ngot ac\r\n');
  });

  test('without devices for the standard streams the shell finds no terminal', async ({ module, busybox }) => {
    const files = new MemoryFs(), chunks: string[] = [];
    files.add('/bin', 'dir');
    files.add('/bin/busybox', 'file', { bytes: busybox, mode: 0o755 });
    const term = terminal({ output: () => {}, signal: () => {}, changed: () => {} });
    const host = withDevices(memoryHost({ fs: files, stdout: (b) => chunks.push(new TextDecoder().decode(b)) }), { '/dev/tty': term });
    const outcome = await run({ module, fingerprint: moduleFingerprint, elf: busybox, argv: ['busybox', 'sh', '-c', '[ -t 0 ] && echo tty || echo notty'], host });
    expect([outcome, chunks.join('')]).toEqual([expect.objectContaining({ kind: 'exit', code: 0 }), 'notty\n']);
  });

  test('sh -i runs the lines typed before the run, with its prompt', async ({ onTerminal }) => {
    expect(await onTerminal(['sh', '-i'], 'echo hi\nexit\n')).toMatchObject({
      outcome: { kind: 'exit', code: 0 }, output: 'echo hi\r\nexit\r\n/ # echo hi\r\nhi\r\n/ # exit\r\n',
    });
  });

  test('a size the guest sets reaches its shell as SIGWINCH through Session.sendSignal', async ({ interactive }) => {
    const sh = await interactive(['sh', '-c', 'trap "echo winch" WINCH; /bin/busybox stty cols 100; read x']);
    sh.untilWait();
    // The terminal raises the signal of a size that a guest set in a microtask after the step.
    await Promise.resolve();
    // The read the signal ends fails, and with it the script.
    expect(sh.session.step(STEP_LIMIT)).toEqual({ kind: 'exit', code: 1 });
    expect(sh.shown()).toBe('winch\r\n');
  });

  test('sh -i shows its prompt and runs a line typed while it waits', async ({ interactive }) => {
    const sh = await interactive(['sh', '-i']);
    sh.untilWait();
    expect(sh.shown()).toContain('/ # ');
    const woken = sh.session.wait();
    sh.type('echo hi\r');
    await woken;
    sh.untilWait();
    expect(sh.shown()).toContain('echo hi\r\nhi\r\n/ # ');
  });

  test('sh -i edits a line with the arrow keys and backspace', async ({ interactive }) => {
    const sh = await interactive(['sh', '-i']);
    sh.untilWait();
    // "echo ac", left, "b", right, "x", backspace: the line is "echo abc".
    sh.type('echo ac\x1b[Db\x1b[Cx\x7f\r');
    sh.untilWait();
    expect(sh.shown()).toContain('\r\nabc\r\n/ # ');
  });

  test('^C interrupts the foreground command and leaves the shell', async ({ interactive }) => {
    const sh = await interactive(['sh', '-i']);
    sh.untilWait();
    sh.type('/bin/busybox cat\r');
    sh.untilWait();
    sh.type('typed\r');
    sh.untilWait();
    expect(sh.shown()).toContain('typed\r\ntyped\r\n');
    sh.type('\x03');
    sh.untilWait();
    expect(sh.shown()).toContain('^C');
    sh.type('echo status $?\r');
    sh.untilWait();
    expect(sh.shown()).toContain('\r\nstatus 130\r\n/ # ');
  });

  test('a resize reaches the foreground command as SIGWINCH and a new TIOCGWINSZ', async ({ interactive }) => {
    const sh = await interactive(['sh', '-i']);
    sh.untilWait();
    // The command has a process group of its own, which job control made the foreground one.
    sh.type('/bin/busybox sh -c \'trap "/bin/busybox stty size; exit 3" WINCH; echo ready; read x\'\r');
    sh.untilWait();
    expect(sh.shown()).toContain('\r\nready\r\n');
    sh.term.resize(100, 40);
    sh.untilWait();
    expect(sh.shown()).toContain('40 100\r\n');
    sh.type('echo status $?\r');
    sh.untilWait();
    expect(sh.shown()).toContain('\r\nstatus 3\r\n/ # ');
  });

  test('vi opens a file, edits it and saves it on the terminal', async ({ interactive }) => {
    const sh = await interactive(['sh', '-i']);
    sh.untilWait();
    sh.type('echo hello > /note\r');
    sh.untilWait();
    sh.type('/bin/busybox vi /note\r');
    sh.untilWait();
    expect(sh.shown()).toContain('hello');
    // Append to the line and leave insert mode. vi takes bytes that are already queued behind ESC for a key sequence, so the next ones come only once it waits again.
    sh.type('A world\x1b');
    sh.untilWait();
    sh.type(':wq\r');
    sh.untilWait();
    sh.shown();
    sh.type('/bin/busybox cat /note\r');
    sh.untilWait();
    expect(sh.shown()).toContain('\r\nhello world\r\n/ # ');
  });
});

// read(0, sp - 16, 16), write of what came to 1, and exit with its length. No 32-bit BusyBox is pinned, so both classes use a guest of this shape.
const READ_GUESTS = [
  [64, tinyElf([0xd10043ff, movz(0, 0), 0x910003e1, movz(2, 16), movz(8, 63), SVC, 0xaa0003e2, movz(0, 1), movz(8, 64), SVC, movz(8, 94), SVC])],
  [32, armImage([0xe24dd010, 0xe3a00000, 0xe1a0100d, 0xe3a02010, 0xe3a07003, 0xef000000, 0xe1a02000, 0xe3a00001, 0xe3a07004, 0xef000000, 0xe3a070f8, 0xef000000])],
] as const;

describe.each(READ_GUESTS)('a read of the terminal by a guest of the ELF class %i', (_bits, elf) => {
  const startReader = async (loaded: Pick<StartOptions, 'module' | 'fingerprint'>) => {
    const chunks: string[] = [];
    let session: Session | undefined;
    const term = terminal({ output: (b) => chunks.push(new TextDecoder().decode(b)), signal: () => {}, changed: () => session?.notify() });
    session = await start({ ...loaded, elf, argv: ['guest'], host: withDevices(memoryHost(), { streams: term }) });
    return { session, type: (text: string): void => term.input(new TextEncoder().encode(text)), shown: (): string => chunks.join('') };
  };

  test('blocks until input arrives, which ends the wait of the session', async ({ loaded }) => {
    const reader = await startReader(loaded);
    using session = reader.session;
    expect(session.step(STEP_LIMIT)).toEqual({ kind: 'wait', timeoutNs: null });
    const woken = session.wait();
    reader.type('hi\r');
    await woken;
    expect(session.step(STEP_LIMIT)).toEqual({ kind: 'exit', code: 3 });
    expect(reader.shown()).toBe('hi\r\nhi\r\n');
  });

  test('does not wait when input arrived between the step and the wait', async ({ loaded }) => {
    const reader = await startReader(loaded);
    using session = reader.session;
    expect(session.step(STEP_LIMIT)).toEqual({ kind: 'wait', timeoutNs: null });
    reader.type('hi\r');
    await session.wait();
    expect(session.step(STEP_LIMIT)).toEqual({ kind: 'exit', code: 3 });
  });
});

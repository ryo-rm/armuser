// A guest on a terminal: the static BusyBox of the tests with its standard streams and /dev/tty on terminal().
import path from 'node:path';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { withExports } from './patched_module.ts';
import { compactPageSource, dense, sparse } from '@armuser/linux/snapshot';
import { nodeHost } from '@armuser/linux/host-node';
import { drive, restore, run, start, type Session, type StartOptions } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { terminal, withDevices } from '@armuser/linux/devices';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';
import fs from 'node:fs';
import { B_SELF, SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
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

const stdioPty = { rows: 24, columns: 80 };
const encode = (s: string): Uint8Array => new TextEncoder().encode(s);
const waitForInput = (session: Session): void => {
  expect(session.step(STEP_LIMIT)).toEqual({ kind: 'wait', timeoutNs: null });
};

describe('stdioPty', () => {
  const shellTest = test.extend('shell', async ({ loaded, busybox, resources }) => {
    const files = new MemoryFs();
    files.add('/bin', 'dir');
    files.add('/bin/busybox', 'file', { bytes: busybox, mode: 0o755 });
    const host = memoryHost({ fs: files });
    const changes: number[][] = [];
    host.jobChange = (...event) => { changes.push(event); };
    const session = resources.use(await start({ ...loaded, host, elf: busybox, argv: ['busybox', 'sh', '-i'], stdioPty }));
    const master = session.ptyMaster!, reader = master.readable.getReader();
    const untilWait = async (exit = false): Promise<void> => {
      // The shell can briefly sleep while it hands off the terminal.
      for (let i = 0; i < 16; i++) {
        const outcome = session.step(STEP_LIMIT);
        if (outcome.kind !== 'wait' || outcome.timeoutNs === null) {
          expect(outcome).toEqual(exit ? { kind: 'exit', code: 0 } : { kind: 'wait', timeoutNs: null });
          return;
        }
        await host.wait(outcome.timeoutNs, new AbortController().signal);
      }
      throw new Error('the shell did not wait for input');
    };
    const shown = async (): Promise<string> => new TextDecoder().decode((await reader.read()).value);
    const type = (text: string): void => { expect(master.write(encode(text))).toBe(text.length); };
    await untilWait();
    expect(await shown()).toContain('/ # ');
    return { session, master, reader, changes, untilWait, shown, type };
  });

  shellTest('sh -i hands cat the foreground and takes it back on Ctrl-C', async ({ shell }) => {
    const { session, master, reader, untilWait, shown, type } = shell;
    // A drain before wait subscribes must also wake it.
    await session.wait();
    await untilWait();
    const pending = session.wait();
    type('/bin/busybox cat\r');
    await pending;
    await untilWait();
    expect(await shown()).toContain('cat');
    type('typed\r');
    await untilWait();
    expect(await shown()).toContain('typed\r\ntyped\r\n');
    type('\x03');
    await untilWait();
    expect(await shown()).toContain('/ # ');
    type('echo status $?\r');
    await untilWait();
    expect(await shown()).toContain('\r\nstatus 130\r\n/ # ');
    master.resize(43, 123);
    type('/bin/busybox stty size < /dev/tty\r');
    await untilWait();
    expect(await shown()).toContain('\r\n43 123\r\n/ # ');
    type('exit\r');
    await untilWait(true);
    expect(await shown()).toContain('exit');
    expect((await reader.read()).done).toBe(true);
    await expect(master.ready()).rejects.toMatchObject({ code: 'EIO' });
    master.close();
  });

  shellTest('Ctrl-Z stops cat, fg resumes it and bg stops its pending read with SIGTTIN', async ({ shell }) => {
    const { changes, untilWait, shown, type } = shell;
    const enter = async (input: string): Promise<string> => {
      type(input);
      await untilWait();
      return shown();
    };
    const cat = FIRST_PID + 1;
    const stopped = [cat, cat, 0x147f], continued = [cat, cat, 0xffff], backgroundRead = [cat, cat, 0x157f];
    expect(await enter('/bin/busybox cat\r')).toContain('cat');
    expect(await enter('\x1a')).toContain('/ # ');
    expect(changes.splice(0)).toEqual([stopped]);
    expect(await enter('fg\r')).toContain('cat');
    expect(changes.splice(0)).toEqual([continued]);
    expect(await enter('first\r')).toContain('first\r\nfirst\r\n');
    expect(await enter('\x1a')).toContain('/ # ');
    expect(changes.splice(0)).toEqual([stopped]);
    expect(await enter('bg\r')).toContain('/ # ');
    expect(changes.splice(0)).toEqual([continued, backgroundRead]);
    expect(await enter('jobs\r')).toContain('Stopped');
    expect(await enter('fg\r')).toContain('cat');
    expect(changes.splice(0)).toEqual([continued]);
    expect(await enter('second\r')).toContain('second\r\nsecond\r\n');
    expect(await enter('\x04')).toContain('/ # ');
    type('exit\r');
    await untilWait(true);
  });

  test('input leaves the only reader stopped until master close continues it and delivers SIGHUP', async ({ loaded }) => {
    const host = memoryHost(), changes: number[] = [];
    host.jobChange = (_pid, _pgid, word) => { changes.push(word); };
    using session = await start({ ...loaded, host, elf: READ_GUESTS[0][1], argv: ['guest'], stdioPty });
    const master = session.ptyMaster!;
    waitForInput(session);
    expect(session.sendSignal('SIGSTOP')).toBe(true);
    waitForInput(session);
    expect(master.write(encode('x\r'))).toBe(2);
    waitForInput(session);
    const waiting = session.wait();
    master.close();
    await waiting;
    expect(changes).toEqual([0x137f]);
    expect(session.step(STEP_LIMIT)).toMatchObject({ kind: 'signal', signal: 'SIGHUP' });
    expect(changes).toEqual([0x137f, 0xffff]);
  });

  test('full, sparse and compact restores keep unread echo and a partial canonical line', async ({ loaded, busybox }) => {
    using original = await start({ ...loaded, host: memoryHost(), elf: busybox, argv: ['busybox', 'head', '-n', '1'], stdioPty, compactReserveBytes: 8 << 20 });
    waitForInput(original);
    expect(original.ptyMaster!.write(encode('part'))).toBe(4);
    waitForInput(original);
    const full = original.snapshot(), compact = original.compactSnapshot();
    for (const [suffix, options] of [
      ['A', { snapshot: full }],
      ['B', { snapshot: sparse(full) }],
      ['C', { snapshot: compact, pageSource: compactPageSource(compact) }],
    ] as const) {
      using branch = await restore({ ...loaded, ...options, host: memoryHost() });
      const master = branch.ptyMaster!, reader = master.readable.getReader();
      expect((await reader.read()).value).toEqual(encode('part'));
      expect(master.write(encode(suffix + '\r'))).toBe(2);
      expect(await drive(branch, { budget: STEP_LIMIT })).toEqual({ kind: 'exit', code: 0 });
      expect((await reader.read()).value).toEqual(encode(suffix + '\r\npart' + suffix + '\r\n'));
      expect((await reader.read()).done).toBe(true);
    }
  });

  test('restoring an ended run drains the master and rejects readiness without stepping', async ({ loaded }) => {
    using original = await start({ ...loaded, host: memoryHost(), elf: READ_GUESTS[0][1], argv: ['guest'], stdioPty });
    expect(original.ptyMaster!.write(encode('a\n'))).toBe(2);
    expect(original.step(STEP_LIMIT)).toEqual({ kind: 'exit', code: 2 });
    using restored = await restore({ ...loaded, host: memoryHost(), snapshot: original.snapshot() });
    const master = restored.ptyMaster!, reader = master.readable.getReader();
    expect((await reader.read()).value).toEqual(encode('a\r\na\r\n'));
    await Promise.all([
      expect(reader.read()).resolves.toMatchObject({ done: true }),
      expect(master.ready()).rejects.toMatchObject({ code: 'EIO' }),
    ]);
  });

  test('restoring a live run with no slave open still allows echo', async ({ loaded }) => {
    const elf = tinyElf([movz(8, 57), movz(0, 0), SVC, movz(0, 1), SVC, movz(0, 2), SVC, B_SELF]);
    using original = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], stdioPty });
    expect(original.step(10000)).toEqual({ kind: 'yield' });
    using restored = await restore({ ...loaded, host: memoryHost(), snapshot: original.snapshot() });
    const master = restored.ptyMaster!, reader = master.readable.getReader();
    await master.ready();
    expect(master.write(encode('a'))).toBe(1);
    expect((await reader.read()).value).toEqual(encode('a'));
  });

  test.for(['with', 'without'])('a driver stop finishes the pipe and survives restore %s the master end export', async (mode, { moduleBytes }) => {
    const module = mode === 'with' ? moduleBytes : withExports(moduleBytes, (entries) => entries.filter((e) => e.name !== 'armu_wasm_linux_pty_master_ended'));
    const host: StartOptions['host'] = memoryHost();
    delete host.wait;
    using s = await start({ module, host, elf: READ_GUESTS[0][1], argv: ['guest'], stdioPty, compactReserveBytes: 8 << 20 });
    const master = s.ptyMaster!;
    expect(master.write(encode('a'))).toBe(1);
    const chunks: Uint8Array[] = [];
    const [outcome] = await Promise.all([
      drive(s, { budget: STEP_LIMIT }),
      master.readable.pipeTo(new WritableStream({ write(bytes) { chunks.push(bytes); } })),
    ]);
    expect(outcome).toMatchObject({ kind: 'stop', reason: 'host' });
    expect(chunks).toEqual([encode('a')]);
    await expect(master.ready()).rejects.toMatchObject({ code: 'EIO' });
    const resumed = memoryHost();
    resumed.wait = () => { throw new Error('a stopped session waited for input'); };
    using restored = await restore({ module, host: resumed, snapshot: s.snapshot() });
    await expect(restored.ptyMaster!.ready()).rejects.toMatchObject({ code: 'EIO' });
    expect((await restored.ptyMaster!.readable.getReader().read()).done).toBe(true);
    expect(await drive(restored, { budget: STEP_LIMIT })).toEqual(outcome);
    expect(restored.step(STEP_LIMIT)).toEqual(outcome);
    expect(s.step(STEP_LIMIT)).toEqual(outcome);
    expect(restored.sendSignal(0)).toBe(false);
    expect(() => s.compactSnapshot()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
  });

  test('a starting descriptor preserves stdout across PTY setup without close-on-exec', async ({ loaded }) => {
    const elf = tinyElf([movz(0, 9), movz(1, 1), movz(8, 25), SVC, movz(8, 94), SVC]);
    using s = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], fds: [[9, 1]], stdioPty });
    expect(() => s.installFd(9, 2)).toThrow(expect.objectContaining({ code: 'EEXIST' }));
    s.installFd(8, 1);
    expect(s.step(STEP_LIMIT)).toMatchObject({ kind: 'exit', code: 0 });
    expect(() => s.installFd(7, 2)).toThrow(expect.objectContaining({ code: 'EPERM' }));
  });

  test('master attributes are copied and take effect before the first step', async ({ loaded }) => {
    using s = await start({ ...loaded, host: memoryHost(), elf: READ_GUESTS[0][1], argv: ['guest'], stdioPty });
    const master = s.ptyMaster!, t = master.getattr();
    expect(t).toMatchObject({ c_iflag: 0x500, c_lflag: 0x8a3b, c_ispeed: 38400 });
    t.c_cc[18] = 99;
    t.c_lflag &= ~10;
    expect(master.getattr().c_cc[18]).toBe(0);
    master.setattr(t);
    expect(master.getattr()).toEqual(t);
    expect(() => master.setattr({ ...t, c_cc: new Uint8Array(18) })).toThrow(RangeError);
    master.close();
    expect(() => master.getattr()).toThrow(expect.objectContaining({ code: 'EBADF' }));
  });

  test('a driver stop keeps its message and pid without a master', async ({ loaded }) => {
    const elf = tinyElf([movz(16, 16), 0xf2d00010, 0xd63f0200]);
    using s = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], hostcallRegionSize: 4096 });
    const outcome = await drive(s, { budget: STEP_LIMIT });
    expect(outcome).toMatchObject({ kind: 'stop', reason: 'host', pid: FIRST_PID });
    const thin = sparse(s.snapshot());
    for (const snapshot of [thin, dense(thin)]) {
      using restored = await restore({ ...loaded, host: memoryHost(), snapshot });
      expect(await drive(restored, { budget: 0 })).toEqual(outcome);
      expect(restored.step(STEP_LIMIT)).toEqual(outcome);
    }
  });

  test('a driver stop at an unanswered host call rejects pending readiness', async ({ loaded }) => {
    const elf = tinyElf([movz(16, 16), 0xf2d00010, 0xd63f0200]);
    using s = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], hostcallRegionSize: 4096, stdioPty });
    const master = s.ptyMaster!, line = encode('x'.repeat(4095) + '\n');
    for (let i = 0; i < 5; ++i) expect(master.write(line)).toBe(4096);
    const pending = master.ready();
    expect(await drive(s, { budget: STEP_LIMIT })).toMatchObject({ kind: 'stop', reason: 'host' });
    expect(() => master.write(encode('a'))).toThrow(expect.objectContaining({ code: 'EIO' }));
    expect(() => master.resize(25, 80)).toThrow(expect.objectContaining({ code: 'EIO' }));
    await expect(pending).rejects.toMatchObject({ code: 'EIO' });
  });

  test('backpressure leaves the suffix with the writer and wakes a blocked drive on drain', async ({ loaded, busybox }) => {
    using s = await start({ ...loaded, host: memoryHost(), elf: busybox, argv: ['busybox', 'cat'], stdioPty });
    const master = s.ptyMaster!, reader = master.readable.getReader();
    const line = encode('a'.repeat(4095) + '\n');
    for (let i = 0; i < 5; i++) expect(master.write(line)).toBe(4096);
    expect(master.write(line)).toBe(0);
    const writable = master.ready();
    const running = drive(s, { budget: STEP_LIMIT });
    for (let i = 0; i < 2; i++) expect((await reader.read()).value).toHaveLength(4096);
    await writable;
    expect(master.write(encode('\x04'))).toBe(1);
    let count = 8192;
    for (let i = 0; i < 16; i++) {
      const next = await reader.read();
      if (next.done) break;
      count += next.value.length;
    }
    expect(await running).toEqual({ kind: 'exit', code: 0 });
    expect(count).toBe(10 * 4097);
  });

  test('close and run end reject readiness while the input queue is full', async ({ loaded, busybox }) => {
    for (const close of [false, true]) {
      using session = await start({ ...loaded, host: memoryHost(), elf: busybox, argv: ['busybox', 'true'], stdioPty });
      const master = session.ptyMaster!, line = encode('x'.repeat(4095) + '\n');
      for (let i = 0; i < 5; ++i) expect(master.write(line)).toBe(4096);
      const pending = master.ready();
      if (close) master.close();
      else expect(session.step(STEP_LIMIT)).toEqual({ kind: 'exit', code: 0 });
      await expect(pending).rejects.toMatchObject({ code: close ? 'EBADF' : 'EIO' });
    }
  });

  test('cancel hangs up and free rejects a pending read', async ({ loaded, busybox }) => {
    const options = { ...loaded, elf: busybox, argv: ['busybox', 'cat'], stdioPty };
    using first = await start({ ...options, host: memoryHost() });
    waitForInput(first);
    await first.ptyMaster!.readable.cancel();
    expect(first.step(STEP_LIMIT)).toMatchObject({ kind: 'signal', signal: 'SIGHUP' });
    expect(() => first.ptyMaster!.write(encode('x'))).toThrow(expect.objectContaining({ code: 'EBADF' }));
    const second = await start({ ...options, host: memoryHost() });
    const read = second.ptyMaster!.readable.getReader().read();
    await Promise.resolve();
    second.free();
    await expect(read).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
  });

  test('input runs the clock under the session guard and a failure rejects a pending read', async ({ loaded }) => {
    const host = memoryHost();
    using s = await start({ ...loaded, host, elf: READ_GUESTS[0][1], argv: ['guest'], stdioPty });
    const master = s.ptyMaster!, pending = master.readable.getReader().read();
    await Promise.resolve();
    host.clock = () => {
      expect(() => s.step(1)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_BUSY' }));
      throw new Error('clock failed');
    };
    expect(() => master.write(encode('a'))).toThrow('clock failed');
    expect(s.state).toBe('failed');
    await expect(pending).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
  });

  test('restoring a closed master leaves it closed', async ({ loaded }) => {
    using s = await start({ ...loaded, host: memoryHost(), elf: READ_GUESTS[1][1], argv: ['guest'], stdioPty });
    waitForInput(s);
    s.ptyMaster!.close();
    using restored = await restore({ ...loaded, snapshot: s.snapshot(), host: memoryHost() });
    expect(restored.ptyMaster).toBeNull();
    expect(restored.step(STEP_LIMIT)).toMatchObject({ kind: 'signal', signal: 'SIGHUP' });
  });

  test('conflicting host choices and invalid sizes are refused by name', async ({ loaded, busybox, ownHost }) => {
    const options = { ...loaded, elf: busybox, argv: ['busybox'], stdioPty, host: memoryHost() };
    await expect(run(options)).rejects.toThrow(/stdioPty.*run/);
    await expect(start({ ...options, core: { size: 0, read: () => new Uint8Array() } })).rejects.toThrow(/stdioPty.*core/);
    await expect(start({ ...options, stdioPty: { rows: 1.5, columns: 80 } })).rejects.toThrow(/stdioPty/);
    await expect(start({ ...options, host: memoryHost({ stdin: encode('') }) })).rejects.toThrow(/stdioPty.*stdin/);
    await expect(start({ ...options, host: ownHost(nodeHost({ stdout: () => {} })) })).rejects.toThrow(/stdioPty.*stdout/);
    const device = { rdev: 0x500 };
    const streams = withDevices(memoryHost(), { streams: device });
    await expect(start({ ...options, host: withDevices(streams, {}) })).rejects.toThrow(/stdioPty.*streams/);
    await expect(start({ ...options, host: withDevices(memoryHost(), { '/dev/tty': device }) })).rejects.toThrow(/stdioPty.*tty/);
    await expect(start({ ...options, host: withDevices(memoryHost(), { '/dev/other': device }) })).rejects.toThrow(/host_devices.*tty/);
  });
});

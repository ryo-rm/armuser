// The line discipline of terminal() (packages/linux/src/devices/terminal.ts): bytes in through input, what read returns, what output receives and which signal is raised.
import { describe, expect, test } from 'vitest';
import { terminal, type Terminal } from '@armuser/linux/devices';
import type { IoctlCall } from '@armuser/linux';

const EAGAIN = -11, ENOTTY = -25;
const TCGETS = 0x5401, TCSETS = 0x5402, TCSETSF = 0x5404, TCFLSH = 0x540b, TIOCSCTTY = 0x540e, TIOCGPGRP = 0x540f, TIOCSPGRP = 0x5410;
const TIOCGWINSZ = 0x5413, TIOCSWINSZ = 0x5414, TIOCGSID = 0x5429, FIONREAD = 0x541b;
const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
const dec = (b: Uint8Array): string => new TextDecoder().decode(b);

interface Rig { term: Terminal; out: () => string; signals: [number, number][]; changes: () => number }
function rig(): Rig {
  const chunks: string[] = [], signals: [number, number][] = [];
  let changes = 0;
  const term = terminal({ output: (b) => chunks.push(dec(b)), signal: (sig, pgid) => signals.push([sig, pgid]), changed: () => { changes++; }, group: 7 });
  return { term, out: () => chunks.join(''), signals, changes: () => changes };
}

// One call of ioctl with 64 bytes of guest memory at address 0x1000: the memory is what the request reads, and what it wrote is returned.
function ask(term: Terminal, request: number, memory: Uint8Array = new Uint8Array(64), pid = 5, arg = 0x1000n): { result: number; memory: Uint8Array } {
  const call: IoctlCall = {
    pid, tid: pid, request, arg, bits: 64, status: 0,
    read: (_addr, bytes) => (bytes.set(memory.subarray(0, bytes.length)), 0),
    write: (_addr, bytes) => (memory.set(bytes), 0),
  };
  return { result: term.ioctl!(call), memory };
}
const take = (term: Terminal, size = 64): { n: number; text: string } => {
  const buf = new Uint8Array(size), n = term.read!(buf);
  return { n, text: dec(buf.subarray(0, Math.max(n, 0))) };
};
const word = (value: number): Uint8Array => new Uint8Array(new Uint32Array([value]).buffer);

// The 36 bytes of TCGETS on a new terminal; `termios` is the same with the local flags (bytes 12 and 13), VTIME (byte 22) and VMIN (byte 23) replaced.
// Local flags: 0x8a3b cooked, 0x8a33 without ECHO, 0x8a2b without ECHOE, 0x823b without ECHOKE, 0x821b without ECHOK and ECHOKE, 0x8a3a without ISIG,
// 0x8a39 without ICANON, 0x8a31 without ICANON and ECHO.
const COOKED = Uint8Array.of(0x02, 0x65, 0, 0, 5, 0, 0, 0, 0xbd, 0, 0, 0, 0x3b, 0x8a, 0, 0, 0, 3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0);
const NO_OPOST = Uint8Array.of(0x02, 0x65, 0, 0, 0, 0, 0, 0, 0xbd, 0, 0, 0, 0x3b, 0x8a, 0, 0, 0, 3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0);
const termios = (lflag: number, min = 1, time = 0): Uint8Array => {
  const bytes = COOKED.slice();
  bytes.set([lflag & 0xff, lflag >> 8], 12);
  bytes.set([time, min], 22);
  return bytes;
};
const put = (term: Terminal, bytes: Uint8Array, request = TCSETS): void => void ask(term, request, bytes);
const raw = (term: Terminal, min: number, time = 0): void => put(term, termios(0x8a31, min, time));

describe('in canonical mode', () => {
  test.for([
    ['a line is read with its newline', 'ab\n', 'ab\n'],
    ['a carriage return is a newline', 'ab\r', 'ab\n'],
    ['erase removes the last character', 'ab\x7fc\n', 'ac\n'],
    ['kill removes the line', 'abc\x15d\n', 'd\n'],
    ['word erase removes the last word and the blanks after it', 'foo bar \x17x\n', 'foo x\n'],
    ['word erase stops at a character that is not a letter, a digit or an underscore', 'cd /usr/bin\x17x\n', 'cd /usr/x\n'],
    ['word erase removes a trailing symbol with the word before it', 'foo/\x17x\n', 'x\n'],
    ['erase on an empty line does nothing', '\x7fa\n', 'a\n'],
    ['erase removes a whole UTF-8 character', 'a\u00e9\x7fb\n', 'ab\n'],
  ] as const)('%s', ([, typed, read]) => {
    const { term } = rig();
    term.input(enc(typed));
    expect(take(term).text).toBe(read);
  });

  test.for([
    ['a typed line', 'ab\n', 'ab\r\n'],
    ['erase', 'ab\x7f', 'ab\b \b'],
    ['kill', 'ab\x15', 'ab\b \b\b \b'],
    ['a control character', '\x01', '^A'],
    ['a control character erased', '\x01\x7f', '^A\b \b\b \b'],
    ['a tab erased', '\t\x7f', '\t\b\b\b\b\b\b\b\b'],
    ['a tab and a letter erased', 'a\t\x7f', 'a\t\b\b\b\b\b\b\b'],
    ['end of file', 'ab\x04', 'ab'],
    ['kill on an empty line', '\x15', ''],
  ] as const)('echoes %s', ([, typed, echoed]) => {
    const { term, out } = rig();
    term.input(enc(typed));
    expect(out()).toBe(echoed);
  });

  test.for([
    ['kill with ECHO off', termios(0x8a33), 'ab\x15', ''],
    ['kill without ECHOE', termios(0x8a2b), 'ab\x15', 'ab^U\r\n'],
    ['kill without ECHOKE', termios(0x823b), 'ab\x15', 'ab^U\r\n'],
    ['kill without ECHOK and ECHOKE', termios(0x821b), 'ab\x15', 'ab^U'],
    ['kill on an empty line without ECHOKE', termios(0x823b), '\x15', ''],
  ] as const)('echoes %s as Linux does', ([, flags, typed, echoed]) => {
    const { term, out } = rig();
    put(term, flags);
    term.input(enc(typed));
    expect(out()).toBe(echoed);
  });

  test('read has nothing before the newline', () => {
    const { term } = rig();
    term.input(enc('ab'));
    expect(take(term).n).toBe(EAGAIN);
  });

  test('a read of one byte takes the line in pieces', () => {
    const { term } = rig();
    term.input(enc('ab\n'));
    expect([take(term, 1).text, take(term, 1).text, take(term, 1).text]).toEqual(['a', 'b', '\n']);
  });

  test('two lines are two reads', () => {
    const { term } = rig();
    term.input(enc('a\nb\n'));
    expect([take(term).text, take(term).text]).toEqual(['a\n', 'b\n']);
  });

  test('end of file on an empty line is a read of 0 bytes, once', () => {
    const { term } = rig();
    term.input(enc('\x04'));
    expect([take(term).n, take(term).n]).toEqual([0, EAGAIN]);
  });

  test('end of file after text ends the line without a newline', () => {
    const { term } = rig();
    term.input(enc('ab\x04'));
    expect([take(term).text, take(term).n]).toEqual(['ab', EAGAIN]);
  });
});

describe('signals', () => {
  test.for([['^C', '\x03', 2, '^C'], ['^\\', '\x1c', 3, '^\\']] as const)('%s raises the signal for the foreground group and drops the line', ([, typed, sig, echoed]) => {
    const { term, signals, out } = rig();
    term.input(enc(`ab${typed}`));
    expect(signals).toEqual([[sig, 7]]);
    expect(out()).toBe(`ab${echoed}`);
    expect(take(term).n).toBe(EAGAIN);
  });

  test('^C is an ordinary byte when ISIG is off', () => {
    const { term, signals } = rig();
    put(term, termios(0x8a3a));
    term.input(enc('\x03\n'));
    expect([signals, take(term).text]).toEqual([[], '\x03\n']);
  });

  test('^C raises the signal in raw mode too', () => {
    const { term, signals } = rig();
    raw(term, 1);
    term.input(enc('\x03'));
    expect(signals).toEqual([[2, 7]]);
  });

  test('resizing raises SIGWINCH for the foreground group', () => {
    const { term, signals } = rig();
    term.resize(100, 40);
    expect(signals).toEqual([[28, 7]]);
  });

  test('resizing to the same size raises nothing', () => {
    const { term, signals } = rig();
    term.resize(80, 24);
    expect(signals).toEqual([]);
  });

  test('TIOCSWINSZ to a new size raises SIGWINCH after the call has returned', async () => {
    const { term, signals } = rig();
    ask(term, TIOCSWINSZ, Uint8Array.of(30, 0, 90, 0, 0, 0, 0, 0));
    const during = [...signals];
    await Promise.resolve();
    expect([during, signals]).toEqual([[], [[28, 7]]]);
  });
});

describe('in raw mode', () => {
  test('input is read as it comes, without echo', () => {
    const { term, out } = rig();
    raw(term, 1);
    term.input(enc('ab\r'));
    expect([take(term).text, out()]).toEqual(['ab\n', '']);
  });

  test('VMIN 3 waits for three bytes', () => {
    const { term } = rig();
    raw(term, 3);
    term.input(enc('ab'));
    const before = take(term).n;
    term.input(enc('c'));
    expect([before, take(term).text]).toEqual([EAGAIN, 'abc']);
  });

  test('VMIN 0 and VTIME 0 returns 0 bytes when nothing is there', () => {
    const { term } = rig();
    raw(term, 0);
    expect(take(term).n).toBe(0);
  });

  test('a read takes no more than the buffer holds', () => {
    const { term } = rig();
    raw(term, 1);
    term.input(enc('abc'));
    expect([take(term, 2).text, take(term, 2).text]).toEqual(['ab', 'c']);
  });

  test('echo with ICANON off still echoes when ECHO is on', () => {
    const { term, out } = rig();
    put(term, termios(0x8a39));
    term.input(enc('a'));
    expect(out()).toBe('a');
  });

  test('turning ICANON off makes the half-typed line readable', () => {
    const { term } = rig();
    term.input(enc('ab'));
    raw(term, 1);
    expect(take(term).text).toBe('ab');
  });
});

describe('the timeout of VTIME', () => {
  // The terminal has no clock of its own: the embedder says how much time has passed.
  function timed() {
    let changes = 0;
    const term = terminal({ output: () => {}, signal: () => {}, changed: () => { changes++; } });
    return { term, changes: () => changes };
  }

  test('VMIN 0, VTIME 5 reads 0 bytes once 500 ms have passed', () => {
    const { term, changes } = timed();
    raw(term, 0, 5);
    const before = take(term).n;
    term.advance(500);
    expect([before, changes() > 0, take(term).n]).toEqual([EAGAIN, true, 0]);
  });

  test('VMIN 0, VTIME 5 still waits after 499 ms', () => {
    const { term } = timed();
    raw(term, 0, 5);
    take(term);
    term.advance(499);
    expect(take(term).n).toBe(EAGAIN);
  });

  test('VMIN 2, VTIME 5 returns the one byte it has once 500 ms have passed', () => {
    const { term } = timed();
    raw(term, 2, 5);
    term.input(enc('a'));
    const before = take(term).n;
    term.advance(500);
    expect([before, take(term).text]).toEqual([EAGAIN, 'a']);
  });
});

describe('write', () => {
  test('turns a newline into a carriage return and a newline', () => {
    const { term, out } = rig();
    expect([term.write!(enc('a\nb')), out()]).toEqual([3, 'a\r\nb']);
  });

  test('passes the bytes as they are without OPOST', () => {
    const { term, out } = rig();
    put(term, NO_OPOST);
    term.write!(enc('a\nb'));
    expect(out()).toBe('a\nb');
  });
});

describe('poll', () => {
  test.for([
    ['nothing is readable before a newline', 'ab', 4],
    ['a line is readable', 'ab\n', 5],
  ] as const)('%s', ([, typed, ready]) => {
    const { term } = rig();
    term.input(enc(typed));
    expect(term.poll!(5)).toBe(ready);
  });

  test('in raw mode a byte is readable', () => {
    const { term } = rig();
    raw(term, 1);
    term.input(enc('a'));
    expect(term.poll!(1)).toBe(1);
  });

  test('only the events asked for are reported', () => {
    const { term } = rig();
    expect(term.poll!(1)).toBe(0);
  });
});

describe('the input queue', () => {
  const available = (term: Terminal): number => new DataView(ask(term, FIONREAD).memory.buffer).getInt32(0, true);

  test('raw input beyond 4095 bytes is dropped', () => {
    const { term } = rig();
    raw(term, 1);
    term.input(new Uint8Array(5000).fill(97));
    expect(available(term)).toBe(4095);
  });

  test('lines beyond 4095 bytes are dropped', () => {
    const { term } = rig();
    term.input(new Uint8Array(5000).fill(10));
    expect(available(term)).toBe(4095);
  });

  test('a line longer than the queue is cut and still ends with its newline', () => {
    const { term } = rig();
    term.input(new Uint8Array(5000).fill(97));
    term.input(enc('\r'));
    const { n, text } = take(term, 8192);
    expect([n, text.slice(-2)]).toEqual([4096, 'a\n']);
  });

  test('a read frees room for more input', () => {
    const { term } = rig();
    raw(term, 1);
    term.input(new Uint8Array(5000).fill(97));
    take(term, 100);
    term.input(new Uint8Array(200).fill(98));
    expect(available(term)).toBe(4095);
  });
});

describe('resize', () => {
  test.for([[70000, 24], [80, -1], [80.5, 24]] as const)('%j is refused', ([cols, rows]) => {
    const { term } = rig();
    expect(() => term.resize(cols, rows)).toThrow(RangeError);
  });
});

describe('changed', () => {
  test('is called when input arrives', () => {
    const { term, changes } = rig();
    term.input(enc('a'));
    expect(changes()).toBe(1);
  });

  test('is not called for an empty input', () => {
    const { term, changes } = rig();
    term.input(new Uint8Array(0));
    expect(changes()).toBe(0);
  });
});

describe('ioctl', () => {
  test('TCGETS answers 36 bytes of cooked mode', () => {
    const { term } = rig();
    const { result, memory } = ask(term, TCGETS);
    expect(result).toBe(0);
    expect(memory.subarray(0, 36)).toEqual(Uint8Array.of(
      0x02, 0x65, 0, 0,  5, 0, 0, 0,  0xbd, 0, 0, 0,  0x3b, 0x8a, 0, 0,  0,
      3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0));
  });

  test('TCSETS and TCGETS round trip', () => {
    const { term } = rig();
    const sent = new Uint8Array(64);
    sent.set(word(0x100), 0);
    sent.set(word(0x4), 4);
    sent.set(word(0xbf), 8);
    sent.set(word(0x3), 12);
    sent.set(Uint8Array.of(9, 8, 7), 17);
    expect(ask(term, TCSETS, sent).result).toBe(0);
    expect(ask(term, TCGETS).memory.subarray(0, 36)).toEqual(sent.subarray(0, 36));
  });

  test('TCSETSF drops the input not read yet', () => {
    const { term } = rig();
    term.input(enc('a\n'));
    put(term, COOKED, TCSETSF);
    expect(take(term).n).toBe(EAGAIN);
  });

  test('TIOCGWINSZ answers 24 rows and 80 columns, and the size after resize', () => {
    const { term } = rig();
    const first = ask(term, TIOCGWINSZ).memory.slice(0, 8);
    term.resize(132, 50);
    expect([first, ask(term, TIOCGWINSZ).memory.slice(0, 8)]).toEqual([
      Uint8Array.of(24, 0, 80, 0, 0, 0, 0, 0), Uint8Array.of(50, 0, 132, 0, 0, 0, 0, 0)]);
  });

  test('TIOCSWINSZ sets the size TIOCGWINSZ answers', () => {
    const { term } = rig();
    const size = Uint8Array.of(30, 0, 90, 0, 1, 0, 2, 0);
    ask(term, TIOCSWINSZ, size);
    expect(ask(term, TIOCGWINSZ).memory.slice(0, 8)).toEqual(size);
  });

  test('FIONREAD counts the bytes of complete lines', () => {
    const { term } = rig();
    term.input(enc('ab\ncd'));
    expect(new DataView(ask(term, FIONREAD).memory.buffer).getInt32(0, true)).toBe(3);
  });

  test('TCFLSH of the input queue drops what is unread', () => {
    const { term } = rig();
    term.input(enc('a\n'));
    expect([ask(term, TCFLSH, new Uint8Array(64), 5, 0n).result, take(term).n]).toEqual([0, EAGAIN]);
  });

  test('the foreground group is 7 at the start and is the one TIOCSPGRP stored', () => {
    const { term, signals } = rig();
    const first = new DataView(ask(term, TIOCGPGRP).memory.buffer).getInt32(0, true);
    ask(term, TIOCSPGRP, Uint8Array.of(42, 0, 0, 0));
    const second = new DataView(ask(term, TIOCGPGRP).memory.buffer).getInt32(0, true);
    term.input(enc('\x03'));
    expect([first, second, signals]).toEqual([7, 42, [[2, 42]]]);
  });

  test('without a group, a signal of the terminal goes to nobody and TIOCGPGRP is ENOTTY', () => {
    const signals: [number, number][] = [];
    const term = terminal({ output: () => {}, signal: (sig, pgid) => signals.push([sig, pgid]), changed: () => {} });
    ask(term, TIOCGWINSZ, new Uint8Array(64), 40);
    term.input(enc('\x03'));
    term.resize(100, 40);
    expect([signals, ask(term, TIOCGPGRP, new Uint8Array(64), 41).result]).toEqual([[], ENOTTY]);
  });

  test('TIOCSPGRP sets the group a terminal that had none signals', () => {
    const signals: [number, number][] = [];
    const term = terminal({ output: () => {}, signal: (sig, pgid) => signals.push([sig, pgid]), changed: () => {} });
    ask(term, TIOCSPGRP, Uint8Array.of(42, 0, 0, 0));
    term.input(enc('\x03'));
    expect(signals).toEqual([[2, 42]]);
  });

  test('TIOCSPGRP with a group 0 is ESRCH and a negative one EINVAL', () => {
    const { term } = rig();
    expect([ask(term, TIOCSPGRP, Uint8Array.of(0, 0, 0, 0)).result, ask(term, TIOCSPGRP, Uint8Array.of(255, 255, 255, 255)).result]).toEqual([-3, -22]);
  });

  test('TIOCSCTTY makes the caller the session and the foreground group', () => {
    const { term } = rig();
    const before = ask(term, TIOCGSID).result;
    const attached = ask(term, TIOCSCTTY, new Uint8Array(64), 9).result;
    expect([before, attached, new DataView(ask(term, TIOCGSID).memory.buffer).getInt32(0, true), new DataView(ask(term, TIOCGPGRP).memory.buffer).getInt32(0, true)])
      .toEqual([ENOTTY, 0, 9, 9]);
  });

  test('a request it does not know is ENOTTY', () => {
    const { term } = rig();
    expect(ask(term, 0x5401 + 0x100).result).toBe(ENOTTY);
  });

  test('a failure of the guest memory is the answer', () => {
    const { term } = rig();
    const call: IoctlCall = { pid: 1, tid: 1, request: TCGETS, arg: 0n, bits: 32, status: 0, read: () => -14, write: () => -65536 };
    expect(term.ioctl!(call)).toBe(-65536);
  });
});

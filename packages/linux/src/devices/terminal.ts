// A terminal for a guest: termios, the line discipline, the window size and the foreground group, kept by the host (packages/linux/README.md, "Devices").
// The layer knows none of it: it forwards ioctl, read and poll of the device.
import type { IoctlCall } from '../host.js';
import type { Device } from './overlay.js';
import * as t from './termios.js';

const EAGAIN = 11, POLLIN = 1, POLLOUT = 4;
// The room of the input queue of Linux (N_TTY_BUF_SIZE less one): what comes in beyond it is lost, but for the end of the only line (termios(3)).
const QUEUE_MAX = 4095;

export interface TerminalOptions {
  /** Receives what the guest writes and what the terminal echoes, after output processing. The bytes are valid during the call only. */
  output(bytes: Uint8Array): void;
  /** Receives a signal for the foreground process group: INT and QUIT for the characters of the terminal, WINCH for a new size. The WINCH of a size that a guest sets (TIOCSWINSZ) comes in a microtask after the step, so `Session.sendSignal` can be called here; the run may have ended by then. */
  signal(signal: number, pgid: number): void;
  /** Called whenever a read or a poll of the terminal may answer differently than before. */
  changed(): void;
  /** The foreground process group until a guest sets another with TIOCSPGRP or TIOCSCTTY: the group of the run's first process. Until a group is known, `signal` is not called and TIOCGPGRP answers ENOTTY. */
  group?: number;
}

export interface Terminal extends Device {
  /** Bytes typed by the user. */
  input(bytes: Uint8Array): void;
  /** A new window size, in character cells. The foreground group gets SIGWINCH when it differs from the one before. */
  resize(cols: number, rows: number): void;
  /** Tells the terminal that `ms` milliseconds have passed on the clock of the run. A read with VTIME set ends when VTIME tenths of a second have passed in this way. */
  advance(ms: number): void;
}

export function terminal(options: TerminalOptions): Terminal {
  const { output, signal, changed } = options;
  const termios = t.defaultTermios(), tv = new DataView(termios.buffer);
  const winsize = new DataView(new ArrayBuffer(t.WINSIZE_SIZE));
  winsize.setUint16(0, 24, true);
  winsize.setUint16(2, 80, true);
  let group = options.group ?? 0, session = 0;

  // Canonical mode: ready holds the committed bytes, units the length of each committed piece (0 for an end of file); line is what is still being edited.
  // Other modes: ready holds the bytes and units is empty.
  let ready: number[] = [], units: number[] = [], line: number[] = [];
  let column = 0, lineColumn = 0;
  let head = 0;
  let elapsed = 0, deadline: number | undefined, expired = false;
  let pending: number[] = [];

  const iflag = (): number => tv.getUint32(t.IFLAG, true);
  const oflag = (): number => tv.getUint32(t.OFLAG, true);
  const lflag = (): number => tv.getUint32(t.LFLAG, true);
  const cc = (i: number): number => termios[t.CC + i];
  const isCharacter = (c: number, i: number): boolean => c === cc(i) && c !== 0;
  const canonical = (): boolean => (lflag() & t.ICANON) !== 0;

  const advance = (c: number): void => {
    if (c === 10 && (oflag() & t.ONLCR)) column = 0;
    else if (c === 13) column = 0;
    else if (c === 8) column = Math.max(0, column - 1);
    else if (c === 9) column = (column | 7) + 1;
    else if (c >= 0x20 && c !== 0x7f && !((iflag() & t.IUTF8) && (c & 0xc0) === 0x80)) column++;
  };
  const put = (c: number): void => {
    if (oflag() & t.OPOST) {
      if (c === 10 && (oflag() & t.ONLCR)) { pending.push(13, 10); column = 0; return; }
      if (c === 13 && (oflag() & t.OCRNL)) { pending.push(10); column = 0; return; }
    }
    pending.push(c);
    advance(c);
  };
  const flush = (): void => {
    if (pending.length === 0) return;
    const bytes = Uint8Array.from(pending);
    pending = [];
    output(bytes);
  };
  const isWordByte = (c: number): boolean => (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) || c === 0x5f;
  const isControl = (c: number): boolean => (c < 0x20 && c !== 9 && c !== 10) || c === 0x7f;
  const echo = (c: number): void => {
    if (isControl(c) && (lflag() & t.ECHOCTL)) { put(0x5e); put(c ^ 0x40); } else put(c);
  };
  const columnAfter = (from: number, bytes: number[]): number => {
    let col = from;
    for (const c of bytes) {
      if (c === 9) col = (col | 7) + 1;
      else if (isControl(c) && (lflag() & t.ECHOCTL)) col += 2;
      else if (!((iflag() & t.IUTF8) && (c & 0xc0) === 0x80)) col++;
    }
    return col;
  };
  const eraseOne = (): void => {
    let c = line.pop()!;
    if (iflag() & t.IUTF8) while ((c & 0xc0) === 0x80 && line.length > 0) c = line.pop()!;
    if (!(lflag() & t.ECHO)) return;
    if (!(lflag() & t.ECHOE)) { echo(termios[t.CC + t.VERASE]); return; }
    if (c === 9) {
      for (let n = column - columnAfter(lineColumn, line); n > 0; n--) put(8);
      column = columnAfter(lineColumn, line);
    } else {
      const width = isControl(c) && (lflag() & t.ECHOCTL) ? 2 : 1;
      for (let n = 0; n < width; n++) { pending.push(8, 0x20, 8); }
      column = Math.max(0, column - width);
    }
  };
  const commit = (): void => {
    units.push(line.length);
    ready.push(...line);
    line = [];
  };
  const dropInput = (): void => { ready = []; head = 0; units = []; line = []; };
  const disarm = (): void => { deadline = undefined; expired = false; };
  const arm = (): void => {
    if (deadline !== undefined || expired) return;
    deadline = elapsed + cc(t.VTIME) * 100;
  };
  const queued = (): number => ready.length - head + line.length;
  const raise = (sig: number): void => {
    if (!(lflag() & t.NOFLSH)) dropInput();
    if (group !== 0) signal(sig, group);
  };

  const receive = (byte: number): void => {
    let c = iflag() & t.ISTRIP ? byte & 0x7f : byte;
    if (lflag() & t.ISIG) {
      const sig = isCharacter(c, t.VINTR) ? t.SIGINT : isCharacter(c, t.VQUIT) ? t.SIGQUIT : 0;
      if (sig) {
        if (lflag() & t.ECHO) echo(c);
        raise(sig);
        return;
      }
    }
    if (c === 13) {
      if (iflag() & t.IGNCR) return;
      if (iflag() & t.ICRNL) c = 10;
    } else if (c === 10 && (iflag() & t.INLCR)) c = 13;
    if (!canonical()) {
      if (queued() >= QUEUE_MAX) return;
      ready.push(c);
      if (lflag() & t.ECHO) echo(c);
      return;
    }
    const extended = (lflag() & t.IEXTEN) !== 0;
    if (isCharacter(c, t.VERASE)) { if (line.length > 0) eraseOne(); return; }
    if (isCharacter(c, t.VKILL)) {
      if (line.length === 0) return;
      const visual = (lflag() & (t.ECHO | t.ECHOE | t.ECHOK | t.ECHOKE)) === (t.ECHO | t.ECHOE | t.ECHOK | t.ECHOKE);
      if (visual) while (line.length > 0) eraseOne();
      else {
        line = [];
        if (lflag() & t.ECHO) {
          echo(c);
          if (lflag() & t.ECHOK) put(10);
        }
      }
      return;
    }
    if (extended && isCharacter(c, t.VWERASE)) {
      let word = false;
      while (line.length > 0) {
        const last = line[line.length - 1];
        if (last === 0x20 || last === 9) { if (word) break; }
        else if (isWordByte(last)) word = true;
        else if (word) break;
        eraseOne();
      }
      return;
    }
    if (isCharacter(c, t.VEOF)) {
      if (line.length > 0) commit(); else units.push(0);
      return;
    }
    if (c === 10 || isCharacter(c, t.VEOL) || (extended && isCharacter(c, t.VEOL2))) {
      // A full queue with no complete line could never be read: the end of that line is taken beyond the room.
      if (queued() >= QUEUE_MAX && units.length > 0) return;
      if ((lflag() & t.ECHO) || (c === 10 && (lflag() & t.ECHONL))) echo(c);
      line.push(c);
      commit();
      return;
    }
    if (queued() >= QUEUE_MAX) return;
    if (line.length === 0) lineColumn = column;
    line.push(c);
    if (lflag() & t.ECHO) echo(c);
  };

  const count = (): number => ready.length - head;
  const available = (): number => (canonical() ? units.reduce((sum, n) => sum + n, 0) : count());
  const readable = (): boolean => {
    if (canonical()) return units.length > 0;
    if (cc(t.VTIME) > 0) return count() > 0 || expired;
    return count() >= Math.max(1, cc(t.VMIN));
  };
  const take = (n: number): Uint8Array => {
    const bytes = Uint8Array.from(ready.slice(head, head + n));
    head += n;
    if (head === ready.length) { ready = []; head = 0; } else if (head > QUEUE_MAX) { ready = ready.slice(head); head = 0; }
    return bytes;
  };

  const read = (buf: Uint8Array): number => {
    if (canonical()) {
      if (units.length === 0) return -EAGAIN;
      if (units[0] === 0) { units.shift(); return 0; }
      const n = Math.min(buf.length, units[0]);
      buf.set(take(n));
      units[0] -= n;
      if (units[0] === 0) units.shift();
      return n;
    }
    const min = Math.min(cc(t.VMIN), buf.length), time = cc(t.VTIME);
    const n = Math.min(count(), buf.length);
    const deliver = (): number => { disarm(); buf.set(take(n)); return n; };
    if (time === 0) return min === 0 || count() >= min ? deliver() : -EAGAIN;
    if (min === 0) {
      if (count() > 0) return deliver();
      if (expired) { disarm(); return 0; }
      arm();
      return -EAGAIN;
    }
    if (count() >= min || (count() > 0 && expired)) return deliver();
    if (count() > 0) arm();
    return -EAGAIN;
  };

  const write = (bytes: Uint8Array): number => {
    for (const c of bytes) put(c);
    flush();
    return bytes.length;
  };

  const poll = (events: number): number => ((readable() ? POLLIN : 0) | POLLOUT) & events;

  const readBytes = (call: IoctlCall, size: number): Uint8Array | number => {
    const bytes = new Uint8Array(size), r = call.read(call.arg, bytes);
    return r < 0 ? r : bytes;
  };
  const reply = (call: IoctlCall, bytes: Uint8Array): number => ((r) => (r < 0 ? r : 0))(call.write(call.arg, bytes));
  const int32 = (value: number): Uint8Array => new Uint8Array(new Int32Array([value]).buffer);

  const setTermios = (bytes: Uint8Array, flushInput: boolean): void => {
    const wasCanonical = canonical();
    termios.set(bytes);
    if (flushInput) dropInput();
    if (wasCanonical && !canonical()) {
      ready.push(...line);
      line = [];
      units = [];
    } else if (!wasCanonical && canonical() && count() > 0) units = [count()];
    disarm();
    changed();
  };
  const setSize = (cols: number, rows: number, xpixel: number, ypixel: number, raise = signal): void => {
    const same = winsize.getUint16(0, true) === rows && winsize.getUint16(2, true) === cols;
    winsize.setUint16(0, rows, true);
    winsize.setUint16(2, cols, true);
    winsize.setUint16(4, xpixel, true);
    winsize.setUint16(6, ypixel, true);
    if (!same && group !== 0) raise(t.SIGWINCH, group);
  };

  const ioctl = (call: IoctlCall): number => {
    switch (call.request) {
      case t.TCGETS: return reply(call, termios);
      case t.TCSETS: case t.TCSETSW: case t.TCSETSF: {
        const bytes = readBytes(call, t.TERMIOS_SIZE);
        if (typeof bytes === 'number') return bytes;
        setTermios(bytes, call.request === t.TCSETSF);
        return 0;
      }
      case t.TIOCGWINSZ: return reply(call, new Uint8Array(winsize.buffer));
      case t.TIOCSWINSZ: {
        const bytes = readBytes(call, t.WINSIZE_SIZE);
        if (typeof bytes === 'number') return bytes;
        const v = new DataView(bytes.buffer);
        // ioctl runs inside a step, where a session refuses a signal (Session.sendSignal).
        setSize(v.getUint16(2, true), v.getUint16(0, true), v.getUint16(4, true), v.getUint16(6, true), (sig, pgid) => queueMicrotask(() => signal(sig, pgid)));
        return 0;
      }
      case t.TIOCGPGRP: return group === 0 ? -t.ENOTTY : reply(call, int32(group));
      case t.TIOCSPGRP: {
        const bytes = readBytes(call, 4);
        if (typeof bytes === 'number') return bytes;
        const pgid = new DataView(bytes.buffer).getInt32(0, true);
        if (pgid === 0) return -t.ESRCH;
        if (pgid < 0) return -t.EINVAL;
        group = pgid;
        return 0;
      }
      case t.TIOCSCTTY: session = call.pid; group = call.pid; return 0;
      case t.TIOCGSID: return session === 0 ? -t.ENOTTY : reply(call, int32(session));
      case t.FIONREAD: return reply(call, int32(available()));
      case t.TCFLSH: {
        const queue = Number(call.arg);
        if (queue === t.TCIFLUSH || queue === t.TCIOFLUSH) { dropInput(); changed(); return 0; }
        return queue === t.TCOFLUSH ? 0 : -t.EINVAL;
      }
      case t.TCSBRK: case t.TCXONC: return 0;
      default: return -t.ENOTTY;
    }
  };

  return {
    rdev: 0x500,
    read, write, poll, ioctl,
    input(bytes: Uint8Array): void {
      if (bytes.length === 0) return;
      if (deadline !== undefined) disarm();
      for (const b of bytes) receive(b);
      flush();
      changed();
    },
    resize(cols: number, rows: number): void {
      for (const v of [cols, rows]) if (!Number.isInteger(v) || v < 0 || v > 0xffff) throw new RangeError('cols and rows are integers from 0 to 65535');
      setSize(cols, rows, winsize.getUint16(4, true), winsize.getUint16(6, true));
    },
    advance(ms: number): void {
      elapsed += ms;
      if (deadline !== undefined && elapsed >= deadline) { deadline = undefined; expired = true; changed(); }
    },
  };
}

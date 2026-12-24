// The conformance list of the host table (host.h): every function of the table, checked against the contract that header states. A host passes if its object
// answers each check as the header does. `conformance(makeArea)` registers the tests, in the `describe` it is called in: `makeArea` makes a new, empty file
// area and returns a function that makes a host over it, `(io) => host`, where `io` holds the standard streams and the local sockets the embedder serves:
// `stdin` is the bytes the host serves as fd 0 to their end or a ReadableStream, `stdout` and `stderr` receive each chunk the guest writes to fds 1 and 2,
// valid during the call. A host made over the same area sees the files of the host made before it (the layer opens its files again by path after a restore).
import { describe, expect } from 'vitest';
import type { hostArea } from './fixtures.ts';
import type { Connection, DriveHooks, Host } from '@armuser/linux';

export interface Io {
  stdin?: Uint8Array | ReadableStream<Uint8Array>;
  stdout?: (chunk: Uint8Array) => void;
  stderr?: (chunk: Uint8Array) => void;
  unixSockets?: Record<string, (path: string) => Connection>;
}
export type MakeHost = (io?: Io) => Host & DriveHooks;

const enc = (s: string) => new TextEncoder().encode(s), dec = (b: Uint8Array) => new TextDecoder().decode(b);
const E = { EAGAIN: 11, ENETUNREACH: 101, EPERM: 1, ENOENT: 2, ENXIO: 6, EBADF: 9, EEXIST: 17, ENOTDIR: 20, EISDIR: 21, EINVAL: 22, ENOSPC: 28, ESPIPE: 29, ENOSYS: 38, ENOTEMPTY: 39, ELOOP: 40, EFBIG: 27, EBUSY: 16 };
const O = { RDONLY: 0, WRONLY: 1, RDWR: 2, CREAT: 0o100, EXCL: 0o200, TRUNC: 0o1000, APPEND: 0o2000, DIRECTORY: 0o40000, NOFOLLOW: 0o100000 };
const RW = O.RDWR, NOFOLLOW = 0x100, REMOVEDIR = 0x200, KEEP = 0xffffffff, OMIT = -(1n << 63n);
const S_IFMT = 0o170000, REG = 0o100000, DIR = 0o040000, LNK = 0o120000, CHR = 0o020000, FIFO = 0o010000;
const never = new AbortController().signal;

interface Stat { ino: bigint; size: number; atime: bigint; mtime: bigint; ctime: bigint; mode: number; nlink: number; uid: number; gid: number; rdev: bigint }
interface Entry { name: string; type: number; ino: bigint }

function parseStat(b: Uint8Array): Stat {
  const v = new DataView(b.buffer, b.byteOffset, 64);
  return { ino: v.getBigUint64(0, true), size: Number(v.getBigUint64(8, true)), atime: v.getBigInt64(16, true), mtime: v.getBigInt64(24, true), ctime: v.getBigInt64(32, true),
    mode: v.getUint32(40, true), nlink: v.getUint32(44, true), uid: v.getUint32(48, true), gid: v.getUint32(52, true), rdev: v.getBigUint64(56, true) };
}

// A host in the calls the checks make: paths are strings, and a buffer is made and read back where a check wants bytes. A result that is an errno is a number.
function wrap(host: Host & DriveHooks) {
  const w = {
    host,
    stat(path: string, flags = 0): Stat | number { const b = new Uint8Array(64); const r = host.stat(enc(path), flags, b); return r < 0 ? r : parseStat(b); },
    fstat(fd: number): Stat | number { const b = new Uint8Array(64); const r = host.fstat(fd, b); return r < 0 ? r : parseStat(b); },
    // The stat of a path that exists, for the checks that read its fields.
    info(path: string, flags = 0): Stat { const s = w.stat(path, flags); expect(s, `stat of ${path}`).toBeTypeOf('object'); return s as Stat; },
    finfo(fd: number): Stat { const s = w.fstat(fd); expect(s, `fstat of ${fd}`).toBeTypeOf('object'); return s as Stat; },
    open: (path: string, flags: number, mode = 0o644) => host.open(enc(path), flags, mode),
    read(fd: number, n: number): Uint8Array | number { const b = new Uint8Array(n); const r = host.read(fd, b); return r < 0 ? r : b.slice(0, r); },
    bytes(fd: number, n: number): number[] { const r = w.read(fd, n); expect(r, `read of ${fd}`).toBeTypeOf('object'); return [...(r as Uint8Array)]; },
    write: (fd: number, text: string | Uint8Array) => host.write(fd, typeof text === 'string' ? enc(text) : text),
    text(fd: number, n = 4096): string | number { const r = w.read(fd, n); return typeof r === 'number' ? r : dec(r); },
    seek: (fd: number, offset: number, whence: number) => Number(host.seek(fd, BigInt(offset), whence)),
    mkdir: (path: string, mode = 0o755) => host.mkdir(enc(path), mode),
    unlink: (path: string, flags = 0) => host.unlink(enc(path), flags),
    rename: (from: string, to: string) => host.rename(enc(from), enc(to)),
    utimens: (path: string, flags: number, a: bigint, m: bigint) => host.utimens(enc(path), flags, a, m),
    readlink(path: string, n = 4096): string | number { const b = new Uint8Array(n); const r = host.readlink(enc(path), b); return r < 0 ? r : dec(b.slice(0, r)); },
    symlink: (target: string, path: string) => host.symlink(enc(target), enc(path)),
    link: (from: string, to: string) => host.link!(enc(from), enc(to)),
    chmod: (path: string, flags: number, mode: number) => host.chmod(enc(path), flags, mode),
    chown: (path: string, flags: number, uid: number, gid: number) => host.chown(enc(path), flags, uid, gid),
    ftruncate: (fd: number, size: number | bigint) => host.ftruncate(fd, BigInt(size)),
    statfs(path: string) {
      const b = new Uint8Array(64), v = new DataView(b.buffer);
      const r = host.statfs(enc(path), b);
      if (r < 0) return r;
      const [type, bsize, blocks, bfree, bavail, files, ffree] = [0, 1, 2, 3, 4, 5, 6].map((i) => v.getBigUint64(8 * i, true)) as [bigint, bigint, bigint, bigint, bigint, bigint, bigint];
      return { type, bsize, blocks, bfree, bavail, files, ffree, namelen: v.getUint32(56, true), frsize: v.getUint32(60, true) };
    },
    // The entries one call of readdir returns for the directory open as fd, with a buffer of `size` bytes: none at the end.
    page(fd: number, size = 4096): Entry[] | number {
      const b = new Uint8Array(size), n = host.readdir(fd, b), out: Entry[] = [];
      if (n < 0) return n;
      const v = new DataView(b.buffer);
      for (let at = 0; at < n;) {
        const len = v.getUint16(at + 8, true);
        out.push({ name: dec(b.slice(at + 11, at + 11 + len)), type: b[at + 10]!, ino: v.getBigUint64(at, true) });
        at += 11 + len;
      }
      return out;
    },
    // Every entry of the directory, from as many calls as it takes.
    list(fd: number, size = 4096): Entry[] | number {
      const all: Entry[] = [];
      for (;;) {
        const p = w.page(fd, size);
        if (typeof p === 'number') return p;
        if (p.length === 0) return all;
        all.push(...p);
      }
    },
    entries(fd: number, size = 4096): Entry[] { const l = w.list(fd, size); expect(l, `readdir of ${fd}`).toBeTypeOf('object'); return l as Entry[]; },
    names(path: string): string[] { const fd = w.open(path, O.RDONLY | O.DIRECTORY); const l = w.entries(fd); host.close(fd); return l.map((e) => e.name).sort(); },
    make(path: string, data: string, mode = 0o644) { const fd = w.open(path, O.WRONLY | O.CREAT | O.TRUNC, mode); expect(fd, `make ${path}`).toBeGreaterThanOrEqual(3); w.write(fd, data); host.close(fd); },
    slurp(path: string): string | number { const fd = w.open(path, O.RDONLY); if (fd < 0) return fd; const t = w.text(fd, 1 << 20); host.close(fd); return t; },
  };
  return w;
}
type Wrapped = ReturnType<typeof wrap>;

// A stream the embedder fills by hand: its controller and whether the host cancelled it.
function readable() {
  const state = { cancelled: false, controller: undefined as unknown as ReadableStreamDefaultController<Uint8Array> };
  const stream = new ReadableStream<Uint8Array>({ start(c) { state.controller = c; }, cancel() { state.cancelled = true; } });
  return { stream, state };
}

// `linkOfLink` is what `link` of a symbolic link answers on the kind of host under test: 0, or -ENOSYS where the host cannot name a link itself.
export function conformance(areaTest: ReturnType<typeof hostArea>, { linkOfLink }: { linkOfLink: 0 | -38 }): void {
  const hostTest = areaTest
    .extend('out', () => [] as Buffer[])
    .extend('err', () => [] as Buffer[])
    .extend('open', ({ area, out, err }) => (io: Io = {}) => wrap(area({
      stdin: new Uint8Array(0), stdout: (b) => out.push(Buffer.from(b)), stderr: (b) => err.push(Buffer.from(b)), ...io,
    })))
    .extend('host', ({ open }) => open());
  const test = hostTest.extend('h', ({ host }) => host);

  describe('standard streams', () => {
    test('fd 0 serves the bytes of stdin to their end, in pieces', ({ open }) => {
      const s = open({ stdin: enc('input') });
      expect(s.text(0, 3)).toBe('inp');
      expect(s.text(0, 10)).toBe('ut');
      expect(s.read(0, 10)).toHaveLength(0);
    });
    test.for([[1, 'out'], [2, 'err']] as const)('fd %d takes writes', ([fd, text], { h, out, err }) => {
      expect(h.write(fd, text)).toBe(3);
      expect(Buffer.concat(fd === 1 ? out : err).toString()).toBe(text);
    });
    test('fd 0 refuses a write and fd 1 refuses a read with EBADF', ({ h }) => {
      expect(h.write(0, 'x')).toBe(-E.EBADF);
      expect(h.read(1, 1)).toBe(-E.EBADF);
    });
    test.for([0, 1, 2])('fd %d cannot seek', (fd, { h }) => { expect(h.seek(fd, 0, 0)).toBe(-E.ESPIPE); });
    test.for([0, 1, 2])('fd %d is a FIFO', (fd, { h }) => { expect(h.finfo(fd).mode & S_IFMT).toBe(FIFO); });
    test('a standard stream that never answers "not now" is ready for what is asked', ({ h }) => {
      expect(h.host.poll!(0, 1)).toBe(1);
      expect(h.host.poll!(1, 4)).toBe(4);
      expect(h.host.poll!(2, 4)).toBe(4);
      expect(h.host.poll!(1, 0)).toBe(0);
    });
    test('poll of a descriptor the host does not have is an error', ({ h }) => { expect(h.host.poll!(99, 1)).toBeLessThan(0); });
  });

  describe('standard input as a ReadableStream', () => {
    const test = hostTest.extend('input', ({ open }) => {
      const { stream, state } = readable();
      const s = open({ stdin: stream });
      const arrival = () => s.host.wait!(null, never);
      return { s, stream, state, arrival };
    });

    test('a read with nothing in the stream answers "not now", and poll says it is not readable', ({ input: { s } }) => {
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
      expect(s.host.poll!(0, 1) & 1).toBe(0);
    });
    test('the bytes of a chunk are read in pieces once it has arrived', async ({ input: { s, state, arrival } }) => {
      s.read(0, 1);   // the read the host wakes the embedder for
      const woken = arrival();
      state.controller.enqueue(enc('abc'));
      await woken;
      expect(s.host.poll!(0, 1) & 1).toBe(1);
      expect(s.text(0, 2)).toBe('ab');
      expect(s.text(0, 8)).toBe('c');
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
    });
    test('the end of the stream is the end of fd 0', async ({ input: { s, state, arrival } }) => {
      s.read(0, 1);
      const ended = arrival();
      state.controller.close();
      await ended;
      expect(s.host.poll!(0, 1) & 16).toBe(16);
      expect(s.read(0, 8)).toHaveLength(0);
    });
    test('the stream is the embedder\'s again once the guest closed fd 0, and the host never cancelled it', ({ input: { s, stream, state } }) => {
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
      expect(s.host.close(0)).toBe(0);
      expect(stream.locked).toBe(false);
      expect(state.cancelled).toBe(false);
    });
  });

  // A connection the embedder serves at a path of the local kind (unixSockets).
  describe('a local stream the embedder serves', () => {
    const PATH = '/run/conformance.sock';
    const test = hostTest.extend('c', ({ open, skip }) => {
      let feed!: ReadableStreamDefaultController<Uint8Array>, firstWrite!: (chunks: string[]) => void, closedWrite!: () => void;
      const got: string[] = [];
      const sent = new Promise<string[]>((resolve) => { firstWrite = resolve; });
      const closed = new Promise<void>((resolve) => { closedWrite = resolve; });
      const connection = (): Connection => ({
        readable: new ReadableStream({ start(controller) { feed = controller; } }),
        writable: new WritableStream({ write(chunk) { got.push(dec(chunk)); firstWrite(got); }, close() { closedWrite(); } }),
      });
      const { host } = open({ unixSockets: { [PATH]: connection } });
      skip(typeof host.connect !== 'function', 'the host serves no streams');
      const fd = host.connect!(2, enc(PATH));
      return { fd, sent, closed, get feed() { return feed; }, host };
    });

    test('connect answers a descriptor, and the connection is made', ({ c }) => {
      expect(c.fd).toBeGreaterThanOrEqual(3);
      expect(c.host.connectStatus!(c.fd)).toBe(0);
    });
    test('a read with nothing yielded answers "not now"', ({ c }) => { expect(c.host.read(c.fd, new Uint8Array(8))).toBe(-E.EAGAIN); });
    test('what the guest writes is written to the writable of the connection', async ({ c }) => {
      expect(c.host.write(c.fd, enc('ping'))).toBe(4);
      expect(await c.sent).toEqual(['ping']);
    });
    test('what the readable yields is what the guest reads', async ({ c }) => {
      c.host.read(c.fd, new Uint8Array(1));
      const woken = c.host.wait!(null, never);
      c.feed.enqueue(enc('pong'));
      await woken;
      const buf = new Uint8Array(8);
      expect(dec(buf.subarray(0, c.host.read(c.fd, buf)))).toBe('pong');
    });
    test('a shutdown of the writing side closes the writable', async ({ c }) => {
      expect(c.host.shutdown!(c.fd, 1)).toBe(0);
      await c.closed;
    });
    test('the end of the readable is the end of the stream', async ({ c }) => {
      c.host.read(c.fd, new Uint8Array(1));
      c.feed.close();
      while (!(c.host.poll!(c.fd, 1) & 1)) await c.host.wait!(null, never);
      expect(c.host.read(c.fd, new Uint8Array(8))).toBe(0);
      expect(c.host.close(c.fd)).toBe(0);
    });
  });

  describe('descriptors and positions', () => {
    const test = hostTest.extend('file', ({ host: h }) => {
      const fd = h.open('/a', RW | O.CREAT, 0o640);
      h.write(fd, 'hello world');
      return { h, fd };
    });

    test('a write advances the position', ({ file: { h, fd } }) => { expect(h.seek(fd, 0, 1)).toBe(11); });
    test('a seek from the start, then a read, gives the rest', ({ file: { h, fd } }) => {
      expect(h.seek(fd, 6, 0)).toBe(6);
      expect(h.text(fd, 100)).toBe('world');
    });
    test('a read at the end of the file gets 0 bytes', ({ file: { h, fd } }) => { expect(h.read(fd, 10)).toHaveLength(0); });
    test('a seek from the end counts back from the size', ({ file: { h, fd } }) => { expect(h.seek(fd, -5, 2)).toBe(6); });
    test('a seek from the current position counts from it', ({ file: { h, fd } }) => {
      h.seek(fd, 6, 0);
      expect(h.seek(fd, -2, 1)).toBe(4);
      expect(h.text(fd, 3)).toBe('o w');
    });
    test('a negative position is EINVAL', ({ file: { h, fd } }) => { expect(h.seek(fd, -1, 0)).toBe(-E.EINVAL); });
    test('an unknown whence is EINVAL', ({ file: { h, fd } }) => { expect(h.seek(fd, 0, 3)).toBe(-E.EINVAL); });
    test('a failed seek moves nothing', ({ file: { h, fd } }) => {
      h.seek(fd, 7, 0);
      h.seek(fd, -1, 0);
      expect(h.seek(fd, 0, 1)).toBe(7);
    });
    test('a position past the end reads 0 bytes', ({ file: { h, fd } }) => {
      expect(h.seek(fd, 20, 0)).toBe(20);
      expect(h.read(fd, 4)).toHaveLength(0);
    });
    test('a write past the end leaves a hole of zeros', ({ file: { h, fd } }) => {
      h.seek(fd, 20, 0);
      expect(h.write(fd, 'X')).toBe(1);
      expect(h.info('/a').size).toBe(21);
      h.seek(fd, 11, 0);
      expect(h.bytes(fd, 9)).toEqual(new Array(9).fill(0));
    });
    test.for([
      ['close', (h: Wrapped, f: number) => h.host.close(f)],
      ['read', (h: Wrapped, f: number) => h.read(f, 1)],
      ['write', (h: Wrapped, f: number) => h.write(f, 'x')],
      ['seek', (h: Wrapped, f: number) => h.seek(f, 0, 0)],
    ] as const)('%s of a closed descriptor is EBADF', ([_, call], { file: { h, fd } }) => {
      expect(h.host.close(fd)).toBe(0);
      expect(call(h, fd)).toBe(-E.EBADF);
    });
    test('the mode asked for at the creation is kept, whatever the umask of the process', ({ file: { h } }) => { expect(h.info('/a').mode).toBe(REG | 0o640); });
  });

  describe('seek limits', () => {
    const test = hostTest.extend('file', ({ host: h }) => {
      const fd = h.open('/seek', RW | O.CREAT);
      h.write(fd, 'abcdef');
      h.seek(fd, 5, 0);
      return { h, fd };
    });

    // 5 + (2^63 - 1) does not fit an offset: a wrapped sum is a negative number, which the guest would take for an errno.
    test.for([[1, 'the current position'], [2, 'the end']] as const)('a seek that would pass the largest offset from %d (%s) is EINVAL', ([whence], { file: { h, fd } }) => {
      expect(h.host.seek(fd, (1n << 63n) - 1n, whence)).toBe(-BigInt(E.EINVAL));
    });
    test('a refused seek moves nothing, and a read still works', ({ file: { h, fd } }) => {
      h.host.seek(fd, (1n << 63n) - 1n, 1);
      expect(h.seek(fd, 0, 1)).toBe(5);
      expect(h.text(fd, 10)).toBe('f');
    });
  });

  describe('the direction of a descriptor', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'data');
      return h;
    });
    test('a descriptor opened to read refuses a write', ({ h }) => { expect(h.write(h.open('/f', O.RDONLY), 'x')).toBe(-E.EBADF); });
    test('a descriptor opened to write refuses a read', ({ h }) => { expect(h.read(h.open('/f', O.WRONLY), 1)).toBe(-E.EBADF); });
    test('what one descriptor writes another reads', ({ h }) => {
      const r = h.open('/f', O.RDONLY), w = h.open('/f', O.WRONLY);
      expect(h.write(w, 'D')).toBe(1);
      expect(h.text(r)).toBe('Data');
    });
  });

  describe('open', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'data');
      h.mkdir('/d');
      h.symlink('f', '/l');
      return h;
    });

    test.for([
      ['a missing file', 'ENOENT', (h: Wrapped) => h.open('/missing', O.RDONLY)],
      ['an existing file with CREAT and EXCL', 'EEXIST', (h: Wrapped) => h.open('/f', O.RDONLY | O.CREAT | O.EXCL)],
      ['a name below a file', 'ENOTDIR', (h: Wrapped) => h.open('/f/x', O.RDONLY)],
      ['a new name in a missing directory', 'ENOENT', (h: Wrapped) => h.open('/missing/x', O.RDONLY | O.CREAT)],
      ['a file with DIRECTORY', 'ENOTDIR', (h: Wrapped) => h.open('/f', O.RDONLY | O.DIRECTORY)],
      ['a directory to write', 'EISDIR', (h: Wrapped) => h.open('/d', O.WRONLY)],
      ['a directory with CREAT', 'EISDIR', (h: Wrapped) => h.open('/d', O.RDONLY | O.CREAT)],
      ['a link with NOFOLLOW', 'ELOOP', (h: Wrapped) => h.open('/l', O.RDONLY | O.NOFOLLOW)],
    ] as const)('%s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });

    test('CREAT and EXCL make a new file', ({ h }) => { expect(h.open('/new', O.WRONLY | O.CREAT | O.EXCL)).toBeGreaterThanOrEqual(3); });
    test('exclusive creation at a dangling link leaves its target absent', ({ h }) => {
      expect(h.symlink('missing', '/dangling')).toBe(0);
      expect(h.open('/dangling', O.WRONLY | O.CREAT | O.EXCL)).toBe(-E.EEXIST);
      expect(h.stat('/missing')).toBe(-E.ENOENT);
      expect(h.open('/dangling', O.WRONLY | O.CREAT)).toBeGreaterThanOrEqual(3);
      expect(h.info('/missing').size).toBe(0);
    });
    test('an empty write beyond the end preserves the size and position', ({ h }) => {
      const fd = h.open('/f', RW);
      expect(h.seek(fd, 10, 0)).toBe(10);
      expect(h.write(fd, '')).toBe(0);
      expect(h.seek(fd, 0, 1)).toBe(10);
      expect(h.info('/f').size).toBe(4);
    });
    test('a directory opens with DIRECTORY', ({ h }) => { expect(h.open('/d', O.RDONLY | O.DIRECTORY)).toBeGreaterThanOrEqual(3); });
    test('a symbolic link is followed unless NOFOLLOW says not', ({ h }) => { expect(h.text(h.open('/l', O.RDONLY))).toBe('data'); });
    test('TRUNC empties the file', ({ h }) => {
      const t = h.open('/f', RW | O.TRUNC);
      expect(h.info('/f').size).toBe(0);
      expect(h.read(t, 4)).toHaveLength(0);
    });
    test('a file opened to append reads from the position', ({ h }) => {
      h.make('/ap', 'abc');
      expect(h.text(h.open('/ap', RW | O.APPEND), 1)).toBe('a');
    });
    test('every write to a file opened to append goes to the end and leaves the position there', ({ h }) => {
      h.make('/ap', 'abc');
      const a = h.open('/ap', RW | O.APPEND);
      h.text(a, 1);
      expect(h.write(a, 'XY')).toBe(2);
      expect(h.seek(a, 0, 1)).toBe(5);
      h.seek(a, 1, 0);
      expect(h.write(a, 'Z')).toBe(1);
      expect(h.seek(a, 0, 1)).toBe(6);
      expect(h.slurp('/ap')).toBe('abcXYZ');
    });
    test('descriptors are distinct while open', ({ h }) => { expect(h.open('/f', O.RDONLY)).not.toBe(h.open('/f', O.RDONLY)); });
  });

  describe('stat and fstat', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'twelve bytes', 0o640);
      h.mkdir('/d', 0o750);
      h.symlink('f', '/l');
      h.symlink('nothing', '/dangling');
      return h;
    });

    test('a file has its size, type and mode, one name, an inode and no device', ({ h }) => {
      const s = h.info('/f');
      expect([s.size, s.mode, s.nlink, s.rdev]).toEqual([12, REG | 0o640, 1, 0n]);
      expect(s.ino).not.toBe(0n);
    });
    test('a file nobody changed the owner of belongs to 0:0', ({ h }) => { expect([h.info('/f').uid, h.info('/f').gid]).toEqual([0, 0]); });
    test('a directory has its mode and at least two links', ({ h }) => {
      expect(h.info('/d').mode).toBe(DIR | 0o750);
      expect(h.info('/d').nlink).toBeGreaterThanOrEqual(2);
    });
    test('stat follows a link', ({ h }) => { expect(h.info('/l').ino).toBe(h.info('/f').ino); });
    test('stat with NOFOLLOW describes the link: mode 0777, the length of its target as size', ({ h }) => {
      const link = h.info('/l', NOFOLLOW);
      expect([link.mode, link.size]).toEqual([LNK | 0o777, 1]);
      expect(link.ino).not.toBe(h.info('/f').ino);
    });
    test('a dangling link is ENOENT, and with NOFOLLOW it is a link', ({ h }) => {
      expect(h.stat('/dangling')).toBe(-E.ENOENT);
      expect(h.info('/dangling', NOFOLLOW).mode & S_IFMT).toBe(LNK);
    });
    test.for([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('%s is %s', ([_, path, name], { h }) => {
      expect(h.stat(path)).toBe(-E[name]);
    });
    test('fstat reports the inode of the path, and a write through the descriptor moves the size', ({ h }) => {
      const fd = h.open('/f', RW);
      expect(h.finfo(fd).ino).toBe(h.info('/f').ino);
      h.write(fd, 'ABC');
      expect(h.finfo(fd).size).toBe(12);
      h.seek(fd, 0, 2);
      h.write(fd, '!');
      expect([h.finfo(fd).size, h.info('/f').size]).toEqual([13, 13]);
    });
    test('fstat of a directory is a directory', ({ h }) => { expect(h.finfo(h.open('/d', O.RDONLY | O.DIRECTORY)).mode & S_IFMT).toBe(DIR); });
    test('fstat of a descriptor the host does not have is EBADF', ({ h }) => { expect(h.fstat(999)).toBe(-E.EBADF); });
    test('a write does not move the modification time back', ({ h }) => {
      const before = h.info('/f').mtime, fd = h.open('/f', RW);
      h.write(fd, 'x');
      expect(h.info('/f').mtime >= before).toBe(true);
    });
    test('the times are nanoseconds since 1970 and close to the realtime clock', ({ h }) => {
      const before = h.host.clock(0);
      h.make('/timestamp', 'x');
      const after = h.host.clock(0);
      const modified = h.info('/timestamp').mtime;
      expect(modified).toBeGreaterThanOrEqual(before - 1_000_000_000n);
      expect(modified).toBeLessThanOrEqual(after + 1_000_000_000n);
    });
    test.for([
      ['stat', (h: Wrapped, b: Uint8Array) => h.host.stat(enc('/f'), 0, b)],
      ['fstat', (h: Wrapped, b: Uint8Array) => h.host.fstat(h.open('/f', O.RDONLY), b)],
      ['statfs', (h: Wrapped, b: Uint8Array) => h.host.statfs(enc('/'), b)],
    ] as const)('%s leaves the reserved bytes of a 96-byte out alone', ([name, call], { h }) => {
      const b = new Uint8Array(96).fill(0xaa);
      expect(call(h, b)).toBe(0);
      expect(b.subarray(name === 'fstat' ? 72 : 64).every((x) => x === 0xaa)).toBe(true);
    });
  });

  describe('readdir', () => {
    const LONG = 'n'.repeat(200), NAMES = ['a', 'b', 'café', 'l', LONG, 'sub'];
    const test = hostTest.extend('directory', ({ host: h }) => {
      h.mkdir('/d'); h.make('/d/b', 'b'); h.make('/d/a', 'a'); h.mkdir('/d/sub'); h.symlink('a', '/d/l'); h.make('/d/café', 'x'); h.make(`/d/${LONG}`, 'x');
      const fd = h.open('/d', O.RDONLY | O.DIRECTORY);
      return { h, fd };
    });

    test('each name is listed once, without . and ..', ({ directory: { h, fd } }) => { expect(h.entries(fd).map((e) => e.name).sort()).toEqual([...NAMES].sort()); });
    test('the type of each entry is that of the file', ({ directory: { h, fd } }) => {
      const type = Object.fromEntries(h.entries(fd).map((e) => [e.name, e.type]));
      expect([type.a, type.sub, type.l]).toEqual([REG >> 12, DIR >> 12, LNK >> 12]);
    });
    test('the inode of an entry is that of its stat', ({ directory: { h, fd } }) => { expect(h.entries(fd).find((e) => e.name === 'a')!.ino).toBe(h.info('/d/a').ino); });
    test('the end stays the end', ({ directory: { h, fd } }) => {
      h.entries(fd);
      expect(h.host.readdir(fd, new Uint8Array(4096))).toBe(0);
    });
    test('rewinding lists the same names in the same order', ({ directory: { h, fd } }) => {
      const first = h.entries(fd).map((e) => e.name);
      expect(h.seek(fd, 0, 0)).toBe(0);
      expect(h.entries(fd).map((e) => e.name)).toEqual(first);
    });
    test('a buffer that holds one record at a time loses no name', ({ directory: { h, fd } }) => {
      const first = h.entries(fd).map((e) => e.name);
      h.seek(fd, 0, 0);
      expect(h.entries(fd, 11 + 200).map((e) => e.name)).toEqual(first);
    });
    test('a buffer too small for the next record is EINVAL', ({ directory: { h, fd } }) => { expect(h.host.readdir(fd, new Uint8Array(10))).toBe(-E.EINVAL); });
    test.for([[3, 0], [0, 1]] as const)('a seek to %d from whence %d of a directory is EINVAL: only the start can be sought', ([offset, whence], { directory: { h, fd } }) => {
      expect(h.seek(fd, offset, whence)).toBe(-E.EINVAL);
    });
    test('a directory is not read as a file', ({ directory: { h, fd } }) => { expect(h.read(fd, 1)).toBeLessThan(0); });
    test('readdir of a file is ENOTDIR', ({ directory: { h } }) => { expect(h.host.readdir(h.open('/d/a', O.RDONLY), new Uint8Array(100))).toBe(-E.ENOTDIR); });
    test('readdir of a descriptor the host does not have is EBADF', ({ directory: { h } }) => { expect(h.host.readdir(999, new Uint8Array(100))).toBe(-E.EBADF); });
    test('an empty directory lists nothing', ({ directory: { h } }) => {
      h.mkdir('/empty');
      expect(h.names('/empty')).toEqual([]);
    });
    // As rm -rf does: it removes each name it has read before it asks for more.
    test('each entry is returned once when the guest removes what it has read', ({ directory: { h } }) => {
      h.mkdir('/many');
      for (let i = 0; i < 300; i++) h.make(`/many/file-with-a-longer-name-${String(i).padStart(4, '0')}`, '');
      const many = h.open('/many', O.RDONLY | O.DIRECTORY), seen: string[] = [];
      for (;;) {
        const batch = h.page(many, 512);
        expect(batch, 'readdir of /many').toBeTypeOf('object');
        if ((batch as Entry[]).length === 0) break;
        for (const e of batch as Entry[]) { seen.push(e.name); expect(h.unlink(`/many/${e.name}`)).toBe(0); }
      }
      expect(seen).toHaveLength(300);
      expect(new Set(seen).size).toBe(300);
      expect(h.host.close(many)).toBe(0);
      expect(h.unlink('/many', REMOVEDIR), 'the directory is empty').toBe(0);
    });
  });

  describe('mkdir and unlink', () => {
    test('mkdir makes a directory with the mode asked for, whatever the umask of the process', ({ h }) => {
      expect(h.mkdir('/d', 0o700)).toBe(0);
      expect(h.info('/d').mode).toBe(DIR | 0o700);
    });
    test.for([
      ['an existing directory', 'EEXIST', (h: Wrapped) => { h.mkdir('/d'); return h.mkdir('/d'); }],
      ['an existing file', 'EEXIST', (h: Wrapped) => { h.make('/f', 'x'); return h.mkdir('/f'); }],
      ['a missing parent', 'ENOENT', (h: Wrapped) => h.mkdir('/missing/d')],
      ['a parent that is a file', 'ENOTDIR', (h: Wrapped) => { h.make('/f', 'x'); return h.mkdir('/f/d'); }],
    ] as const)('mkdir of %s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });
    test.for([
      ['a directory without REMOVEDIR', 'EISDIR', (h: Wrapped) => h.unlink('/d')],
      ['a directory that is not empty with REMOVEDIR', 'ENOTEMPTY', (h: Wrapped) => h.unlink('/d', REMOVEDIR)],
      ['a file with REMOVEDIR', 'ENOTDIR', (h: Wrapped) => h.unlink('/f', REMOVEDIR)],
      ['a missing name', 'ENOENT', (h: Wrapped) => h.unlink('/missing')],
      ['a name below a file', 'ENOTDIR', (h: Wrapped) => h.unlink('/f/x')],
    ] as const)('unlink of %s is %s', ([_, name, call], { h }) => {
      h.mkdir('/d'); h.make('/d/x', 'x'); h.make('/f', 'x');
      expect(call(h)).toBe(-E[name]);
    });
    test('unlink removes a file, and REMOVEDIR an empty directory', ({ h }) => {
      h.mkdir('/d'); h.make('/d/x', 'x');
      expect(h.unlink('/d/x')).toBe(0);
      expect(h.unlink('/d', REMOVEDIR)).toBe(0);
      expect(h.stat('/d')).toBe(-E.ENOENT);
    });
    test('unlink of a symbolic link removes the link, not its target', ({ h }) => {
      h.make('/f', 'x'); h.symlink('f', '/l');
      expect(h.unlink('/l')).toBe(0);
      expect(h.slurp('/f')).toBe('x');
    });
  });

  describe('rename', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/a', 'A');
      h.make('/b', 'B');
      h.mkdir('/d');
      h.mkdir('/e');
      h.make('/e/x', 'x');
      h.mkdir('/empty');
      return h;
    });

    test('rename moves a name', ({ h }) => {
      expect(h.rename('/a', '/c')).toBe(0);
      expect(h.stat('/a')).toBe(-E.ENOENT);
      expect(h.slurp('/c')).toBe('A');
    });
    test('a file replaces a file', ({ h }) => {
      expect(h.rename('/a', '/b')).toBe(0);
      expect(h.slurp('/b')).toBe('A');
    });
    test('a directory replaces an empty directory', ({ h }) => { expect(h.rename('/d', '/empty')).toBe(0); });
    test('a name renamed to itself is 0', ({ h }) => { expect(h.rename('/b', '/b')).toBe(0); });
    test('a link moves as a link', ({ h }) => {
      h.symlink('b', '/l');
      expect(h.rename('/l', '/l2')).toBe(0);
      expect(h.info('/l2', NOFOLLOW).mode & S_IFMT).toBe(LNK);
    });
    test.for([
      ['a missing name', 'ENOENT', (h: Wrapped) => h.rename('/missing', '/z')],
      ['a file onto a directory', 'EISDIR', (h: Wrapped) => h.rename('/b', '/d')],
      ['a directory onto a file', 'ENOTDIR', (h: Wrapped) => h.rename('/d', '/b')],
      ['a directory onto a directory that is not empty', 'ENOTEMPTY', (h: Wrapped) => h.rename('/d', '/e')],
      ['a directory into itself', 'EINVAL', (h: Wrapped) => h.rename('/e', '/e/sub')],
      ['a name into a missing directory', 'ENOENT', (h: Wrapped) => h.rename('/b', '/missing/b')],
      ['a name below a file', 'ENOTDIR', (h: Wrapped) => h.rename('/b', '/e/x/b')],
    ] as const)('rename of %s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });
  });

  describe('a handle through changes of its name', () => {
    const test = hostTest.extend('file', ({ host: h }) => {
      h.make('/f', 'first');
      h.make('/g', 'second');
      const f = h.open('/f', RW);
      return { h, f };
    });

    test('the descriptor follows a rename', ({ file: { h, f } }) => {
      expect(h.text(f, 2)).toBe('fi');
      expect(h.rename('/f', '/f2')).toBe(0);
      expect(h.text(f, 3)).toBe('rst');
      expect(h.write(f, '!')).toBe(1);
      expect(h.slurp('/f2')).toBe('first!');
    });
    test('a file replaced by a rename stays readable through its descriptor', ({ file: { h } }) => {
      const g = h.open('/g', O.RDONLY);
      expect(h.rename('/f', '/g')).toBe(0);
      expect(h.text(g)).toBe('second');
      expect(h.slurp('/g')).toBe('first');
    });
    test('the link count of a file with no name is 0', ({ file: { h, f } }) => {
      h.unlink('/f');
      expect(h.finfo(f).nlink).toBe(0);
    });
    test('an unlinked file is read and written until it is closed', ({ file: { h, f } }) => {
      h.unlink('/f');
      expect(h.text(f)).toBe('first');
      expect(h.write(f, 'more')).toBe(4);
      expect(h.finfo(f).size).toBe(9);
    });
    test('the name made again is another file', ({ file: { h, f } }) => {
      h.unlink('/f');
      h.make('/f', 'new');
      expect(h.text(f, 5)).toBe('first');
      expect(h.slurp('/f')).toBe('new');
    });
  });

  describe('a second host over the files', () => {
    const test = hostTest.extend('files', ({ host: h, open }) => {
      h.make('/f', 'persisted');
      const fd = h.open('/f', O.RDONLY);
      const second = open();
      return { h, fd, second };
    });

    test('sees the files by path', ({ files: { second } }) => { expect(second.slurp('/f')).toBe('persisted'); });
    test('has no handle of the first: a handle belongs to the host that made it', ({ files: { fd, second } }) => { expect(second.read(fd, 1)).toBe(-E.EBADF); });
    test('keeps the inode number of a file', ({ files: { h, second } }) => { expect(second.info('/f').ino).toBe(h.info('/f').ino); });
    test('keeps the owner of a file', ({ files: { h, second } }) => {
      h.chown('/f', 0, 1000, 100);
      expect([second.info('/f').uid, second.info('/f').gid]).toEqual([1000, 100]);
    });
    test('keeps nothing the guest can see beside its files', ({ files: { second } }) => {
      expect(second.entries(second.open('/', O.RDONLY | O.DIRECTORY)).map((e) => e.name)).toEqual(['f']);
    });
    test('opens a file again by path and seeks in it', ({ files: { second } }) => {
      const again = second.open('/f', O.RDONLY);
      expect(second.seek(again, 4, 0)).toBe(4);
      expect(second.text(again)).toBe('isted');
    });
  });

  describe('utimens', () => {
    // A host keeps a time to the nanosecond (host.h): the last digits are ones that seconds in a double do not hold.
    const t1 = 1_600_000_000_123_456_789n, t2 = 1_700_000_000_987_654_321n;
    const times = (h: Wrapped, path: string, flags = 0) => [h.info(path, flags).atime, h.info(path, flags).mtime];
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'x');
      h.symlink('f', '/l');
      return h;
    });

    test('sets both times to the nanosecond', ({ h }) => {
      expect(h.utimens('/f', 0, t1, t2)).toBe(0);
      expect(times(h, '/f')).toEqual([t1, t2]);
    });
    test('OMIT keeps the modification time', ({ h }) => {
      h.utimens('/f', 0, t1, t2);
      expect(h.utimens('/f', 0, t2, OMIT)).toBe(0);
      expect(times(h, '/f')).toEqual([t2, t2]);
    });
    test('OMIT keeps the access time', ({ h }) => {
      h.utimens('/f', 0, t1, t2);
      expect(h.utimens('/f', 0, OMIT, t1)).toBe(0);
      expect(times(h, '/f')).toEqual([t1, t1]);
    });
    test('a link is followed', ({ h }) => {
      expect(h.utimens('/l', 0, t2, t2)).toBe(0);
      expect(times(h, '/f')).toEqual([t2, t2]);
    });
    test('with NOFOLLOW the link itself is the file', ({ h }) => {
      h.utimens('/f', 0, t2, t2);
      expect(h.utimens('/l', NOFOLLOW, t1, t1)).toBe(0);
      expect([h.info('/l', NOFOLLOW).mtime, h.info('/f').mtime]).toEqual([t1, t2]);
    });
    test('a missing name is ENOENT', ({ h }) => { expect(h.utimens('/missing', 0, t1, t1)).toBe(-E.ENOENT); });
    test('a directory has its times set', ({ h }) => {
      h.mkdir('/d');
      expect(h.utimens('/d', 0, t1, t2)).toBe(0);
      expect(h.info('/d').mtime).toBe(t2);
    });
    test('the handle of the file reports the same numbers as its path', ({ h }) => {
      h.utimens('/f', 0, t1, t2);
      const fd = h.open('/f', O.RDONLY);
      expect([h.finfo(fd).atime, h.finfo(fd).mtime]).toEqual([t1, t2]);
    });
    // 1969-12-31 23:59:58.5 and the year 1901: negative numbers, whose seconds round down (stat of the layer splits them so).
    test.for([[-1_500_000_000n, -1n], [-2_177_452_800_000_000_001n, -999_999_999n], [0n, 1n]] as const)('a time of %d and %d is kept', ([a, m], { h }) => {
      expect(h.utimens('/f', 0, a, m)).toBe(0);
      expect(times(h, '/f')).toEqual([a, m]);
    });
  });

  describe('a time set before the day the file was made', () => {
    const early = 946_684_800_000_000_007n;   // 2000-01-01, before any file of this test was made
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'x');
      h.chown('/f', 0, 1000, 100);
      h.chmod('/f', 0, 0o4755);
      h.utimens('/f', 0, early, early);
      return h;
    });

    test('the file keeps its owner and its special bits', ({ h }) => {
      const s = h.info('/f');
      expect([s.uid, s.gid, s.mode & 0o7777]).toEqual([1000, 100, 0o4755]);
    });
    test('the file has the times that were set', ({ h }) => { expect([h.info('/f').atime, h.info('/f').mtime]).toEqual([early, early]); });
    test('a change of the owner afterwards leaves the times', ({ h }) => {
      expect(h.chown('/f', 0, KEEP, 7)).toBe(0);
      expect([h.info('/f').uid, h.info('/f').gid, h.info('/f').mtime]).toEqual([1000, 7, early]);
    });
    test('a write moves the modification time: the number that was set is not reported for ever', ({ h }) => {
      const fd = h.open('/f', O.WRONLY);
      expect(h.host.write(fd, enc('y'))).toBe(1);
      expect(h.info('/f').mtime).not.toBe(early);
    });
  });

  describe('symlink and readlink', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'data');
      h.mkdir('/d');
      return h;
    });

    test('readlink returns the target as given', ({ h }) => {
      expect(h.symlink('f', '/l')).toBe(0);
      expect(h.readlink('/l')).toBe('f');
    });
    test('the target is not normalized, and need not exist', ({ h }) => {
      expect(h.symlink('../x/./y//z', '/d/odd')).toBe(0);
      expect(h.readlink('/d/odd')).toBe('../x/./y//z');
    });
    test('an absolute target is kept as given', ({ h }) => {
      expect(h.symlink('/abs/target', '/abs')).toBe(0);
      expect(h.readlink('/abs')).toBe('/abs/target');
    });
    test('a buffer that is too short takes the first bytes and no terminator', ({ h }) => {
      h.symlink('/abs/target', '/abs');
      expect(h.readlink('/abs', 4)).toBe('/abs');
    });
    test('the size of a link is the length of its target', ({ h }) => {
      h.symlink('f', '/l');
      expect(h.info('/l', NOFOLLOW).size).toBe(1);
    });
    test('a link is followed when it is read', ({ h }) => {
      h.symlink('f', '/l');
      expect(h.slurp('/l')).toBe('data');
    });
    test.for([
      ['a name of a link', 'EEXIST', (h: Wrapped) => { h.symlink('f', '/l'); return h.symlink('f', '/l'); }],
      ['a name of a file', 'EEXIST', (h: Wrapped) => h.symlink('f', '/f')],
      ['a name of a directory', 'EEXIST', (h: Wrapped) => h.symlink('f', '/d')],
      ['a missing directory', 'ENOENT', (h: Wrapped) => h.symlink('f', '/missing/l')],
      ['a directory that is a file', 'ENOTDIR', (h: Wrapped) => h.symlink('f', '/f/l')],
    ] as const)('symlink at %s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });
    test('a path through a link to a directory reaches the directory', ({ h }) => {
      h.symlink('d', '/dl');
      expect(h.info('/dl').mode & S_IFMT).toBe(DIR);
      h.make('/dl/in', 'x');
      expect(h.slurp('/d/in')).toBe('x');
    });
    test.for([['a file', '/f', 'EINVAL'], ['a directory', '/d', 'EINVAL'], ['a missing name', '/missing', 'ENOENT']] as const)('readlink of %s is %s', ([_, path, name], { h }) => {
      expect(h.readlink(path)).toBe(-E[name]);
    });
    test('a link that leads to itself is ELOOP for stat', ({ h }) => {
      h.symlink('loop', '/loop');
      expect(h.stat('/loop')).toBe(-E.ELOOP);
    });
    test('a link that leads to itself is ELOOP for open', ({ h }) => {
      h.symlink('loop', '/loop');
      expect(h.open('/loop', O.RDONLY)).toBe(-E.ELOOP);
    });
  });

  describe('link', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'shared');
      h.mkdir('/d');
      return h;
    });

    test('a second name is the same file: the same inode, two links', ({ h }) => {
      expect(h.link('/f', '/g')).toBe(0);
      expect([h.info('/f').nlink, h.info('/g').nlink]).toEqual([2, 2]);
      expect(h.info('/f').ino).toBe(h.info('/g').ino);
    });
    test('a write through one name shows under the other', ({ h }) => {
      h.link('/f', '/g');
      h.write(h.open('/g', O.WRONLY | O.APPEND), '!');
      expect(h.slurp('/f')).toBe('shared!');
    });
    test('removing one name leaves the other', ({ h }) => {
      h.link('/f', '/g');
      expect(h.unlink('/f')).toBe(0);
      expect(h.info('/g').nlink).toBe(1);
      expect(h.slurp('/g')).toBe('shared');
    });
    test.for([
      ['a name that exists', 'EEXIST', (h: Wrapped) => h.link('/f', '/f')],
      ['a name of a directory', 'EEXIST', (h: Wrapped) => h.link('/f', '/d')],
      ['a missing source', 'ENOENT', (h: Wrapped) => h.link('/missing', '/h')],
      ['a missing directory', 'ENOENT', (h: Wrapped) => h.link('/f', '/missing/h')],
      ['a directory, which has one name', 'EPERM', (h: Wrapped) => h.link('/d', '/dd')],
      ['a source below a file', 'ENOTDIR', (h: Wrapped) => h.link('/f/x', '/h')],
      ['a name below a file', 'ENOTDIR', (h: Wrapped) => h.link('/f', '/f/h')],
    ] as const)('link of %s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });
    test('a second name for a symbolic link names the same inode where supported', ({ h }) => {
      expect(h.symlink('f', '/sl')).toBe(0);
      expect(h.link('/sl', '/sl2')).toBe(linkOfLink);
      if (linkOfLink === 0) {
        expect(h.info('/sl2', NOFOLLOW).ino).toBe(h.info('/sl', NOFOLLOW).ino);
        expect(h.info('/sl2', NOFOLLOW).nlink).toBe(2);
        expect(h.readlink('/sl2')).toBe('f');
      } else {
        expect(h.stat('/sl2', NOFOLLOW)).toBe(-E.ENOENT);
      }
      expect(h.info('/f').nlink).toBe(1);
    });
  });

  describe('chmod and fchmod', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'x', 0o644);
      h.mkdir('/d');
      h.symlink('f', '/l');
      return h;
    });

    test('chmod sets the permission bits and keeps the type', ({ h }) => {
      expect(h.chmod('/f', 0, 0o640)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o640);
    });
    test('a link is followed', ({ h }) => {
      expect(h.chmod('/l', 0, 0o600)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o600);
      expect(h.info('/l', NOFOLLOW).mode).toBe(LNK | 0o777);
    });
    test('a link itself keeps 0777: EPERM with NOFOLLOW', ({ h }) => { expect(h.chmod('/l', NOFOLLOW, 0o600)).toBe(-E.EPERM); });
    test('a directory has its bits set', ({ h }) => {
      expect(h.chmod('/d', 0, 0o711)).toBe(0);
      expect(h.info('/d').mode).toBe(DIR | 0o711);
    });
    test.for([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('chmod of %s is %s', ([_, path, name], { h }) => {
      expect(h.chmod(path, 0, 0o600)).toBe(-E[name]);
    });
    test('fchmod sets the bits through a descriptor', ({ h }) => {
      expect(h.host.fchmod(h.open('/f', O.RDONLY), 0o755)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o755);
    });
    test('fchmod of a descriptor the host does not have is EBADF', ({ h }) => { expect(h.host.fchmod(999, 0o755)).toBe(-E.EBADF); });
    test('an unlinked file keeps its mode, and a handle reaches it', ({ h }) => {
      const fd = h.open('/f', O.RDONLY);
      h.unlink('/f');
      expect(h.host.fchmod(fd, 0o644)).toBe(0);
      expect(h.finfo(fd).mode).toBe(REG | 0o644);
    });
    test('a standard stream has no mode to change', ({ h }) => { expect(h.host.fchmod(1, 0o644)).toBe(-E.EPERM); });
  });

  // The layer gives what a process creates the owner of the process and, in a directory with the set-group-id bit, the group of that directory and the bit
  // for a new directory (the kernel's rule): it does so with chown and chmod right after the creation, so a host has to keep the bits chmod gives, and
  // an owner through the handle that created a file, and by path for a directory and for a link that is not followed.
  describe('the special bits and the owner of a created entry', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.mkdir('/sg');
      h.make('/f', 'x', 0o755);
      return h;
    });

    test('chmod keeps the set-group-id bit of a directory', ({ h }) => {
      h.chmod('/sg', 0, 0o2775);
      expect(h.info('/sg').mode).toBe(DIR | 0o2775);
    });
    test('a chown leaves the bits', ({ h }) => {
      h.chmod('/sg', 0, 0o2775);
      expect(h.chown('/sg', 0, 0, 77)).toBe(0);
      expect([h.info('/sg').mode, h.info('/sg').gid]).toEqual([DIR | 0o2775, 77]);
    });
    test('chmod keeps the set-user-id bit of a file', ({ h }) => {
      h.chmod('/f', 0, 0o4755);
      expect(h.info('/f').mode).toBe(REG | 0o4755);
    });
    test('the sticky bit replaces the set-user-id bit', ({ h }) => {
      h.chmod('/f', 0, 0o4755);
      h.chmod('/f', 0, 0o1755);
      expect(h.info('/f').mode).toBe(REG | 0o1755);
    });
    test('a chmod without bits takes them away', ({ h }) => {
      h.chmod('/f', 0, 0o4755);
      h.chmod('/f', 0, 0o755);
      expect(h.info('/f').mode).toBe(REG | 0o755);
    });
    test('fchmod of a directory gives it the bits', ({ h }) => {
      const dir = h.open('/sg', O.RDONLY | O.DIRECTORY);
      expect(h.host.fchmod(dir, 0o3777)).toBe(0);
      expect(h.finfo(dir).mode).toBe(DIR | 0o3777);
    });
    test('a file created is chowned through the handle that created it', ({ h }) => {
      const made = h.open('/sg/new', O.WRONLY | O.CREAT | O.EXCL, 0o644);
      expect(h.host.fchown(made, 1000, 77)).toBe(0);
      expect([h.finfo(made).uid, h.finfo(made).gid, h.info('/sg/new').uid]).toEqual([1000, 77, 1000]);
    });
    test('a directory created is chowned and given its bits by path', ({ h }) => {
      h.mkdir('/sg/dir', 0o755);
      expect(h.chown('/sg/dir', NOFOLLOW, 1000, 77)).toBe(0);
      expect(h.chmod('/sg/dir', 0, 0o2755)).toBe(0);
      const s = h.info('/sg/dir');
      expect([s.mode, s.uid, s.gid]).toEqual([DIR | 0o2755, 1000, 77]);
    });
    test('a link created is chowned itself, not its target', ({ h }) => {
      h.make('/sg/new', 'x');
      h.symlink('new', '/sg/link');
      expect(h.chown('/sg/link', NOFOLLOW, 1000, 77)).toBe(0);
      expect([h.info('/sg/link', NOFOLLOW).uid, h.info('/sg/link', NOFOLLOW).gid, h.info('/sg/new').uid]).toEqual([1000, 77, 0]);
    });
  });

  describe('chown and fchown', () => {
    const owner = (h: Wrapped, path: string, flags = 0) => [h.info(path, flags).uid, h.info(path, flags).gid];
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'x');
      h.symlink('f', '/l');
      return h;
    });

    test('chown sets the owner and the group', ({ h }) => {
      expect(h.chown('/f', 0, 1000, 100)).toBe(0);
      expect(owner(h, '/f')).toEqual([1000, 100]);
    });
    test.for([
      ['the owner', [KEEP, 7], [1000, 7]],
      ['the group', [5, KEEP], [5, 100]],
      ['both', [KEEP, KEEP], [1000, 100]],
    ] as const)('KEEP leaves %s as it is', ([_, ids, expected], { h }) => {
      h.chown('/f', 0, 1000, 100);
      expect(h.chown('/f', 0, ids[0], ids[1])).toBe(0);
      expect(owner(h, '/f')).toEqual(expected);
    });
    test('a link is followed', ({ h }) => {
      expect(h.chown('/l', 0, 11, 12)).toBe(0);
      expect([h.info('/f').uid, h.info('/l', NOFOLLOW).uid]).toEqual([11, 0]);
    });
    test('with NOFOLLOW the link itself is chowned', ({ h }) => {
      expect(h.chown('/l', NOFOLLOW, 21, 22)).toBe(0);
      expect([...owner(h, '/l', NOFOLLOW), h.info('/f').uid]).toEqual([21, 22, 0]);
    });
    test.for([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('chown of %s is %s', ([_, path, name], { h }) => {
      expect(h.chown(path, 0, 0, 0)).toBe(-E[name]);
    });
    test('fchown sets the owner through a descriptor', ({ h }) => {
      const fd = h.open('/f', O.RDONLY);
      expect(h.host.fchown(fd, 3, 4)).toBe(0);
      expect([h.finfo(fd).uid, h.finfo(fd).gid]).toEqual([3, 4]);
    });
    test('fchown of a descriptor the host does not have is EBADF', ({ h }) => { expect(h.host.fchown(999, 0, 0)).toBe(-E.EBADF); });
    test('a handle reaches an unlinked file', ({ h }) => {
      const fd = h.open('/f', O.RDONLY);
      h.unlink('/f');
      expect(h.host.fchown(fd, 8, 9)).toBe(0);
      expect([h.finfo(fd).uid, h.finfo(fd).gid]).toEqual([8, 9]);
    });
    test('a standard stream has no owner to change', ({ h }) => { expect(h.host.fchown(1, 0, 0)).toBe(-E.EPERM); });
    test('an id is 32 bits', ({ h }) => {
      h.chown('/f', 0, 4294967294, 0);
      expect(h.info('/f').uid).toBe(4294967294);
    });
  });

  describe('ftruncate', () => {
    const test = hostTest.extend('file', ({ host: h }) => {
      h.make('/f', '0123456789');
      const fd = h.open('/f', RW);
      return { h, fd };
    });

    test('a negative size is EINVAL and preserves the contents', ({ file: { h, fd } }) => {
      expect(h.ftruncate(fd, -1)).toBe(-E.EINVAL);
      expect(h.finfo(fd).size).toBe(10);
      expect(h.text(fd)).toBe('0123456789');
    });
    test('a smaller size cuts the file, and the position stays, past the end', ({ file: { h, fd } }) => {
      h.seek(fd, 8, 0);
      expect(h.ftruncate(fd, 4)).toBe(0);
      expect(h.info('/f').size).toBe(4);
      expect(h.seek(fd, 0, 1)).toBe(8);
      expect(h.read(fd, 4)).toHaveLength(0);
    });
    test('a larger size adds zeros, not the bytes that were cut', ({ file: { h, fd } }) => {
      h.ftruncate(fd, 4);
      expect(h.ftruncate(fd, 12)).toBe(0);
      expect(h.bytes(fd, 12)).toEqual([...enc('0123'), ...new Array(8).fill(0)]);
    });
    test('size 0 empties the file, and a write after it makes it 2 bytes', ({ file: { h, fd } }) => {
      expect(h.ftruncate(fd, 0)).toBe(0);
      expect(h.finfo(fd).size).toBe(0);
      h.seek(fd, 0, 0);
      expect(h.write(fd, 'ab')).toBe(2);
      expect(h.finfo(fd).size).toBe(2);
    });
    test('a file opened to append is truncated', ({ file: { h } }) => {
      const ap = h.open('/f', O.WRONLY | O.APPEND);
      expect(h.ftruncate(ap, 1)).toBe(0);
      expect(h.info('/f').size).toBe(1);
    });
    test.for([
      ['a file not opened for writing', (h: Wrapped) => h.ftruncate(h.open('/f', O.RDONLY), 0)],
      ['a directory', (h: Wrapped) => h.ftruncate(h.open('/', O.RDONLY | O.DIRECTORY), 0)],
      ['a standard stream', (h: Wrapped) => h.ftruncate(1, 0)],
    ] as const)('ftruncate of %s is EINVAL', ([_, call], { file: { h } }) => { expect(call(h)).toBe(-E.EINVAL); });
    test('ftruncate of a descriptor the host does not have is EBADF', ({ file: { h } }) => { expect(h.ftruncate(999, 0)).toBe(-E.EBADF); });
    test('a size the host cannot hold is EFBIG', ({ file: { h, fd } }) => { expect(h.ftruncate(fd, 2n ** 62n)).toBe(-E.EFBIG); });
  });

  describe('statfs', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.make('/f', 'x');
      h.symlink('f', '/l');
      return h;
    });

    test.for(['/', '/f', '/l'])('of %s has a magic number, a power of two block size and counts that add up', (path, { h }) => {
      const s = h.statfs(path);
      expect(s).toBeTypeOf('object');
      const { type, bsize, blocks, bfree, bavail, files, ffree, namelen, frsize } = s as Exclude<typeof s, number>;
      expect(type > 0n && bsize > 0n && (bsize & (bsize - 1n)) === 0n).toBe(true);
      expect(bfree <= blocks && bavail <= bfree && ffree <= files).toBe(true);
      expect(namelen).toBeGreaterThanOrEqual(255);
      expect(frsize).toBeGreaterThan(0);
    });
    test.for([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('of %s is %s', ([_, path, name], { h }) => {
      expect(h.statfs(path)).toBe(-E[name]);
    });
    test('of a link that leads to itself is ELOOP', ({ h }) => {
      h.symlink('loop', '/loop');
      expect(h.statfs('/loop')).toBe(-E.ELOOP);
    });
  });

  describe('the character devices', () => {
    const RDEV: Record<string, bigint> = { null: 0x103n, zero: 0x105n, full: 0x107n, random: 0x108n, urandom: 0x109n, tty: 0x500n };
    const open5 = (h: Wrapped) => ({ n: h.open('/dev/null', RW), z: h.open('/dev/zero', RW), f: h.open('/dev/full', RW), u: h.open('/dev/urandom', O.RDONLY), r: h.open('/dev/random', O.RDONLY) });

    test.for(Object.entries(RDEV))('/dev/%s is a character device of rdev %d, mode 0666, size 0 and one link', ([name, number], { h }) => {
      const s = h.info(`/dev/${name}`);
      expect([s.mode, s.rdev, s.size, s.nlink]).toEqual([CHR | 0o666, number, 0, 1]);
    });
    test('/dev is a directory that lists the devices', ({ h }) => {
      expect(h.info('/dev').mode & S_IFMT).toBe(DIR);
      const listed = h.entries(h.open('/dev', O.RDONLY | O.DIRECTORY));
      expect(listed.map((e) => e.name).sort()).toEqual(Object.keys(RDEV).sort());
      expect(listed.every((e) => e.type === CHR >> 12)).toBe(true);
    });
    test('a name below a device is ENOTDIR', ({ h }) => { expect(h.stat('/dev/null/x')).toBe(-E.ENOTDIR); });
    test('/dev/null reads 0 bytes and takes every write', ({ h }) => {
      const { n } = open5(h);
      expect(h.read(n, 10)).toHaveLength(0);
      expect(h.write(n, 'anything')).toBe(8);
    });
    test('/dev/zero reads zeros and takes every write', ({ h }) => {
      const { z } = open5(h);
      expect(h.bytes(z, 5)).toEqual([0, 0, 0, 0, 0]);
      expect(h.write(z, 'anything')).toBe(8);
    });
    test('/dev/full reads zeros and a write is ENOSPC', ({ h }) => {
      const { f } = open5(h);
      expect(h.bytes(f, 5)).toEqual([0, 0, 0, 0, 0]);
      expect(h.write(f, 'x')).toBe(-E.ENOSPC);
    });
    test('a device opened to read does not write', ({ h }) => { expect(h.write(open5(h).u, 'x')).toBe(-E.EBADF); });
    test('/dev/urandom fills a large read', ({ h }) => {
      const bytes = h.bytes(open5(h).u, 100000);
      expect(bytes).toHaveLength(100000);
      expect(bytes.slice(99000).some((b) => b !== 0)).toBe(true);
    });
    test('/dev/random differs between reads', ({ h }) => {
      const { r } = open5(h);
      expect(h.bytes(r, 32)).not.toEqual(h.bytes(r, 32));
    });
    describe.each(['n', 'z', 'f', 'u', 'r'] as const)('the device %s', (dev) => {
      test.for([[100, 0], [0, 1], [-1, 2]] as const)('a seek of %d from whence %d answers 0', ([offset, whence], { h }) => {
        expect(h.seek(open5(h)[dev], offset, whence)).toBe(0);
      });
      test('fstat is a character device', ({ h }) => { expect(h.finfo(open5(h)[dev]).mode & S_IFMT).toBe(CHR); });
      test('readdir is ENOTDIR', ({ h }) => { expect(h.host.readdir(open5(h)[dev], new Uint8Array(100))).toBe(-E.ENOTDIR); });
    });
    test.for([
      ['/dev/tty to open', 'ENXIO', (h: Wrapped) => h.open('/dev/tty', RW)],
      ['/dev/null with DIRECTORY', 'ENOTDIR', (h: Wrapped) => h.open('/dev/null', O.RDONLY | O.DIRECTORY)],
      ['/dev/null with CREAT and EXCL', 'EEXIST', (h: Wrapped) => h.open('/dev/null', O.WRONLY | O.CREAT | O.EXCL)],
      ['a name below /dev/null', 'ENOTDIR', (h: Wrapped) => h.open('/dev/null/x', O.RDONLY)],
      ['unlink of /dev/null', 'EPERM', (h: Wrapped) => h.unlink('/dev/null')],
      ['rename of /dev/null', 'EPERM', (h: Wrapped) => h.rename('/dev/null', '/x')],
      ['ftruncate of /dev/null', 'EINVAL', (h: Wrapped) => h.ftruncate(open5(h).n, 0)],
      ['mkdir of /dev/null', 'EEXIST', (h: Wrapped) => h.mkdir('/dev/null')],
      ['rmdir of /dev', 'EBUSY', (h: Wrapped) => h.unlink('/dev', REMOVEDIR)],
      ['rename of /dev', 'EBUSY', (h: Wrapped) => h.rename('/dev', '/x')],
      ['rename onto /dev', 'EBUSY', (h: Wrapped) => h.rename('/dev/null', '/dev')],
      ['rename of a missing path onto /dev', 'ENOENT', (h: Wrapped) => h.rename('/x', '/dev')],
    ] as const)('%s is %s', ([_, name, call], { h }) => { expect(call(h)).toBe(-E[name]); });
    test('/dev/null opens with TRUNC', ({ h }) => { expect(h.open('/dev/null', O.WRONLY | O.TRUNC)).toBeGreaterThanOrEqual(3); });
  });

  // The overlay applies to the path the links lead to, not to the text the guest wrote.
  describe('a device reached through a link', () => {
    const test = hostTest.extend('h', ({ host: h }) => {
      h.symlink('/dev/null', '/null');
      h.symlink('/dev', '/d');
      h.mkdir('/sub');
      h.symlink('../dev/zero', '/sub/z');
      return h;
    });

    test.for([['/null', 0x103n], ['/d/zero', 0x105n], ['/sub/z', 0x105n], ['/dev/../dev/zero', 0x105n]] as const)('%s is the device of rdev %d', ([path, rdev], { h }) => {
      expect(h.info(path).rdev).toBe(rdev);
    });
    test('a link to a device has the mode of the device', ({ h }) => { expect(h.info('/null').mode).toBe(CHR | 0o666); });
    test('a link to a device is a link until it is followed', ({ h }) => {
      expect(h.info('/null', NOFOLLOW).mode & S_IFMT).toBe(LNK);
      expect(h.readlink('/null')).toBe('/dev/null');
    });
    test('a link to /dev is a directory', ({ h }) => { expect(h.info('/d').mode & S_IFMT).toBe(DIR); });
    test.for([['/d/null/x', 'ENOTDIR'], ['/d/missing', 'ENOENT']] as const)('stat of %s is %s', ([path, name], { h }) => { expect(h.stat(path)).toBe(-E[name]); });
    test('a write to the device and a read from another through links work', ({ h }) => {
      const n = h.open('/null', RW), z = h.open('/sub/z', O.RDONLY);
      expect(h.write(n, 'gone')).toBe(4);
      expect(h.bytes(z, 3)).toEqual([0, 0, 0]);
      expect(h.finfo(n).mode & S_IFMT).toBe(CHR);
    });
    test.for([
      ['DIRECTORY', 'ENOTDIR', O.RDONLY | O.DIRECTORY],
      ['CREAT and EXCL', 'EEXIST', RW | O.CREAT | O.EXCL],
      ['NOFOLLOW', 'ELOOP', O.RDONLY | O.NOFOLLOW],
    ] as const)('open of the link with %s is %s', ([_, name, flags], { h }) => { expect(h.open('/null', flags)).toBe(-E[name]); });
    test('a link to /dev lists the devices', ({ h }) => {
      expect(h.entries(h.open('/d', O.RDONLY | O.DIRECTORY)).map((e) => e.name).sort()).toEqual(['full', 'null', 'random', 'tty', 'urandom', 'zero']);
    });
    test('the device is not the host\'s to change: chmod is EPERM', ({ h }) => { expect(h.chmod('/null', 0, 0o600)).toBe(-E.EPERM); });
    test('unlink removes the link, not the device', ({ h }) => {
      expect(h.unlink('/null')).toBe(0);
      expect(h.stat('/null')).toBe(-E.ENOENT);
      expect(h.info('/dev/null').rdev).toBe(0x103n);
    });
  });

  describe('the functions of a kind of network that come together', () => {
    const count = (h: Wrapped, ...names: (keyof Host)[]) => names.filter((n) => typeof h.host[n] === 'function').length;
    test('a host has connect, connectStatus and shutdown, or none', ({ h }) => { expect([0, 3]).toContain(count(h, 'connect', 'connectStatus', 'shutdown')); });
    test('a host has openDatagram, sendto and recvfrom, or none', ({ h }) => { expect([0, 3]).toContain(count(h, 'openDatagram', 'sendto', 'recvfrom')); });
  });

  describe('network streams', () => {
    // 192.0.2.1 is of a network reserved for documentation (RFC 5737): no host serves it unless its embedder says so.
    const name = Uint8Array.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1, 0, 9]);
    const test = hostTest.extend('h', ({ host: h, skip }) => {
      skip(typeof h.host.connect !== 'function', 'the host serves no streams');
      return h;
    });

    test('a kind of destination the host does not know is ENETUNREACH', ({ h }) => { expect(h.host.connect!(99, name)).toBe(-E.ENETUNREACH); });
    test('a destination the host does not serve is ENETUNREACH', ({ h }) => { expect(h.host.connect!(1, name)).toBe(-E.ENETUNREACH); });
    test('connectStatus and shutdown of a descriptor the host does not have are errors', ({ h }) => {
      expect(h.host.connectStatus!(99)).toBeLessThan(0);
      expect(h.host.shutdown!(99, 2)).toBeLessThan(0);
    });
    // The default of a host is to serve nothing outside the run (host.h, ARMU_HOST_STREAM_UNIX): a path nobody registered is a path with no file.
    test.for(['/armuser-conformance/missing.sock', '/var/run/docker.sock', '/dev/log'])('a path of the local kind that nobody serves, %s, is ENOENT', (path, { h }) => {
      expect(h.host.connect!(2, enc(path))).toBe(-E.ENOENT);
    });
  });

  describe('datagrams', () => {
    const name = Uint8Array.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1, 0, 9]);
    const test = hostTest.extend('datagram', ({ host: h, skip }) => {
      skip(typeof h.host.openDatagram !== 'function', 'the host serves no datagrams');
      const from = new Uint8Array(18); const bytes = new Uint8Array(16);
      const fd = h.host.openDatagram!(1);
      return { h, fd, from, bytes };
    });

    test('a kind of endpoint the host does not know is ENETUNREACH', ({ datagram: { h } }) => { expect(h.host.openDatagram!(99)).toBe(-E.ENETUNREACH); });
    test('an endpoint is a descriptor', ({ datagram: { fd } }) => { expect(fd).toBeGreaterThanOrEqual(3); });
    test('nothing has arrived at a new endpoint, and it is not ready for a receive', ({ datagram: { h, fd, from, bytes } }) => {
      expect(h.host.recvfrom!(fd, from, bytes)).toBe(-E.EAGAIN);
      expect(h.host.poll!(fd, 1 | 4) & 1).toBe(0);
    });
    test('a datagram to a destination the host does not serve is ENETUNREACH', ({ datagram: { h, fd } }) => { expect(h.host.sendto!(fd, name, Uint8Array.from([1, 2, 3]))).toBe(-E.ENETUNREACH); });
    test('a name of another length is ENETUNREACH', ({ datagram: { h, fd } }) => { expect(h.host.sendto!(fd, name.subarray(0, 6), Uint8Array.from([1]))).toBe(-E.ENETUNREACH); });
    test('sendto and recvfrom on a descriptor the host does not have are errors', ({ datagram: { h, from, bytes } }) => {
      expect(h.host.sendto!(99, name, bytes)).toBeLessThan(0);
      expect(h.host.recvfrom!(99, from, bytes)).toBeLessThan(0);
    });
    test('a closed endpoint is no descriptor', ({ datagram: { h, fd, from, bytes } }) => {
      expect(h.host.close(fd)).toBe(0);
      expect(h.host.recvfrom!(fd, from, bytes)).toBeLessThan(0);
    });
  });

  describe('clocks', () => {
    test('realtime is a bigint of nanoseconds since 1970-01-01 UTC', ({ h }) => {
      expect(h.host.clock(0)).toBeTypeOf('bigint');
      expect(h.host.clock(0) > 1_600_000_000n * 1_000_000_000n).toBe(true);
    });
    test('monotonic is a non-negative bigint that never goes back', ({ h }) => {
      const mono = h.host.clock(1);
      expect(mono).toBeTypeOf('bigint');
      expect(mono >= 0n).toBe(true);
      expect(h.host.clock(1) >= mono).toBe(true);
    });
    test('realtime does not go back by more than a second', ({ h }) => {
      const real = h.host.clock(0);
      expect(h.host.clock(0) >= real - 1_000_000_000n).toBe(true);
    });
    test('a clock the host does not have is an error', ({ h }) => { expect(h.host.clock(7) < 0n).toBe(true); });
  });

  describe('sleep', () => {
    const test = hostTest.extend('h', ({ host: h, skip }) => {
      skip(typeof h.host.sleep !== 'function', 'the host does not sleep');
      return h;
    });

    // Both hosts of the package wait and answer 0 (host.h also lets a host answer EAGAIN to hand the wait to the embedder).
    test('a sleep answers 0 and moves the monotonic clock at least as far as the sleep', ({ h }) => {
      const before = h.host.clock(1);
      expect(h.host.sleep!(200_000n)).toBe(0);
      expect(h.host.clock(1) - before >= 200_000n).toBe(true);
    });
  });

  describe('random', () => {
    test('random fills the buffer with bytes that differ between calls', ({ h }) => {
      const a = new Uint8Array(256), b = new Uint8Array(256);
      expect(h.host.random(a)).toBe(0);
      expect(h.host.random(b)).toBe(0);
      expect([...a]).not.toEqual([...b]);
      expect(a.some((x) => x !== 0)).toBe(true);
    });
    test('an empty buffer is filled with nothing', ({ h }) => { expect(h.host.random(new Uint8Array(0))).toBe(0); });
    test('a buffer larger than 64 KiB is filled whole', ({ h }) => {
      const big = new Uint8Array(200000);
      expect(h.host.random(big)).toBe(0);
      expect(big.subarray(150000).some((x) => x !== 0)).toBe(true);
    });
  });
}

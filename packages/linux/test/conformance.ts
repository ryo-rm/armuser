// The conformance list of the host table (host.h): every function of the table, checked against the contract that header states. A host passes if its object
// answers each check as the header does. `conformance(makeArea)` registers the tests, in the `describe` it is called in: `makeArea` makes a new, empty file
// area and returns a function that makes a host over it, `(io) => host`, where `io` holds the standard streams and the local sockets the embedder serves:
// `stdin` is the bytes the host serves as fd 0 to their end or a ReadableStream, `stdout` and `stderr` receive each chunk the guest writes to fds 1 and 2,
// valid during the call. A host made over the same area sees the files of the host made before it (the layer opens its files again by path after a restore).
import { beforeEach, describe, expect, test } from 'vitest';
import type { Connection, DriveHooks, Host } from '@armuser/linux';

export interface Io {
  stdin?: Uint8Array | ReadableStream<Uint8Array>;
  stdout?: (chunk: Uint8Array) => void;
  stderr?: (chunk: Uint8Array) => void;
  unixSockets?: Record<string, (path: string) => Connection>;
}
export type MakeHost = (io?: Io) => Host & DriveHooks;

const enc = (s: string) => new TextEncoder().encode(s), dec = (b: Uint8Array) => new TextDecoder().decode(b);
const E = { EAGAIN: 11, ENETUNREACH: 101, EPERM: 1, ENOENT: 2, ENXIO: 6, EBADF: 9, EEXIST: 17, ENOTDIR: 20, EISDIR: 21, EINVAL: 22, ENOSPC: 28, ESPIPE: 29, ENOSYS: 38, ENOTEMPTY: 39, ELOOP: 40, EFBIG: 27 };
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
export function conformance(makeArea: () => MakeHost, { linkOfLink }: { linkOfLink: 0 | -38 }): void {
  let area: MakeHost, h: Wrapped, out: Buffer[], err: Buffer[];
  const open = (io: Io = {}) => wrap(area({ stdin: new Uint8Array(0), stdout: (b) => out.push(Buffer.from(b)), stderr: (b) => err.push(Buffer.from(b)), ...io }));
  beforeEach(() => { area = makeArea(); out = []; err = []; h = open(); });

  describe('standard streams', () => {
    test('fd 0 serves the bytes of stdin to their end, in pieces', () => {
      const s = open({ stdin: enc('input') });
      expect(s.text(0, 3)).toBe('inp');
      expect(s.text(0, 10)).toBe('ut');
      expect(s.read(0, 10)).toHaveLength(0);
    });
    test.each([[1, 'out'], [2, 'err']])('fd %d takes writes', (fd, text) => {
      expect(h.write(fd, text)).toBe(3);
      expect(Buffer.concat(fd === 1 ? out : err).toString()).toBe(text);
    });
    test('fd 0 refuses a write and fd 1 refuses a read with EBADF', () => {
      expect(h.write(0, 'x')).toBe(-E.EBADF);
      expect(h.read(1, 1)).toBe(-E.EBADF);
    });
    test.each([0, 1, 2])('fd %d cannot seek', (fd) => { expect(h.seek(fd, 0, 0)).toBe(-E.ESPIPE); });
    test.each([0, 1, 2])('fd %d is a FIFO', (fd) => { expect(h.finfo(fd).mode & S_IFMT).toBe(FIFO); });
    test('a standard stream that never answers "not now" is ready for what is asked', () => {
      expect(h.host.poll!(0, 1)).toBe(1);
      expect(h.host.poll!(1, 4)).toBe(4);
      expect(h.host.poll!(2, 4)).toBe(4);
      expect(h.host.poll!(1, 0)).toBe(0);
    });
    test('poll of a descriptor the host does not have is an error', () => { expect(h.host.poll!(99, 1)).toBeLessThan(0); });
  });

  describe('standard input as a ReadableStream', () => {
    let stream: ReadableStream<Uint8Array>, state: ReturnType<typeof readable>['state'], s: Wrapped;
    const arrival = () => s.host.wait!(null, never);
    beforeEach(() => { ({ stream, state } = readable()); s = open({ stdin: stream }); });

    test('a read with nothing in the stream answers "not now", and poll says it is not readable', () => {
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
      expect(s.host.poll!(0, 1) & 1).toBe(0);
    });
    test('the bytes of a chunk are read in pieces once it has arrived', async () => {
      s.read(0, 1);   // the read the host wakes the embedder for
      const woken = arrival();
      state.controller.enqueue(enc('abc'));
      await woken;
      expect(s.host.poll!(0, 1) & 1).toBe(1);
      expect(s.text(0, 2)).toBe('ab');
      expect(s.text(0, 8)).toBe('c');
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
    });
    test('the end of the stream is the end of fd 0', async () => {
      s.read(0, 1);
      const ended = arrival();
      state.controller.close();
      await ended;
      expect(s.host.poll!(0, 1) & 16).toBe(16);
      expect(s.read(0, 8)).toHaveLength(0);
    });
    test('the stream is the embedder\'s again once the guest closed fd 0, and the host never cancelled it', () => {
      expect(s.read(0, 8)).toBe(-E.EAGAIN);
      expect(s.host.close(0)).toBe(0);
      expect(stream.locked).toBe(false);
      expect(state.cancelled).toBe(false);
    });
  });

  // A connection the embedder serves at a path of the local kind (unixSockets).
  describe('a local stream the embedder serves', () => {
    const PATH = '/run/conformance.sock';
    let c: { fd: number; sent: Promise<string[]>; closed: Promise<void>; feed: ReadableStreamDefaultController<Uint8Array>; host: Wrapped['host'] };
    beforeEach((ctx) => {
      let feed!: ReadableStreamDefaultController<Uint8Array>, firstWrite!: (chunks: string[]) => void, closedWrite!: () => void;
      const got: string[] = [];
      const sent = new Promise<string[]>((resolve) => { firstWrite = resolve; });
      const closed = new Promise<void>((resolve) => { closedWrite = resolve; });
      const connection = (): Connection => ({
        readable: new ReadableStream({ start(controller) { feed = controller; } }),
        writable: new WritableStream({ write(chunk) { got.push(dec(chunk)); firstWrite(got); }, close() { closedWrite(); } }),
      });
      const { host } = open({ unixSockets: { [PATH]: connection } });
      if (typeof host.connect !== 'function') ctx.skip('the host serves no streams');
      const fd = host.connect!(2, enc(PATH));
      c = { fd, sent, closed, get feed() { return feed; }, host };
    });

    test('connect answers a descriptor, and the connection is made', () => {
      expect(c.fd).toBeGreaterThanOrEqual(3);
      expect(c.host.connectStatus!(c.fd)).toBe(0);
    });
    test('a read with nothing yielded answers "not now"', () => { expect(c.host.read(c.fd, new Uint8Array(8))).toBe(-E.EAGAIN); });
    test('what the guest writes is written to the writable of the connection', async () => {
      expect(c.host.write(c.fd, enc('ping'))).toBe(4);
      expect(await c.sent).toEqual(['ping']);
    });
    test('what the readable yields is what the guest reads', async () => {
      c.host.read(c.fd, new Uint8Array(1));
      const woken = c.host.wait!(null, never);
      c.feed.enqueue(enc('pong'));
      await woken;
      const buf = new Uint8Array(8);
      expect(dec(buf.subarray(0, c.host.read(c.fd, buf)))).toBe('pong');
    });
    test('a shutdown of the writing side closes the writable', async () => {
      expect(c.host.shutdown!(c.fd, 1)).toBe(0);
      await c.closed;
    });
    test('the end of the readable is the end of the stream', async () => {
      c.host.read(c.fd, new Uint8Array(1));
      c.feed.close();
      while (!(c.host.poll!(c.fd, 1) & 1)) await c.host.wait!(null, never);
      expect(c.host.read(c.fd, new Uint8Array(8))).toBe(0);
      expect(c.host.close(c.fd)).toBe(0);
    });
  });

  describe('descriptors and positions', () => {
    let fd: number;
    beforeEach(() => { fd = h.open('/a', RW | O.CREAT, 0o640); h.write(fd, 'hello world'); });

    test('a write advances the position', () => { expect(h.seek(fd, 0, 1)).toBe(11); });
    test('a seek from the start, then a read, gives the rest', () => {
      expect(h.seek(fd, 6, 0)).toBe(6);
      expect(h.text(fd, 100)).toBe('world');
    });
    test('a read at the end of the file gets 0 bytes', () => { expect(h.read(fd, 10)).toHaveLength(0); });
    test('a seek from the end counts back from the size', () => { expect(h.seek(fd, -5, 2)).toBe(6); });
    test('a seek from the current position counts from it', () => {
      h.seek(fd, 6, 0);
      expect(h.seek(fd, -2, 1)).toBe(4);
      expect(h.text(fd, 3)).toBe('o w');
    });
    test('a negative position is EINVAL', () => { expect(h.seek(fd, -1, 0)).toBe(-E.EINVAL); });
    test('an unknown whence is EINVAL', () => { expect(h.seek(fd, 0, 3)).toBe(-E.EINVAL); });
    test('a failed seek moves nothing', () => {
      h.seek(fd, 7, 0);
      h.seek(fd, -1, 0);
      expect(h.seek(fd, 0, 1)).toBe(7);
    });
    test('a position past the end reads 0 bytes', () => {
      expect(h.seek(fd, 20, 0)).toBe(20);
      expect(h.read(fd, 4)).toHaveLength(0);
    });
    test('a write past the end leaves a hole of zeros', () => {
      h.seek(fd, 20, 0);
      expect(h.write(fd, 'X')).toBe(1);
      expect(h.info('/a').size).toBe(21);
      h.seek(fd, 11, 0);
      expect(h.bytes(fd, 9)).toEqual(new Array(9).fill(0));
    });
    test.each([
      ['close', (f: number) => h.host.close(f)],
      ['read', (f: number) => h.read(f, 1)],
      ['write', (f: number) => h.write(f, 'x')],
      ['seek', (f: number) => h.seek(f, 0, 0)],
    ])('%s of a closed descriptor is EBADF', (_, call) => {
      expect(h.host.close(fd)).toBe(0);
      expect(call(fd)).toBe(-E.EBADF);
    });
    test('the mode asked for at the creation is kept, whatever the umask of the process', () => { expect(h.info('/a').mode).toBe(REG | 0o640); });
  });

  describe('seek limits', () => {
    let fd: number;
    beforeEach(() => { fd = h.open('/seek', RW | O.CREAT); h.write(fd, 'abcdef'); h.seek(fd, 5, 0); });

    // 5 + (2^63 - 1) does not fit an offset: a wrapped sum is a negative number, which the guest would take for an errno.
    test.each([[1, 'the current position'], [2, 'the end']])('a seek that would pass the largest offset from %d (%s) is EINVAL', (whence) => {
      expect(h.host.seek(fd, (1n << 63n) - 1n, whence)).toBe(-BigInt(E.EINVAL));
    });
    test('a refused seek moves nothing, and a read still works', () => {
      h.host.seek(fd, (1n << 63n) - 1n, 1);
      expect(h.seek(fd, 0, 1)).toBe(5);
      expect(h.text(fd, 10)).toBe('f');
    });
  });

  describe('the direction of a descriptor', () => {
    beforeEach(() => { h.make('/f', 'data'); });
    test('a descriptor opened to read refuses a write', () => { expect(h.write(h.open('/f', O.RDONLY), 'x')).toBe(-E.EBADF); });
    test('a descriptor opened to write refuses a read', () => { expect(h.read(h.open('/f', O.WRONLY), 1)).toBe(-E.EBADF); });
    test('what one descriptor writes another reads', () => {
      const r = h.open('/f', O.RDONLY), w = h.open('/f', O.WRONLY);
      expect(h.write(w, 'D')).toBe(1);
      expect(h.text(r)).toBe('Data');
    });
  });

  describe('open', () => {
    beforeEach(() => { h.make('/f', 'data'); h.mkdir('/d'); h.symlink('f', '/l'); });

    test.each([
      ['a missing file', 'ENOENT', () => h.open('/missing', O.RDONLY)],
      ['an existing file with CREAT and EXCL', 'EEXIST', () => h.open('/f', O.RDONLY | O.CREAT | O.EXCL)],
      ['a name below a file', 'ENOTDIR', () => h.open('/f/x', O.RDONLY)],
      ['a new name in a missing directory', 'ENOENT', () => h.open('/missing/x', O.RDONLY | O.CREAT)],
      ['a file with DIRECTORY', 'ENOTDIR', () => h.open('/f', O.RDONLY | O.DIRECTORY)],
      ['a directory to write', 'EISDIR', () => h.open('/d', O.WRONLY)],
      ['a directory with CREAT', 'EISDIR', () => h.open('/d', O.RDONLY | O.CREAT)],
      ['a link with NOFOLLOW', 'ELOOP', () => h.open('/l', O.RDONLY | O.NOFOLLOW)],
    ] as const)('%s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });

    test('CREAT and EXCL make a new file', () => { expect(h.open('/new', O.WRONLY | O.CREAT | O.EXCL)).toBeGreaterThanOrEqual(3); });
    test('exclusive creation at a dangling link leaves its target absent', () => {
      expect(h.symlink('missing', '/dangling')).toBe(0);
      expect(h.open('/dangling', O.WRONLY | O.CREAT | O.EXCL)).toBe(-E.EEXIST);
      expect(h.stat('/missing')).toBe(-E.ENOENT);
      expect(h.open('/dangling', O.WRONLY | O.CREAT)).toBeGreaterThanOrEqual(3);
      expect(h.info('/missing').size).toBe(0);
    });
    test('an empty write beyond the end preserves the size and position', () => {
      const fd = h.open('/f', RW);
      expect(h.seek(fd, 10, 0)).toBe(10);
      expect(h.write(fd, '')).toBe(0);
      expect(h.seek(fd, 0, 1)).toBe(10);
      expect(h.info('/f').size).toBe(4);
    });
    test('a directory opens with DIRECTORY', () => { expect(h.open('/d', O.RDONLY | O.DIRECTORY)).toBeGreaterThanOrEqual(3); });
    test('a symbolic link is followed unless NOFOLLOW says not', () => { expect(h.text(h.open('/l', O.RDONLY))).toBe('data'); });
    test('TRUNC empties the file', () => {
      const t = h.open('/f', RW | O.TRUNC);
      expect(h.info('/f').size).toBe(0);
      expect(h.read(t, 4)).toHaveLength(0);
    });
    test('a file opened to append reads from the position', () => {
      h.make('/ap', 'abc');
      expect(h.text(h.open('/ap', RW | O.APPEND), 1)).toBe('a');
    });
    test('every write to a file opened to append goes to the end and leaves the position there', () => {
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
    test('descriptors are distinct while open', () => { expect(h.open('/f', O.RDONLY)).not.toBe(h.open('/f', O.RDONLY)); });
  });

  describe('stat and fstat', () => {
    beforeEach(() => { h.make('/f', 'twelve bytes', 0o640); h.mkdir('/d', 0o750); h.symlink('f', '/l'); h.symlink('nothing', '/dangling'); });

    test('a file has its size, type and mode, one name, an inode and no device', () => {
      const s = h.info('/f');
      expect([s.size, s.mode, s.nlink, s.rdev]).toEqual([12, REG | 0o640, 1, 0n]);
      expect(s.ino).not.toBe(0n);
    });
    test('a file nobody changed the owner of belongs to 0:0', () => { expect([h.info('/f').uid, h.info('/f').gid]).toEqual([0, 0]); });
    test('a directory has its mode and at least two links', () => {
      expect(h.info('/d').mode).toBe(DIR | 0o750);
      expect(h.info('/d').nlink).toBeGreaterThanOrEqual(2);
    });
    test('stat follows a link', () => { expect(h.info('/l').ino).toBe(h.info('/f').ino); });
    test('stat with NOFOLLOW describes the link: mode 0777, the length of its target as size', () => {
      const link = h.info('/l', NOFOLLOW);
      expect([link.mode, link.size]).toEqual([LNK | 0o777, 1]);
      expect(link.ino).not.toBe(h.info('/f').ino);
    });
    test('a dangling link is ENOENT, and with NOFOLLOW it is a link', () => {
      expect(h.stat('/dangling')).toBe(-E.ENOENT);
      expect(h.info('/dangling', NOFOLLOW).mode & S_IFMT).toBe(LNK);
    });
    test.each([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('%s is %s', (_, path, name) => {
      expect(h.stat(path)).toBe(-E[name]);
    });
    test('fstat reports the inode of the path, and a write through the descriptor moves the size', () => {
      const fd = h.open('/f', RW);
      expect(h.finfo(fd).ino).toBe(h.info('/f').ino);
      h.write(fd, 'ABC');
      expect(h.finfo(fd).size).toBe(12);
      h.seek(fd, 0, 2);
      h.write(fd, '!');
      expect([h.finfo(fd).size, h.info('/f').size]).toEqual([13, 13]);
    });
    test('fstat of a directory is a directory', () => { expect(h.finfo(h.open('/d', O.RDONLY | O.DIRECTORY)).mode & S_IFMT).toBe(DIR); });
    test('fstat of a descriptor the host does not have is EBADF', () => { expect(h.fstat(999)).toBe(-E.EBADF); });
    test('a write does not move the modification time back', () => {
      const before = h.info('/f').mtime, fd = h.open('/f', RW);
      h.write(fd, 'x');
      expect(h.info('/f').mtime >= before).toBe(true);
    });
    test('the times are nanoseconds since 1970 and close to the realtime clock', () => {
      const gap = h.info('/f').mtime - h.host.clock(0);
      expect(gap < 3600_000_000_000n && gap > -3600_000_000_000n).toBe(true);
    });
    test.each([
      ['stat', (b: Uint8Array) => h.host.stat(enc('/f'), 0, b)],
      ['fstat', (b: Uint8Array) => h.host.fstat(h.open('/f', O.RDONLY), b)],
      ['statfs', (b: Uint8Array) => h.host.statfs(enc('/'), b)],
    ])('%s leaves the reserved bytes of a 96-byte out alone', (name, call) => {
      const b = new Uint8Array(96).fill(0xaa);
      expect(call(b)).toBe(0);
      expect(b.subarray(name === 'fstat' ? 72 : 64).every((x) => x === 0xaa)).toBe(true);
    });
  });

  describe('readdir', () => {
    const LONG = 'n'.repeat(200), NAMES = ['a', 'b', 'café', 'l', LONG, 'sub'];
    let fd: number;
    beforeEach(() => {
      h.mkdir('/d'); h.make('/d/b', 'b'); h.make('/d/a', 'a'); h.mkdir('/d/sub'); h.symlink('a', '/d/l'); h.make('/d/café', 'x'); h.make(`/d/${LONG}`, 'x');
      fd = h.open('/d', O.RDONLY | O.DIRECTORY);
    });

    test('each name is listed once, without . and ..', () => { expect(h.entries(fd).map((e) => e.name).sort()).toEqual([...NAMES].sort()); });
    test('the type of each entry is that of the file', () => {
      const type = Object.fromEntries(h.entries(fd).map((e) => [e.name, e.type]));
      expect([type.a, type.sub, type.l]).toEqual([REG >> 12, DIR >> 12, LNK >> 12]);
    });
    test('the inode of an entry is that of its stat', () => { expect(h.entries(fd).find((e) => e.name === 'a')!.ino).toBe(h.info('/d/a').ino); });
    test('the end stays the end', () => {
      h.entries(fd);
      expect(h.host.readdir(fd, new Uint8Array(4096))).toBe(0);
    });
    test('rewinding lists the same names in the same order', () => {
      const first = h.entries(fd).map((e) => e.name);
      expect(h.seek(fd, 0, 0)).toBe(0);
      expect(h.entries(fd).map((e) => e.name)).toEqual(first);
    });
    test('a buffer that holds one record at a time loses no name', () => {
      const first = h.entries(fd).map((e) => e.name);
      h.seek(fd, 0, 0);
      expect(h.entries(fd, 11 + 200).map((e) => e.name)).toEqual(first);
    });
    test('a buffer too small for the next record is EINVAL', () => { expect(h.host.readdir(fd, new Uint8Array(10))).toBe(-E.EINVAL); });
    test.each([[3, 0], [0, 1]])('a seek to %d from whence %d of a directory is EINVAL: only the start can be sought', (offset, whence) => {
      expect(h.seek(fd, offset, whence)).toBe(-E.EINVAL);
    });
    test('a directory is not read as a file', () => { expect(h.read(fd, 1)).toBeLessThan(0); });
    test('readdir of a file is ENOTDIR', () => { expect(h.host.readdir(h.open('/d/a', O.RDONLY), new Uint8Array(100))).toBe(-E.ENOTDIR); });
    test('readdir of a descriptor the host does not have is EBADF', () => { expect(h.host.readdir(999, new Uint8Array(100))).toBe(-E.EBADF); });
    test('an empty directory lists nothing', () => {
      h.mkdir('/empty');
      expect(h.names('/empty')).toEqual([]);
    });
    // As rm -rf does: it removes each name it has read before it asks for more.
    test('each entry is returned once when the guest removes what it has read', () => {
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
    test('mkdir makes a directory with the mode asked for, whatever the umask of the process', () => {
      expect(h.mkdir('/d', 0o700)).toBe(0);
      expect(h.info('/d').mode).toBe(DIR | 0o700);
    });
    test.each([
      ['an existing directory', 'EEXIST', () => { h.mkdir('/d'); return h.mkdir('/d'); }],
      ['an existing file', 'EEXIST', () => { h.make('/f', 'x'); return h.mkdir('/f'); }],
      ['a missing parent', 'ENOENT', () => h.mkdir('/missing/d')],
      ['a parent that is a file', 'ENOTDIR', () => { h.make('/f', 'x'); return h.mkdir('/f/d'); }],
    ] as const)('mkdir of %s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });
    test.each([
      ['a directory without REMOVEDIR', 'EISDIR', () => h.unlink('/d')],
      ['a directory that is not empty with REMOVEDIR', 'ENOTEMPTY', () => h.unlink('/d', REMOVEDIR)],
      ['a file with REMOVEDIR', 'ENOTDIR', () => h.unlink('/f', REMOVEDIR)],
      ['a missing name', 'ENOENT', () => h.unlink('/missing')],
      ['a name below a file', 'ENOTDIR', () => h.unlink('/f/x')],
    ] as const)('unlink of %s is %s', (_, name, call) => {
      h.mkdir('/d'); h.make('/d/x', 'x'); h.make('/f', 'x');
      expect(call()).toBe(-E[name]);
    });
    test('unlink removes a file, and REMOVEDIR an empty directory', () => {
      h.mkdir('/d'); h.make('/d/x', 'x');
      expect(h.unlink('/d/x')).toBe(0);
      expect(h.unlink('/d', REMOVEDIR)).toBe(0);
      expect(h.stat('/d')).toBe(-E.ENOENT);
    });
    test('unlink of a symbolic link removes the link, not its target', () => {
      h.make('/f', 'x'); h.symlink('f', '/l');
      expect(h.unlink('/l')).toBe(0);
      expect(h.slurp('/f')).toBe('x');
    });
  });

  describe('rename', () => {
    beforeEach(() => { h.make('/a', 'A'); h.make('/b', 'B'); h.mkdir('/d'); h.mkdir('/e'); h.make('/e/x', 'x'); h.mkdir('/empty'); });

    test('rename moves a name', () => {
      expect(h.rename('/a', '/c')).toBe(0);
      expect(h.stat('/a')).toBe(-E.ENOENT);
      expect(h.slurp('/c')).toBe('A');
    });
    test('a file replaces a file', () => {
      expect(h.rename('/a', '/b')).toBe(0);
      expect(h.slurp('/b')).toBe('A');
    });
    test('a directory replaces an empty directory', () => { expect(h.rename('/d', '/empty')).toBe(0); });
    test('a name renamed to itself is 0', () => { expect(h.rename('/b', '/b')).toBe(0); });
    test('a link moves as a link', () => {
      h.symlink('b', '/l');
      expect(h.rename('/l', '/l2')).toBe(0);
      expect(h.info('/l2', NOFOLLOW).mode & S_IFMT).toBe(LNK);
    });
    test.each([
      ['a missing name', 'ENOENT', () => h.rename('/missing', '/z')],
      ['a file onto a directory', 'EISDIR', () => h.rename('/b', '/d')],
      ['a directory onto a file', 'ENOTDIR', () => h.rename('/d', '/b')],
      ['a directory onto a directory that is not empty', 'ENOTEMPTY', () => h.rename('/d', '/e')],
      ['a directory into itself', 'EINVAL', () => h.rename('/e', '/e/sub')],
      ['a name into a missing directory', 'ENOENT', () => h.rename('/b', '/missing/b')],
      ['a name below a file', 'ENOTDIR', () => h.rename('/b', '/e/x/b')],
    ] as const)('rename of %s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });
  });

  describe('a handle through changes of its name', () => {
    let f: number;
    beforeEach(() => { h.make('/f', 'first'); h.make('/g', 'second'); f = h.open('/f', RW); });

    test('the descriptor follows a rename', () => {
      expect(h.text(f, 2)).toBe('fi');
      expect(h.rename('/f', '/f2')).toBe(0);
      expect(h.text(f, 3)).toBe('rst');
      expect(h.write(f, '!')).toBe(1);
      expect(h.slurp('/f2')).toBe('first!');
    });
    test('a file replaced by a rename stays readable through its descriptor', () => {
      const g = h.open('/g', O.RDONLY);
      expect(h.rename('/f', '/g')).toBe(0);
      expect(h.text(g)).toBe('second');
      expect(h.slurp('/g')).toBe('first');
    });
    test('the link count of a file with no name is 0', () => {
      h.unlink('/f');
      expect(h.finfo(f).nlink).toBe(0);
    });
    test('an unlinked file is read and written until it is closed', () => {
      h.unlink('/f');
      expect(h.text(f)).toBe('first');
      expect(h.write(f, 'more')).toBe(4);
      expect(h.finfo(f).size).toBe(9);
    });
    test('the name made again is another file', () => {
      h.unlink('/f');
      h.make('/f', 'new');
      expect(h.text(f, 5)).toBe('first');
      expect(h.slurp('/f')).toBe('new');
    });
  });

  describe('a second host over the files', () => {
    let second: Wrapped, fd: number;
    beforeEach(() => { h.make('/f', 'persisted'); fd = h.open('/f', O.RDONLY); second = open(); });

    test('sees the files by path', () => { expect(second.slurp('/f')).toBe('persisted'); });
    test('has no handle of the first: a handle belongs to the host that made it', () => { expect(second.read(fd, 1)).toBe(-E.EBADF); });
    test('keeps the inode number of a file', () => { expect(second.info('/f').ino).toBe(h.info('/f').ino); });
    test('keeps the owner of a file', () => {
      h.chown('/f', 0, 1000, 100);
      expect([second.info('/f').uid, second.info('/f').gid]).toEqual([1000, 100]);
    });
    test('keeps nothing the guest can see beside its files', () => {
      expect(second.entries(second.open('/', O.RDONLY | O.DIRECTORY)).map((e) => e.name)).toEqual(['f']);
    });
    test('opens a file again by path and seeks in it', () => {
      const again = second.open('/f', O.RDONLY);
      expect(second.seek(again, 4, 0)).toBe(4);
      expect(second.text(again)).toBe('isted');
    });
  });

  describe('utimens', () => {
    // A host keeps a time to the nanosecond (host.h): the last digits are ones that seconds in a double do not hold.
    const t1 = 1_600_000_000_123_456_789n, t2 = 1_700_000_000_987_654_321n;
    const times = (path: string, flags = 0) => [h.info(path, flags).atime, h.info(path, flags).mtime];
    beforeEach(() => { h.make('/f', 'x'); h.symlink('f', '/l'); });

    test('sets both times to the nanosecond', () => {
      expect(h.utimens('/f', 0, t1, t2)).toBe(0);
      expect(times('/f')).toEqual([t1, t2]);
    });
    test('OMIT keeps the modification time', () => {
      h.utimens('/f', 0, t1, t2);
      expect(h.utimens('/f', 0, t2, OMIT)).toBe(0);
      expect(times('/f')).toEqual([t2, t2]);
    });
    test('OMIT keeps the access time', () => {
      h.utimens('/f', 0, t1, t2);
      expect(h.utimens('/f', 0, OMIT, t1)).toBe(0);
      expect(times('/f')).toEqual([t1, t1]);
    });
    test('a link is followed', () => {
      expect(h.utimens('/l', 0, t2, t2)).toBe(0);
      expect(times('/f')).toEqual([t2, t2]);
    });
    test('with NOFOLLOW the link itself is the file', () => {
      h.utimens('/f', 0, t2, t2);
      expect(h.utimens('/l', NOFOLLOW, t1, t1)).toBe(0);
      expect([h.info('/l', NOFOLLOW).mtime, h.info('/f').mtime]).toEqual([t1, t2]);
    });
    test('a missing name is ENOENT', () => { expect(h.utimens('/missing', 0, t1, t1)).toBe(-E.ENOENT); });
    test('a directory has its times set', () => {
      h.mkdir('/d');
      expect(h.utimens('/d', 0, t1, t2)).toBe(0);
      expect(h.info('/d').mtime).toBe(t2);
    });
    test('the handle of the file reports the same numbers as its path', () => {
      h.utimens('/f', 0, t1, t2);
      const fd = h.open('/f', O.RDONLY);
      expect([h.finfo(fd).atime, h.finfo(fd).mtime]).toEqual([t1, t2]);
    });
    // 1969-12-31 23:59:58.5 and the year 1901: negative numbers, whose seconds round down (stat of the layer splits them so).
    test.each([[-1_500_000_000n, -1n], [-2_177_452_800_000_000_001n, -999_999_999n], [0n, 1n]])('a time of %d and %d is kept', (a, m) => {
      expect(h.utimens('/f', 0, a, m)).toBe(0);
      expect(times('/f')).toEqual([a, m]);
    });
  });

  describe('a time set before the day the file was made', () => {
    const early = 946_684_800_000_000_007n;   // 2000-01-01, before any file of this test was made
    beforeEach(() => {
      h.make('/f', 'x');
      h.chown('/f', 0, 1000, 100);
      h.chmod('/f', 0, 0o4755);
      h.utimens('/f', 0, early, early);
    });

    test('the file keeps its owner and its special bits', () => {
      const s = h.info('/f');
      expect([s.uid, s.gid, s.mode & 0o7777]).toEqual([1000, 100, 0o4755]);
    });
    test('the file has the times that were set', () => { expect([h.info('/f').atime, h.info('/f').mtime]).toEqual([early, early]); });
    test('a change of the owner afterwards leaves the times', () => {
      expect(h.chown('/f', 0, KEEP, 7)).toBe(0);
      expect([h.info('/f').uid, h.info('/f').gid, h.info('/f').mtime]).toEqual([1000, 7, early]);
    });
    test('a write moves the modification time: the number that was set is not reported for ever', () => {
      const fd = h.open('/f', O.WRONLY);
      expect(h.host.write(fd, enc('y'))).toBe(1);
      expect(h.info('/f').mtime).not.toBe(early);
    });
  });

  describe('symlink and readlink', () => {
    beforeEach(() => { h.make('/f', 'data'); h.mkdir('/d'); });

    test('readlink returns the target as given', () => {
      expect(h.symlink('f', '/l')).toBe(0);
      expect(h.readlink('/l')).toBe('f');
    });
    test('the target is not normalized, and need not exist', () => {
      expect(h.symlink('../x/./y//z', '/d/odd')).toBe(0);
      expect(h.readlink('/d/odd')).toBe('../x/./y//z');
    });
    test('an absolute target is kept as given', () => {
      expect(h.symlink('/abs/target', '/abs')).toBe(0);
      expect(h.readlink('/abs')).toBe('/abs/target');
    });
    test('a buffer that is too short takes the first bytes and no terminator', () => {
      h.symlink('/abs/target', '/abs');
      expect(h.readlink('/abs', 4)).toBe('/abs');
    });
    test('the size of a link is the length of its target', () => {
      h.symlink('f', '/l');
      expect(h.info('/l', NOFOLLOW).size).toBe(1);
    });
    test('a link is followed when it is read', () => {
      h.symlink('f', '/l');
      expect(h.slurp('/l')).toBe('data');
    });
    test.each([
      ['a name of a link', 'EEXIST', () => { h.symlink('f', '/l'); return h.symlink('f', '/l'); }],
      ['a name of a file', 'EEXIST', () => h.symlink('f', '/f')],
      ['a name of a directory', 'EEXIST', () => h.symlink('f', '/d')],
      ['a missing directory', 'ENOENT', () => h.symlink('f', '/missing/l')],
      ['a directory that is a file', 'ENOTDIR', () => h.symlink('f', '/f/l')],
    ] as const)('symlink at %s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });
    test('a path through a link to a directory reaches the directory', () => {
      h.symlink('d', '/dl');
      expect(h.info('/dl').mode & S_IFMT).toBe(DIR);
      h.make('/dl/in', 'x');
      expect(h.slurp('/d/in')).toBe('x');
    });
    test.each([['a file', '/f', 'EINVAL'], ['a directory', '/d', 'EINVAL'], ['a missing name', '/missing', 'ENOENT']] as const)('readlink of %s is %s', (_, path, name) => {
      expect(h.readlink(path)).toBe(-E[name]);
    });
    test('a link that leads to itself is ELOOP for stat', () => {
      h.symlink('loop', '/loop');
      expect(h.stat('/loop')).toBe(-E.ELOOP);
    });
    test('a link that leads to itself is ELOOP for open', () => {
      h.symlink('loop', '/loop');
      expect(h.open('/loop', O.RDONLY)).toBe(-E.ELOOP);
    });
  });

  describe('link', () => {
    beforeEach(() => { h.make('/f', 'shared'); h.mkdir('/d'); });

    test('a second name is the same file: the same inode, two links', () => {
      expect(h.link('/f', '/g')).toBe(0);
      expect([h.info('/f').nlink, h.info('/g').nlink]).toEqual([2, 2]);
      expect(h.info('/f').ino).toBe(h.info('/g').ino);
    });
    test('a write through one name shows under the other', () => {
      h.link('/f', '/g');
      h.write(h.open('/g', O.WRONLY | O.APPEND), '!');
      expect(h.slurp('/f')).toBe('shared!');
    });
    test('removing one name leaves the other', () => {
      h.link('/f', '/g');
      expect(h.unlink('/f')).toBe(0);
      expect(h.info('/g').nlink).toBe(1);
      expect(h.slurp('/g')).toBe('shared');
    });
    test.each([
      ['a name that exists', 'EEXIST', () => h.link('/f', '/f')],
      ['a name of a directory', 'EEXIST', () => h.link('/f', '/d')],
      ['a missing source', 'ENOENT', () => h.link('/missing', '/h')],
      ['a missing directory', 'ENOENT', () => h.link('/f', '/missing/h')],
      ['a directory, which has one name', 'EPERM', () => h.link('/d', '/dd')],
      ['a source below a file', 'ENOTDIR', () => h.link('/f/x', '/h')],
      ['a name below a file', 'ENOTDIR', () => h.link('/f', '/f/h')],
    ] as const)('link of %s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });
    test('a second name for a symbolic link names the same inode where supported', () => {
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
    beforeEach(() => { h.make('/f', 'x', 0o644); h.mkdir('/d'); h.symlink('f', '/l'); });

    test('chmod sets the permission bits and keeps the type', () => {
      expect(h.chmod('/f', 0, 0o640)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o640);
    });
    test('a link is followed', () => {
      expect(h.chmod('/l', 0, 0o600)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o600);
      expect(h.info('/l', NOFOLLOW).mode).toBe(LNK | 0o777);
    });
    test('a link itself keeps 0777: EPERM with NOFOLLOW', () => { expect(h.chmod('/l', NOFOLLOW, 0o600)).toBe(-E.EPERM); });
    test('a directory has its bits set', () => {
      expect(h.chmod('/d', 0, 0o711)).toBe(0);
      expect(h.info('/d').mode).toBe(DIR | 0o711);
    });
    test.each([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('chmod of %s is %s', (_, path, name) => {
      expect(h.chmod(path, 0, 0o600)).toBe(-E[name]);
    });
    test('fchmod sets the bits through a descriptor', () => {
      expect(h.host.fchmod(h.open('/f', O.RDONLY), 0o755)).toBe(0);
      expect(h.info('/f').mode).toBe(REG | 0o755);
    });
    test('fchmod of a descriptor the host does not have is EBADF', () => { expect(h.host.fchmod(999, 0o755)).toBe(-E.EBADF); });
    test('an unlinked file keeps its mode, and a handle reaches it', () => {
      const fd = h.open('/f', O.RDONLY);
      h.unlink('/f');
      expect(h.host.fchmod(fd, 0o644)).toBe(0);
      expect(h.finfo(fd).mode).toBe(REG | 0o644);
    });
    test('a standard stream has no mode to change', () => { expect(h.host.fchmod(1, 0o644)).toBe(-E.EPERM); });
  });

  // The layer gives what a process creates the owner of the process and, in a directory with the set-group-id bit, the group of that directory and the bit
  // for a new directory (the kernel's rule): it does so with chown and chmod right after the creation, so a host has to keep the bits chmod gives, and
  // an owner through the handle that created a file, and by path for a directory and for a link that is not followed.
  describe('the special bits and the owner of a created entry', () => {
    beforeEach(() => { h.mkdir('/sg'); h.make('/f', 'x', 0o755); });

    test('chmod keeps the set-group-id bit of a directory', () => {
      h.chmod('/sg', 0, 0o2775);
      expect(h.info('/sg').mode).toBe(DIR | 0o2775);
    });
    test('a chown leaves the bits', () => {
      h.chmod('/sg', 0, 0o2775);
      expect(h.chown('/sg', 0, 0, 77)).toBe(0);
      expect([h.info('/sg').mode, h.info('/sg').gid]).toEqual([DIR | 0o2775, 77]);
    });
    test('chmod keeps the set-user-id bit of a file', () => {
      h.chmod('/f', 0, 0o4755);
      expect(h.info('/f').mode).toBe(REG | 0o4755);
    });
    test('the sticky bit replaces the set-user-id bit', () => {
      h.chmod('/f', 0, 0o4755);
      h.chmod('/f', 0, 0o1755);
      expect(h.info('/f').mode).toBe(REG | 0o1755);
    });
    test('a chmod without bits takes them away', () => {
      h.chmod('/f', 0, 0o4755);
      h.chmod('/f', 0, 0o755);
      expect(h.info('/f').mode).toBe(REG | 0o755);
    });
    test('fchmod of a directory gives it the bits', () => {
      const dir = h.open('/sg', O.RDONLY | O.DIRECTORY);
      expect(h.host.fchmod(dir, 0o3777)).toBe(0);
      expect(h.finfo(dir).mode).toBe(DIR | 0o3777);
    });
    test('a file created is chowned through the handle that created it', () => {
      const made = h.open('/sg/new', O.WRONLY | O.CREAT | O.EXCL, 0o644);
      expect(h.host.fchown(made, 1000, 77)).toBe(0);
      expect([h.finfo(made).uid, h.finfo(made).gid, h.info('/sg/new').uid]).toEqual([1000, 77, 1000]);
    });
    test('a directory created is chowned and given its bits by path', () => {
      h.mkdir('/sg/dir', 0o755);
      expect(h.chown('/sg/dir', NOFOLLOW, 1000, 77)).toBe(0);
      expect(h.chmod('/sg/dir', 0, 0o2755)).toBe(0);
      const s = h.info('/sg/dir');
      expect([s.mode, s.uid, s.gid]).toEqual([DIR | 0o2755, 1000, 77]);
    });
    test('a link created is chowned itself, not its target', () => {
      h.make('/sg/new', 'x');
      h.symlink('new', '/sg/link');
      expect(h.chown('/sg/link', NOFOLLOW, 1000, 77)).toBe(0);
      expect([h.info('/sg/link', NOFOLLOW).uid, h.info('/sg/link', NOFOLLOW).gid, h.info('/sg/new').uid]).toEqual([1000, 77, 0]);
    });
  });

  describe('chown and fchown', () => {
    const owner = (path: string, flags = 0) => [h.info(path, flags).uid, h.info(path, flags).gid];
    beforeEach(() => { h.make('/f', 'x'); h.symlink('f', '/l'); });

    test('chown sets the owner and the group', () => {
      expect(h.chown('/f', 0, 1000, 100)).toBe(0);
      expect(owner('/f')).toEqual([1000, 100]);
    });
    test.each([
      ['the owner', [KEEP, 7], [1000, 7]],
      ['the group', [5, KEEP], [5, 100]],
      ['both', [KEEP, KEEP], [1000, 100]],
    ] as const)('KEEP leaves %s as it is', (_, ids, expected) => {
      h.chown('/f', 0, 1000, 100);
      expect(h.chown('/f', 0, ids[0], ids[1])).toBe(0);
      expect(owner('/f')).toEqual(expected);
    });
    test('a link is followed', () => {
      expect(h.chown('/l', 0, 11, 12)).toBe(0);
      expect([h.info('/f').uid, h.info('/l', NOFOLLOW).uid]).toEqual([11, 0]);
    });
    test('with NOFOLLOW the link itself is chowned', () => {
      expect(h.chown('/l', NOFOLLOW, 21, 22)).toBe(0);
      expect([...owner('/l', NOFOLLOW), h.info('/f').uid]).toEqual([21, 22, 0]);
    });
    test.each([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('chown of %s is %s', (_, path, name) => {
      expect(h.chown(path, 0, 0, 0)).toBe(-E[name]);
    });
    test('fchown sets the owner through a descriptor', () => {
      const fd = h.open('/f', O.RDONLY);
      expect(h.host.fchown(fd, 3, 4)).toBe(0);
      expect([h.finfo(fd).uid, h.finfo(fd).gid]).toEqual([3, 4]);
    });
    test('fchown of a descriptor the host does not have is EBADF', () => { expect(h.host.fchown(999, 0, 0)).toBe(-E.EBADF); });
    test('a handle reaches an unlinked file', () => {
      const fd = h.open('/f', O.RDONLY);
      h.unlink('/f');
      expect(h.host.fchown(fd, 8, 9)).toBe(0);
      expect([h.finfo(fd).uid, h.finfo(fd).gid]).toEqual([8, 9]);
    });
    test('a standard stream has no owner to change', () => { expect(h.host.fchown(1, 0, 0)).toBe(-E.EPERM); });
    test('an id is 32 bits', () => {
      h.chown('/f', 0, 4294967294, 0);
      expect(h.info('/f').uid).toBe(4294967294);
    });
  });

  describe('ftruncate', () => {
    let fd: number;
    beforeEach(() => { h.make('/f', '0123456789'); fd = h.open('/f', RW); });

    test('a negative size is EINVAL and preserves the contents', () => {
      expect(h.ftruncate(fd, -1)).toBe(-E.EINVAL);
      expect(h.finfo(fd).size).toBe(10);
      expect(h.text(fd)).toBe('0123456789');
    });
    test('a smaller size cuts the file, and the position stays, past the end', () => {
      h.seek(fd, 8, 0);
      expect(h.ftruncate(fd, 4)).toBe(0);
      expect(h.info('/f').size).toBe(4);
      expect(h.seek(fd, 0, 1)).toBe(8);
      expect(h.read(fd, 4)).toHaveLength(0);
    });
    test('a larger size adds zeros, not the bytes that were cut', () => {
      h.ftruncate(fd, 4);
      expect(h.ftruncate(fd, 12)).toBe(0);
      expect(h.bytes(fd, 12)).toEqual([...enc('0123'), ...new Array(8).fill(0)]);
    });
    test('size 0 empties the file, and a write after it makes it 2 bytes', () => {
      expect(h.ftruncate(fd, 0)).toBe(0);
      expect(h.finfo(fd).size).toBe(0);
      h.seek(fd, 0, 0);
      expect(h.write(fd, 'ab')).toBe(2);
      expect(h.finfo(fd).size).toBe(2);
    });
    test('a file opened to append is truncated', () => {
      const ap = h.open('/f', O.WRONLY | O.APPEND);
      expect(h.ftruncate(ap, 1)).toBe(0);
      expect(h.info('/f').size).toBe(1);
    });
    test.each([
      ['a file not opened for writing', () => h.ftruncate(h.open('/f', O.RDONLY), 0)],
      ['a directory', () => h.ftruncate(h.open('/', O.RDONLY | O.DIRECTORY), 0)],
      ['a standard stream', () => h.ftruncate(1, 0)],
    ])('ftruncate of %s is EINVAL', (_, call) => { expect(call()).toBe(-E.EINVAL); });
    test('ftruncate of a descriptor the host does not have is EBADF', () => { expect(h.ftruncate(999, 0)).toBe(-E.EBADF); });
    test('a size the host cannot hold is EFBIG', () => { expect(h.ftruncate(fd, 2n ** 62n)).toBe(-E.EFBIG); });
  });

  describe('statfs', () => {
    beforeEach(() => { h.make('/f', 'x'); h.symlink('f', '/l'); });

    test.each(['/', '/f', '/l'])('of %s has a magic number, a power of two block size and counts that add up', (path) => {
      const s = h.statfs(path);
      expect(s).toBeTypeOf('object');
      const { type, bsize, blocks, bfree, bavail, files, ffree, namelen, frsize } = s as Exclude<typeof s, number>;
      expect(type > 0n && bsize > 0n && (bsize & (bsize - 1n)) === 0n).toBe(true);
      expect(bfree <= blocks && bavail <= bfree && ffree <= files).toBe(true);
      expect(namelen).toBeGreaterThanOrEqual(255);
      expect(frsize).toBeGreaterThan(0);
    });
    test.each([['a missing name', '/missing', 'ENOENT'], ['a name below a file', '/f/x', 'ENOTDIR']] as const)('of %s is %s', (_, path, name) => {
      expect(h.statfs(path)).toBe(-E[name]);
    });
    test('of a link that leads to itself is ELOOP', () => {
      h.symlink('loop', '/loop');
      expect(h.statfs('/loop')).toBe(-E.ELOOP);
    });
  });

  describe('the character devices', () => {
    const RDEV: Record<string, bigint> = { null: 0x103n, zero: 0x105n, full: 0x107n, random: 0x108n, urandom: 0x109n, tty: 0x500n };
    const open5 = () => ({ n: h.open('/dev/null', RW), z: h.open('/dev/zero', RW), f: h.open('/dev/full', RW), u: h.open('/dev/urandom', O.RDONLY), r: h.open('/dev/random', O.RDONLY) });

    test.each(Object.entries(RDEV))('/dev/%s is a character device of rdev %d, mode 0666, size 0 and one link', (name, number) => {
      const s = h.info(`/dev/${name}`);
      expect([s.mode, s.rdev, s.size, s.nlink]).toEqual([CHR | 0o666, number, 0, 1]);
    });
    test('/dev is a directory that lists the devices', () => {
      expect(h.info('/dev').mode & S_IFMT).toBe(DIR);
      const listed = h.entries(h.open('/dev', O.RDONLY | O.DIRECTORY));
      expect(listed.map((e) => e.name).sort()).toEqual(Object.keys(RDEV).sort());
      expect(listed.every((e) => e.type === CHR >> 12)).toBe(true);
    });
    test('a name below a device is ENOTDIR', () => { expect(h.stat('/dev/null/x')).toBe(-E.ENOTDIR); });
    test('/dev/null reads 0 bytes and takes every write', () => {
      const { n } = open5();
      expect(h.read(n, 10)).toHaveLength(0);
      expect(h.write(n, 'anything')).toBe(8);
    });
    test('/dev/zero reads zeros and takes every write', () => {
      const { z } = open5();
      expect(h.bytes(z, 5)).toEqual([0, 0, 0, 0, 0]);
      expect(h.write(z, 'anything')).toBe(8);
    });
    test('/dev/full reads zeros and a write is ENOSPC', () => {
      const { f } = open5();
      expect(h.bytes(f, 5)).toEqual([0, 0, 0, 0, 0]);
      expect(h.write(f, 'x')).toBe(-E.ENOSPC);
    });
    test('a device opened to read does not write', () => { expect(h.write(open5().u, 'x')).toBe(-E.EBADF); });
    test('/dev/urandom fills a large read', () => {
      const bytes = h.bytes(open5().u, 100000);
      expect(bytes).toHaveLength(100000);
      expect(bytes.slice(99000).some((b) => b !== 0)).toBe(true);
    });
    test('/dev/random differs between reads', () => {
      const { r } = open5();
      expect(h.bytes(r, 32)).not.toEqual(h.bytes(r, 32));
    });
    describe.each(['n', 'z', 'f', 'u', 'r'] as const)('the device %s', (dev) => {
      test.each([[100, 0], [0, 1], [-1, 2]])('a seek of %d from whence %d answers 0', (offset, whence) => {
        expect(h.seek(open5()[dev], offset, whence)).toBe(0);
      });
      test('fstat is a character device', () => { expect(h.finfo(open5()[dev]).mode & S_IFMT).toBe(CHR); });
      test('readdir is ENOTDIR', () => { expect(h.host.readdir(open5()[dev], new Uint8Array(100))).toBe(-E.ENOTDIR); });
    });
    test.each([
      ['/dev/tty to open', 'ENXIO', () => h.open('/dev/tty', RW)],
      ['/dev/null with DIRECTORY', 'ENOTDIR', () => h.open('/dev/null', O.RDONLY | O.DIRECTORY)],
      ['/dev/null with CREAT and EXCL', 'EEXIST', () => h.open('/dev/null', O.WRONLY | O.CREAT | O.EXCL)],
      ['a name below /dev/null', 'ENOTDIR', () => h.open('/dev/null/x', O.RDONLY)],
      ['unlink of /dev/null', 'EPERM', () => h.unlink('/dev/null')],
      ['rename of /dev/null', 'EPERM', () => h.rename('/dev/null', '/x')],
      ['ftruncate of /dev/null', 'EINVAL', () => h.ftruncate(open5().n, 0)],
      ['mkdir of /dev/null', 'EEXIST', () => h.mkdir('/dev/null')],
    ] as const)('%s is %s', (_, name, call) => { expect(call()).toBe(-E[name]); });
    test('/dev/null opens with TRUNC', () => { expect(h.open('/dev/null', O.WRONLY | O.TRUNC)).toBeGreaterThanOrEqual(3); });
  });

  // The overlay applies to the path the links lead to, not to the text the guest wrote.
  describe('a device reached through a link', () => {
    beforeEach(() => { h.symlink('/dev/null', '/null'); h.symlink('/dev', '/d'); h.mkdir('/sub'); h.symlink('../dev/zero', '/sub/z'); });

    test.each([['/null', 0x103n], ['/d/zero', 0x105n], ['/sub/z', 0x105n], ['/dev/../dev/zero', 0x105n]])('%s is the device of rdev %d', (path, rdev) => {
      expect(h.info(path).rdev).toBe(rdev);
    });
    test('a link to a device has the mode of the device', () => { expect(h.info('/null').mode).toBe(CHR | 0o666); });
    test('a link to a device is a link until it is followed', () => {
      expect(h.info('/null', NOFOLLOW).mode & S_IFMT).toBe(LNK);
      expect(h.readlink('/null')).toBe('/dev/null');
    });
    test('a link to /dev is a directory', () => { expect(h.info('/d').mode & S_IFMT).toBe(DIR); });
    test.each([['/d/null/x', 'ENOTDIR'], ['/d/missing', 'ENOENT']] as const)('stat of %s is %s', (path, name) => { expect(h.stat(path)).toBe(-E[name]); });
    test('a write to the device and a read from another through links work', () => {
      const n = h.open('/null', RW), z = h.open('/sub/z', O.RDONLY);
      expect(h.write(n, 'gone')).toBe(4);
      expect(h.bytes(z, 3)).toEqual([0, 0, 0]);
      expect(h.finfo(n).mode & S_IFMT).toBe(CHR);
    });
    test.each([
      ['DIRECTORY', 'ENOTDIR', O.RDONLY | O.DIRECTORY],
      ['CREAT and EXCL', 'EEXIST', RW | O.CREAT | O.EXCL],
      ['NOFOLLOW', 'ELOOP', O.RDONLY | O.NOFOLLOW],
    ] as const)('open of the link with %s is %s', (_, name, flags) => { expect(h.open('/null', flags)).toBe(-E[name]); });
    test('a link to /dev lists the devices', () => {
      expect(h.entries(h.open('/d', O.RDONLY | O.DIRECTORY)).map((e) => e.name).sort()).toEqual(['full', 'null', 'random', 'tty', 'urandom', 'zero']);
    });
    test('the device is not the host\'s to change: chmod is EPERM', () => { expect(h.chmod('/null', 0, 0o600)).toBe(-E.EPERM); });
    test('unlink removes the link, not the device', () => {
      expect(h.unlink('/null')).toBe(0);
      expect(h.stat('/null')).toBe(-E.ENOENT);
      expect(h.info('/dev/null').rdev).toBe(0x103n);
    });
  });

  describe('the functions of a kind of network that come together', () => {
    const count = (...names: (keyof Host)[]) => names.filter((n) => typeof h.host[n] === 'function').length;
    test('a host has connect, connectStatus and shutdown, or none', () => { expect([0, 3]).toContain(count('connect', 'connectStatus', 'shutdown')); });
    test('a host has openDatagram, sendto and recvfrom, or none', () => { expect([0, 3]).toContain(count('openDatagram', 'sendto', 'recvfrom')); });
  });

  describe('network streams', () => {
    // 192.0.2.1 is of a network reserved for documentation (RFC 5737): no host serves it unless its embedder says so.
    const name = Uint8Array.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1, 0, 9]);
    beforeEach((ctx) => { if (typeof h.host.connect !== 'function') ctx.skip('the host serves no streams'); });

    test('a kind of destination the host does not know is ENETUNREACH', () => { expect(h.host.connect!(99, name)).toBe(-E.ENETUNREACH); });
    test('a destination the host does not serve is ENETUNREACH', () => { expect(h.host.connect!(1, name)).toBe(-E.ENETUNREACH); });
    test('connectStatus and shutdown of a descriptor the host does not have are errors', () => {
      expect(h.host.connectStatus!(99)).toBeLessThan(0);
      expect(h.host.shutdown!(99, 2)).toBeLessThan(0);
    });
    // The default of a host is to serve nothing outside the run (host.h, ARMU_HOST_STREAM_UNIX): a path nobody registered is a path with no file.
    test.each(['/armuser-conformance/missing.sock', '/var/run/docker.sock', '/dev/log'])('a path of the local kind that nobody serves, %s, is ENOENT', (path) => {
      expect(h.host.connect!(2, enc(path))).toBe(-E.ENOENT);
    });
  });

  describe('datagrams', () => {
    const name = Uint8Array.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1, 0, 9]);
    let from: Uint8Array, bytes: Uint8Array, fd: number;
    beforeEach((ctx) => {
      if (typeof h.host.openDatagram !== 'function') ctx.skip('the host serves no datagrams');
      from = new Uint8Array(18); bytes = new Uint8Array(16);
      fd = h.host.openDatagram!(1);
    });

    test('a kind of endpoint the host does not know is ENETUNREACH', () => { expect(h.host.openDatagram!(99)).toBe(-E.ENETUNREACH); });
    test('an endpoint is a descriptor', () => { expect(fd).toBeGreaterThanOrEqual(3); });
    test('nothing has arrived at a new endpoint, and it is not ready for a receive', () => {
      expect(h.host.recvfrom!(fd, from, bytes)).toBe(-E.EAGAIN);
      expect(h.host.poll!(fd, 1 | 4) & 1).toBe(0);
    });
    test('a datagram to a destination the host does not serve is ENETUNREACH', () => { expect(h.host.sendto!(fd, name, Uint8Array.from([1, 2, 3]))).toBe(-E.ENETUNREACH); });
    test('a name of another length is ENETUNREACH', () => { expect(h.host.sendto!(fd, name.subarray(0, 6), Uint8Array.from([1]))).toBe(-E.ENETUNREACH); });
    test('sendto and recvfrom on a descriptor the host does not have are errors', () => {
      expect(h.host.sendto!(99, name, bytes)).toBeLessThan(0);
      expect(h.host.recvfrom!(99, from, bytes)).toBeLessThan(0);
    });
    test('a closed endpoint is no descriptor', () => {
      expect(h.host.close(fd)).toBe(0);
      expect(h.host.recvfrom!(fd, from, bytes)).toBeLessThan(0);
    });
  });

  describe('clocks', () => {
    test('realtime is a bigint of nanoseconds since 1970-01-01 UTC', () => {
      expect(h.host.clock(0)).toBeTypeOf('bigint');
      expect(h.host.clock(0) > 1_600_000_000n * 1_000_000_000n).toBe(true);
    });
    test('monotonic is a non-negative bigint that never goes back', () => {
      const mono = h.host.clock(1);
      expect(mono).toBeTypeOf('bigint');
      expect(mono >= 0n).toBe(true);
      expect(h.host.clock(1) >= mono).toBe(true);
    });
    test('realtime does not go back by more than a second', () => {
      const real = h.host.clock(0);
      expect(h.host.clock(0) >= real - 1_000_000_000n).toBe(true);
    });
    test('a clock the host does not have is an error', () => { expect(h.host.clock(7) < 0n).toBe(true); });
  });

  describe('sleep', () => {
    beforeEach((ctx) => { if (typeof h.host.sleep !== 'function') ctx.skip('the host does not sleep'); });

    // Both hosts of the package wait and answer 0 (host.h also lets a host answer EAGAIN to hand the wait to the embedder).
    test('a sleep answers 0 and moves the monotonic clock at least as far as the sleep', () => {
      const before = h.host.clock(1);
      expect(h.host.sleep!(200_000n)).toBe(0);
      expect(h.host.clock(1) - before >= 200_000n).toBe(true);
    });
  });

  describe('random', () => {
    test('random fills the buffer with bytes that differ between calls', () => {
      const a = new Uint8Array(256), b = new Uint8Array(256);
      expect(h.host.random(a)).toBe(0);
      expect(h.host.random(b)).toBe(0);
      expect([...a]).not.toEqual([...b]);
      expect(a.some((x) => x !== 0)).toBe(true);
    });
    test('an empty buffer is filled with nothing', () => { expect(h.host.random(new Uint8Array(0))).toBe(0); });
    test('a buffer larger than 64 KiB is filled whole', () => {
      const big = new Uint8Array(200000);
      expect(h.host.random(big)).toBe(0);
      expect(big.subarray(150000).some((x) => x !== 0)).toBe(true);
    });
  });
}

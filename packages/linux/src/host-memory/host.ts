// A host for the Linux layer that keeps its files in memory and uses nothing of Node: no file system, no process, no timer. It runs in a browser, in a
// worker or in any runtime with WebAssembly, TextDecoder and crypto.getRandomValues. include/armuser/host.h holds the contract of each function.
// Devices are served as the Node host does (../devices.ts): the same ones, the same answers.
// Time is virtual, so a run is reproducible: the monotonic clock ticks 1 microsecond at each reading, and sleep moves it forward at once.
// Standard input is bytes given at the start, or a ReadableStream the embedder fills while the guest runs: the guest then waits for it.
import { streamChoices } from '../stdio.js';
import * as dev from '../devices.js';
import { ArmuserError, HostError } from '../error.js';
import type { DriveHooks, Host } from '../host.js';
import type { Connection } from '../armuser.js';

export type FileKind = 'file' | 'dir' | 'link';

export interface MemoryHostOptions {
  /** Where the files live. Default: an empty one. */
  fs?: MemoryFs;
  /**
   * Bytes the guest reads to their end, or a ReadableStream the embedder fills while the guest runs: a read of a stream with nothing to read makes the
   * guest wait (the step returns a wait outcome when nothing else can run, and `drive` waits for the next chunk or the end). The host takes a reader lock,
   * never cancels the stream, and releases the lock when the guest has closed fd 0. What a stream holds is not in a snapshot. Default: empty.
   */
  stdin?: Uint8Array | ReadableStream<Uint8Array>;
  /**
   * false: the host does not wait for a deadline of the guest inside a step; the step returns a wait outcome and `wait` moves the clock when it is
   * called. Default true: a sleep of the guest moves the virtual clock at once, unless the guest has written to a connection (Session.connect) more than
   * the embedder has read: the clock then waits for a read, for up to one second of real time without one, so that a guest that waits for room in a
   * full socket is not timed out by a reader that is late.
   */
  sleep?: boolean;
  /** Receives each chunk, valid during the call. Default: discard. */
  stdout?: (chunk: Uint8Array) => void;
  stderr?: (chunk: Uint8Array) => void;
  /**
   * The realtime clock, in nanoseconds since 1970. A number is the start: the clock moves from it only by what the guest does (each reading ticks it, a sleep moves it),
   * so a run is reproducible and the clock of a long-lived host is stale. A function is the clock itself, called at each reading, for a host that serves guests which
   * should see the time of the runtime (`() => BigInt(Date.now()) * 1000000n`): what the guest reads is what it returns plus the time the guest has slept
   * and ticked (a sleep is not waited for). The monotonic clock stays virtual. Default: 2025-01-01 UTC as a start.
   */
  realtimeNs?: bigint | (() => bigint);
  /** Fills the bytes with random values. Default: crypto.getRandomValues. */
  random?: (bytes: Uint8Array) => void;
  /**
   * Answers the datagrams the guest sends outside the run, for an embedder without datagrams of its own (a resolver's query is a DNS message,
   * the body DNS over HTTPS takes and returns). `address` is the 16 bytes of the destination (IPv4 as ::ffff:a.b.c.d). The result is the bytes
   * of the answer, null for none, undefined for a destination that is not served (ENETUNREACH), or a promise of one of the first two.
   * The virtual clock stands still while a promise is pending, so the promise must settle: one that never does hangs the run, because the
   * guest's timeouts never fire. The embedder bounds its request (for a fetch, AbortSignal.timeout); a rejection is a lost datagram, which
   * the guest's resolver asks for again.
   * Default: none, and every datagram outside the run fails with ENETUNREACH.
   */
  udp?: (datagram: { address: Uint8Array; port: number; bytes: Uint8Array }) => Uint8Array | null | undefined | Promise<Uint8Array | null>;
  /**
   * Fetches the contents of a file that was added with `later`, when a guest needs them: resolves to the bytes of the file, whole, as one array or
   * as the chunks of an async iterable (a stream of a response), which the host writes into the file as they come, so that no second copy is
   * held. The host calls it from its `DriveHooks.supplyFile` (what `drive` awaits after a fetch outcome), once per file at a time. Bytes that are not
   * the declared size, and a rejection, make that access answer EIO, as a disk that failed would; the next access to the file fetches again (a failure that comes from a bad network
   * heals, and one that does not answers EIO each time).
   * An array it resolves to is kept as it is until the first write to the file (as for `add`: a guest's writes never reach it).
   * The virtual clock stands still meanwhile. Default: none, and a guest that needs such a file stops the run by name.
   */
  fetchFile?: (path: string, signal: AbortSignal) => Promise<Uint8Array | AsyncIterable<Uint8Array>>;
  /**
   * The most bytes of fetched contents the host holds: above it, a file that was fetched, that no guest changed, and that no call in
   * progress asked for goes back to "later" (the least recently read first) and is fetched again when it is needed again. A file a guest
   * wrote to holds its contents for good, as any file of this host. One file larger than the bound is held alone while it is needed.
   * Default: no bound.
   */
  fetchedFilesBytes?: number;
  /**
   * The paths the guest may connect to as local (AF_UNIX) sockets that the embedder answers, for services that are not network sockets (the key-value,
   * database and logging bindings of a worker platform): from an absolute path of the guest, with no file at it in the guest's file system, to a function that makes the embedder's end of one
   * connection (a `Connection`: `{ readable, writable }`). The host writes a copy of each write of the guest to the writable, closes it when the guest ends
   * its writing or closes, gives the guest what the readable yields, and cancels the readable when the guest closes; the Connection is the host's from the
   * moment the function returns it. A stream that fails is a connection that was reset. The virtual clock stands still while a write of the guest is in
   * the embedder's sink (not yet settled), so an answer the sink enqueues before it settles arrives with no time passed; an answer made later arrives, by the
   * clock's account, after the deadline the guest was waiting with. A sink that never settles hangs the run: the embedder bounds its work. The guest sees the peer as no process of its run (SO_PEERCRED: process id 0, user and group 65534).
   * Default: none, and every such connect fails as it does on a kernel without a socket there (ENOENT).
   */
  unixSockets?: Record<string, (path: string) => Connection>;
}

// A node of the files. entries, data, size and target are set for the kind of the node that has them (a directory, a file, a file, a link) and read
// undefined on the others; the fields after them are those of a file whose contents arrive later.
interface FsNode {
  kind: FileKind | 'fifo';
  mode: number;
  ino: bigint;
  atime: bigint;
  mtime: bigint;
  ctime: bigint;
  uid: number;
  gid: number;
  nlink: number;
  entries: Entries;
  data: Uint8Array;
  size: number;
  target: Uint8Array;
  shared?: boolean;
  later?: boolean;
  failed?: boolean;
  failure?: unknown;
  source?: string;
  fetching?: Fetch | null;
  round?: number | string;
  /** Never set: a lookup answers a node or a claim, and this tells them apart. */
  claimed?: undefined;
}
// One fetch of a file's contents, shared by every call that waits for it.
interface Fetch {
  controller: AbortController;
  waiters: number;
  done: boolean;
  step: number | string;
  promise?: Promise<void>;
}
// The files fetched and kept, least recently read first.
interface Lazy { fetched: Set<FsNode>; bytes: number }
// What a walk answers: the node (or the place a new one goes), or what the overlay of devices holds.
type Walked =
  | { claimed: dev.Reach; parent?: undefined; name?: undefined; node?: undefined }
  | { claimed?: undefined; parent: FsNode | null; name: string; node: FsNode | undefined };
// The guest's side of a ReadableStream: standard input, or the readable of a connection.
interface Input {
  reader: ReadableStreamDefaultReader<Uint8Array>;
  inbox: Uint8Array[];
  held: number;
  asked: boolean;
  ended: boolean;
  released: boolean;
  dropping: boolean;
  error: number;
  failure: number;
  eager: boolean;
}
// A connection of unixSockets.
interface Local extends Input {
  writer: WritableStreamDefaultWriter<Uint8Array>;
  pending: number;
  inflight: number;
  writeShut: boolean;
  closed: boolean;
}
// A datagram that arrived at an endpoint.
interface Datagram { from: Uint8Array; bytes: Uint8Array }
// What a host fd holds: the fields of the kind of handle it is (standard input, a sink, a file or directory, a device, the directory /dev, a connection, an endpoint of
// datagrams); the others read undefined.
interface Handle extends Partial<Input> {
  bytes?: Uint8Array;
  sink?: (chunk: Uint8Array) => number;
  pollSink?: (events: number) => number;
  pos?: number;
  node?: FsNode;
  flags?: number;
  index?: number;
  list?: [string, Uint8Array][] | null;
  device?: dev.DeviceName;
  vdir?: true;
  local?: Local;
  arrived?: Datagram[];
  waiting?: number;
}
type ErrnoName = keyof typeof ERRNO;

const ERRNO = { EPIPE: 32, ECONNRESET: 104, EAGAIN: 11, ENETUNREACH: 101, EFBIG: 27, EPERM: 1, ENOENT: 2, EBADF: 9, EACCES: 13, EEXIST: 17, ENOTDIR: 20, EISDIR: 21, EINVAL: 22, ESPIPE: 29, EROFS: 30, ELOOP: 40, ENOTEMPTY: 39, EBUSY: 16, EXDEV: 18, EIO: 5, ECONNREFUSED: 111 };
const O_RDONLY = 0, O_WRONLY = 1, O_ACCMODE = 3, O_CREAT = 0o100, O_EXCL = 0o200, O_TRUNC = 0o1000, O_APPEND = 0o2000, O_DIRECTORY = 0o40000, O_NOFOLLOW = 0o100000;
const AT_SYMLINK_NOFOLLOW = 0x100, AT_REMOVEDIR = 0x200, ID_KEEP = 0xffffffff;
const SHUT_RD = 0, SHUT_WR = 1, SHUT_RDWR = 2, SHUT_RESET = 3;
const TIME_OMIT = -(1n << 63n);
const S_IFREG = 0o100000, S_IFDIR = 0o040000, S_IFLNK = 0o120000, S_IFIFO = 0o010000;
// The limit on guest writes and truncations, and on sizes declared with later. An embedder can supply a larger array directly.
const MAX_SIZE = 1n << 30n;
const FS_BLOCK = 4096, FS_BLOCKS = 1n << 20n, FS_FILES = 1n << 20n;   // the size of the file system statfs reports: 4 GiB, a million files
// ARMU_HOST_FETCH_FIRST (host.h, "Fetch first"): what read, write and ftruncate answer for a file whose contents are not at hand.
const FETCH_FIRST = -65536;
const TICK = 1000n;   // nanoseconds the monotonic clock advances at each reading

// A failure the host cannot report to the guest as an errno: run() of the loader ends the run with a stop that carries the message.
export { HostError };

class Failure {
  errno: number;
  constructor(errno: number) { this.errno = errno; }
}
// A file keeps the array the embedder gave it (add, fill, fetchFile) until the first write or growth, which copies it: the guest's writes are the guest's own.
const own = (n: FsNode): void => { if (n.shared) { n.data = new Uint8Array(n.data); n.shared = false; } };
const fail: (name: ErrnoName) => never = (name) => { throw new Failure(ERRNO[name]); };
// A file whose fetch failed answers EIO to the access that waited for it and is fetched again by the next one: a failure of the network must not break the file
// for as long as the guest lives.
const failedOnce = (n: FsNode): void => { if (n.failed) { n.failed = false; n.failure = undefined; fail('EIO'); } };

// What a file holds before anything is written: one array for all of them, because a write that needs room makes a larger one and never writes into this.
const EMPTY = new Uint8Array(0);

// The entries of a directory by name. It keeps the number of subdirectories, which the link count of the directory is, so that a stat costs the same
// in a directory of any size.
class Entries extends Map<string, FsNode> {
  subdirs = 0;
  set(name: string, node: FsNode): this {
    if (super.get(name)?.kind === 'dir') this.subdirs--;
    if (node.kind === 'dir') this.subdirs++;
    return super.set(name, node);
  }
  delete(name: string): boolean {
    if (super.get(name)?.kind === 'dir') this.subdirs--;
    return super.delete(name);
  }
}

function malformedFs(): never {
  throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the memory file system snapshot is malformed');
}
const MAX_INO = (1n << 64n) - 1n;
function fsInteger(text: unknown): bigint {
  if (typeof text !== 'string' || !/^-?\d+$/.test(text)) malformedFs();
  return BigInt(text);
}
function uint(value: unknown, max: number): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 && value <= max;
}

/** The files a host serves: directories, regular files and symbolic links, reached by absolute paths. Several hosts may share one. */
export class MemoryFs {
  /** @internal */ nextIno: bigint;
  /** @internal */ lazy: Lazy;
  /** @internal */ taken: Set<bigint>;
  /** @internal */ nowNs: bigint;
  /** @internal */ root: FsNode;
  /** `nowNs` is the time of the root directory and of every file `add` makes, in nanoseconds since 1970. Default 0. */
  constructor(nowNs: bigint = 0n) {
    this.nextIno = 1n;
    // The files whose contents arrived later and that no guest has changed (the ones that may go back to "later", least recently read first), and what they hold.
    this.lazy = { fetched: new Set<FsNode>(), bytes: 0 };
    this.taken = new Set<bigint>();   // the inode numbers given: add() may choose one, and none is given twice
    this.nowNs = nowNs;
    this.root = this.node('dir', 0o755, nowNs);
  }
  /**
   * Saves the directory tree, inode numbers, links, owners, modes and times as a string for MemoryFs.restore. Take it between guest steps.
   * For each regular file whose contents need storing, storeFile receives a copy and returns the key the new host's fetchFile will be given.
   * Files still waiting for their contents and clean files in the fetch cache keep their original fetch keys. Keep the data for those keys too.
   * Pair a guest snapshot with the same file system or its snapshot from the same point in time. Independently created file systems and
   * changes made separately to two restored copies have independent inode histories. The restored guest reopens regular files and directories
   * on first use. Regular files retain their saved position. Leave the file system alone until this call returns.
   * If the saved path no longer names the same file after a rename, unlink or replacement, that use stops the run.
   */
  snapshot(storeFile: (bytes: Uint8Array) => string): string {
    const rows: unknown[][] = [], seen = new Set<bigint>();
    const pending: [number, string, FsNode][] = [[-1, '', this.root]];
    for (let i = 0; i < pending.length; i++) {
      const [parent, name, n] = pending[i];
      const row: unknown[] = [parent, name, String(n.ino)];
      rows.push(row);
      if (seen.has(n.ino)) continue;
      seen.add(n.ino);
      row.push(n.kind, n.mode, n.uid, n.gid, String(n.atime), String(n.mtime), String(n.ctime));
      if (n.kind === 'dir') {
        for (const [child, entry] of n.entries) pending.push([i, child, entry]);
      } else if (n.kind === 'link') {
        row.push(Array.from(n.target));
      } else {
        const key = n.later || this.lazy.fetched.has(n) ? n.source : storeFile(Uint8Array.from(n.data.subarray(0, n.size)));
        if (typeof key !== 'string') throw new TypeError('the key for the contents of a saved file must be a string');
        row.push(n.size, key);
      }
    }
    // A file deleted before the snapshot may still be named by an open descriptor. Its number must never be given to another file.
    const retired = [...this.taken].filter(ino => !seen.has(ino)).map(String);
    return JSON.stringify({ version: 1, time: String(this.nowNs), next: String(this.nextIno), retired, rows });
  }
  /**
   * Restores the string from snapshot. File contents are fetched at first use through memoryHost's fetchFile with the saved keys, or given by fill.
   * Fails with ERR_ARMUSER_FORMAT for a malformed snapshot. Each restore has independent writable files.
   */
  static restore(snapshot: string): MemoryFs {
    let image;
    try { image = JSON.parse(snapshot); } catch { malformedFs(); }
    if (image?.version !== 1 || !Array.isArray(image.rows) || !image.rows.length || !Array.isArray(image.retired)) malformedFs();
    const fs = new MemoryFs(fsInteger(image.time)), next = fsInteger(image.next);
    const nodes = new Map<bigint, FsNode>(), byRow: FsNode[] = [];
    for (const row of image.rows) {
      if (!Array.isArray(row)) malformedFs();
      const [parent, name, number, kind, mode, uid, gid, atime, mtime, ctime] = row;
      const ino = fsInteger(number);
      const first = !byRow.length;
      if (first) {
        if (parent !== -1 || name !== '' || ino !== 1n || kind !== 'dir') malformedFs();
      } else {
        if (!uint(parent, byRow.length - 1) || byRow[parent].kind !== 'dir') malformedFs();
        if (typeof name !== 'string' || !name || name === '.' || name === '..' || name.includes('/') || byRow[parent].entries.has(name)) malformedFs();
      }
      let n = nodes.get(ino);
      if (n) {
        if (row.length !== 3 || n.kind === 'dir') malformedFs();
        n.nlink++;
      } else {
        if (ino < 1n || ino > MAX_INO || !uint(mode, 0xffffffff) || !uint(uid, 0xffffffff) || !uint(gid, 0xffffffff)) malformedFs();
        if (kind !== 'file' && kind !== 'link' && kind !== 'dir') malformedFs();
        fs.nextIno = ino;
        n = first ? fs.root : fs.node(kind, mode, 0n);
        Object.assign(n, { mode, uid, gid, atime: fsInteger(atime), mtime: fsInteger(mtime), ctime: fsInteger(ctime) });
        if (kind === 'file') {
          if (row.length !== 12 || !uint(row[10], Number.MAX_SAFE_INTEGER) || typeof row[11] !== 'string') malformedFs();
          Object.assign(n, { size: row[10], later: true, source: row[11] });
        } else if (kind === 'link') {
          if (row.length !== 11 || !Array.isArray(row[10]) || !row[10].every((v: unknown) => uint(v, 255))) malformedFs();
          n.target = Uint8Array.from(row[10]);
        } else if (row.length !== 10) malformedFs();
        nodes.set(ino, n);
      }
      if (!first) byRow[parent].entries.set(name, n);
      byRow.push(n);
    }
    for (const number of image.retired) {
      const ino = fsInteger(number);
      if (ino < 1n || ino > MAX_INO || fs.taken.has(ino)) malformedFs();
      fs.taken.add(ino);
    }
    if (next < 1n || next > MAX_INO + 1n) malformedFs();
    fs.nextIno = next;
    return fs;
  }
  /** @internal */
  node(kind: FileKind, mode: number, nowNs: bigint): FsNode {
    let ino = this.nextIno;
    while (ino > MAX_INO || this.taken.has(ino)) ino = ino >= MAX_INO ? 1n : ino + 1n;
    this.taken.add(ino);
    this.nextIno = ino + 1n;
    const n = { kind, mode, ino, atime: nowNs, mtime: nowNs, ctime: nowNs, uid: 0, gid: 0, nlink: 1 } as FsNode;
    if (kind === 'dir') n.entries = new Entries();
    else if (kind === 'file') { n.data = EMPTY; n.size = 0; } else n.target = EMPTY;
    return n;
  }
  // Walks the components of path, an array of names. Returns { parent, name, node }: node is undefined when the last component does not exist, and
  // parent is then its directory. Every link on the way is followed, the last one too when follow is set (at most 40 links, then ELOOP).
  // With overlay set, the walk also applies the overlay of devices.ts to the path the links lead to: when it reaches a path the overlay holds, the
  // answer is { claimed } (what claim of devices.ts says) alone.
  /** @internal */
  walk(names: string[], follow: boolean, overlay: boolean = false): Walked {
    const todo = names.slice(), above: FsNode[] = [], trail: string[] = [];
    let cur = this.root, parent: FsNode | null = null, name = '', links = 0;
    while (todo.length) {
      const part = todo.shift()!;
      if (part === '' || part === '.') continue;
      if (cur.kind !== 'dir') fail('ENOTDIR');
      if (part === '..') {
        cur = above.pop() ?? this.root;
        trail.pop();
        parent = above[above.length - 1] ?? null;
        name = '';
        continue;
      }
      const next = cur.entries.get(part);
      const last = todo.every((p) => p === '' || p === '.');
      if (next?.kind === 'link' && (follow || !last)) {
        // A link /dev of the root holds the devices as a mount there would: the overlay is asked about the text, since the link leads elsewhere.
        const held = overlay && trail.length === 0 && part === 'dev' ? dev.reach('/dev', false, todo) : null;
        if (held?.up) continue;
        if (held?.absent) fail('ENOENT');
        if (held) return { claimed: held };
        if (++links > 40) fail('ELOOP');
        const target = new TextDecoder().decode(next.target);
        if (target.startsWith('/')) { above.length = 0; trail.length = 0; cur = this.root; }
        todo.unshift(...target.split('/'));
        continue;
      }
      if (overlay) {
        const held = dev.reach(`/${[...trail, part].join('/')}`, next?.kind === 'dir', todo);
        if (held?.up) continue;
        if (held?.absent) fail('ENOENT');
        if (held) return { claimed: held };
      }
      if (next === undefined) {
        if (!last) fail('ENOENT');
        return { parent: cur, name: part, node: undefined };
      }
      above.push(cur);
      trail.push(part);
      parent = cur;
      name = part;
      cur = next;
    }
    return { parent, name, node: cur };
  }
  /**
   * Adds a file, a directory (its parent must exist) or a symbolic link. Throws an ArmuserError (ERR_ARMUSER_STATE) if the path exists or its parent is no directory, and a RangeError for an `ino` outside 1 through 2^64-1 or that a file has had. `ino` is its inode number, one no file of this
   * file system has had: for files made again for a restored run, which finds the files it held by their numbers. Default: the next free one.
   * The file system keeps the `bytes` array and does not copy it until the first write or growth of the file, which copies it: a guest's writes
   * never reach the embedder's array, and an array that the embedder changes while no guest has written to the file shows through.
   * `later` (a file only, in place of `bytes`) declares a file whose contents arrive later: the number is its size in bytes. Everything but the
   * contents is at hand at once: it is listed, stat reports the size, it opens, seeks, is renamed, unlinked and truncated to 0 like any file.
   * A read of it, a write to it and a truncation to another size answer FETCH_FIRST (host.h, "Fetch first") until `fill` or
   * `MemoryHostOptions.fetchFile` gave the contents; from then on it is a file like the others.
   */
  add(path: string, kind: FileKind, options: { bytes?: Uint8Array; mode?: number; target?: string; ino?: bigint; later?: number } = {}): void {
    const { bytes, mode, target, ino, later } = options;
    if (later !== undefined) {
      if (kind !== 'file' || bytes !== undefined) throw new TypeError(`${path}: later declares the size of a regular file that has no bytes yet`);
      if (!Number.isSafeInteger(later) || later < 0 || later > Number(MAX_SIZE)) throw new RangeError(`${path}: later is a size in bytes from 0 to ${MAX_SIZE}`);
    }
    const { parent, name, node } = walkOr(this, path, false, () => `the parent of ${path} is not a directory`);
    if (node) throw new ArmuserError('ERR_ARMUSER_STATE', `${path} exists`);
    if (!parent || parent.kind !== 'dir') throw new ArmuserError('ERR_ARMUSER_STATE', `the parent of ${path} is not a directory`);
    if (ino !== undefined) {
      if (typeof ino !== 'bigint' || ino < 1n || ino > MAX_INO || this.taken.has(ino)) throw new RangeError(`the inode number ${ino} of ${path} must be an unused positive 64-bit number`);
      this.nextIno = ino;
    }
    const n = this.node(kind, mode ?? (kind === 'dir' ? 0o755 : 0o644), this.nowNs);
    if (kind === 'file') { n.data = bytes ?? EMPTY; n.size = n.data.length; n.shared = bytes !== undefined; }
    if (later !== undefined) Object.assign(n, { size: later, later: true, source: path });
    if (kind === 'link') n.target = new TextEncoder().encode(target);
    parent.entries.set(name, n);
  }
  /**
   * Gives a file that was added with `later` its contents, exactly the bytes of the size it was declared with (a RangeError otherwise, and an ArmuserError (ERR_ARMUSER_STATE) for a
   * file that has its contents or was not declared so). The file system keeps the array and does not copy it until the first write (as for `add`). For an embedder that brings
   * contents before a guest asks; the contents a guest asks for come through `MemoryHostOptions.fetchFile`. A file that failed to fetch can be given again by `fill`.
   */
  fill(path: string, bytes: Uint8Array): void {
    const { node } = walkOr(this, path, true, () => `${path} is not a file whose contents arrive later`);
    if (node?.kind !== 'file' || node.later !== true) throw new ArmuserError('ERR_ARMUSER_STATE', `${path} is not a file whose contents arrive later`);
    if (!(bytes instanceof Uint8Array) || bytes.length !== node.size) throw new RangeError(`${path} was declared with ${node.size} bytes and was given ${bytes?.length}`);
    node.data = bytes;
    node.shared = true;
    node.later = false;
    node.failed = false;
    node.fetching?.controller.abort();
    node.fetching = null;
  }
}

// What the host keeps for a guest that writes faster than the embedder takes: the bytes the sink of a connection has not taken, the bytes the embedder
// has sent and the guest has not read, and the datagrams of one endpoint whose answers are awaited.
const LOCAL_PENDING_MAX = 1 << 20;
const DATAGRAMS_AWAITED = 64;

type Output = ((chunk: Uint8Array) => void) | WritableStream<Uint8Array>;
export type PipedHostOptions = Omit<MemoryHostOptions, 'stdout' | 'stderr'> & { stdout?: Output; stderr?: Output };

/**
 * The in-memory host: no Node API, no file system, no timer; time is virtual, so a run is reproducible. The table is the `Host` type
 * of `@armuser/linux` (https://github.com/ryo-rm/armuser/blob/main/include/armuser/host.h for C).
 *
 * The host table, with the `wait` that `drive` calls: a deadline moves the virtual clock, and a wait for the host ends when the stream of the embedder has something.
 */
export function memoryHost(options: MemoryHostOptions & { fetchFile: NonNullable<MemoryHostOptions['fetchFile']> }): Host & Required<DriveHooks>;
export function memoryHost(options?: MemoryHostOptions): Host & Required<Pick<DriveHooks, 'wait'>>;
export function memoryHost(options: PipedHostOptions = {}): Host & Required<Pick<DriveHooks, 'wait'>> & Pick<DriveHooks, 'supplyFile'> {
  const { fs = new MemoryFs(), stdin = new Uint8Array(0), stdout = () => {}, stderr = () => {}, realtimeNs = 1735689600000000000n, random, sleep = true, udp, unixSockets = {}, fetchFile, fetchedFilesBytes } = options;
  if (fetchFile !== undefined && typeof fetchFile !== 'function') throw new TypeError('fetchFile is a function (path, signal) => Promise<Uint8Array | AsyncIterable<Uint8Array>>');
  if (fetchedFilesBytes !== undefined && !(Number.isFinite(fetchedFilesBytes) && fetchedFilesBytes >= 0)) throw new RangeError('fetchedFilesBytes is a number of bytes, 0 or more');
  if (!(stdin instanceof Uint8Array) && typeof stdin?.getReader !== 'function') throw new TypeError('stdin is a Uint8Array or a ReadableStream');
  const lazy = fs.lazy;
  // A file whose contents arrive later (`MemoryHostOptions.fetchFile`): what it takes to have them is one fetch per file at a time, shared by every call that waits for it.
  // A fetch that fails, or that brings another number of bytes than the file was declared with, makes the access that waited for it answer EIO; the next access fetches again (failedOnce).
  // `round` counts the groups of calls that drive made together: what a round brought is not given back until the next one begins, so that the call
  // that asked for it finds it.
  // A request names the step it is for (`DriveHooks.supplyFile`): the files fetched for one step stay, however many rounds the step needs (a program, and then the
  // interpreter it names), or the second round would evict the first and the step would never end. A caller that names no step has one per round.
  let round = 0, calls = 0, current: number | string = 0;
  const gone = (n: FsNode): void => {   // the file keeps what it holds for good: a guest changed it, or it was given whole
    if (lazy.fetched.delete(n)) lazy.bytes -= n.size;
  };
  const release = (n: FsNode): void => {   // the contents are not needed any more (a truncation to 0): what was declared no longer applies
    gone(n);
    if (n.later) { n.later = false; n.failed = false; n.data = EMPTY; }
  };
  const used = (n: FsNode): void => {   // a read of a fetched file makes it the most recently read
    if (lazy.fetched.delete(n)) lazy.fetched.add(n);
  };
  const evict = (keep: FsNode): void => {
    const limit = fetchedFilesBytes === undefined ? Infinity : fetchedFilesBytes;
    for (const m of [...lazy.fetched]) {
      if (lazy.bytes <= limit) break;
      if (m === keep || m.round === current) continue;
      gone(m);
      m.later = true;
      m.data = EMPTY;
    }
  };
  const load = async (n: FsNode, f: Fetch): Promise<void> => {
    try {
      const got = await fetchFile!(n.source!, f.controller.signal);
      let data: Uint8Array;
      if (got instanceof Uint8Array) data = got;
      else {
        data = new Uint8Array(n.size);
        let at = 0;
        for await (const chunk of got) {
          if (f.controller.signal.aborted) return;
          if (!(chunk instanceof Uint8Array) || at + chunk.length > n.size) throw new TypeError(`${n.source}: the fetch brought more than the ${n.size} bytes the file was declared with`);
          data.set(chunk, at);
          at += chunk.length;
        }
        if (at !== n.size) throw new TypeError(`${n.source}: the fetch brought ${at} bytes and the file was declared with ${n.size}`);
      }
      if (f.controller.signal.aborted || !n.later) return;   // nobody waits for it any more, or the file was truncated or given meanwhile
      if (data.length !== n.size) throw new TypeError(`${n.source}: the fetch brought ${data.length} bytes and the file was declared with ${n.size}`);
      n.data = data;
      n.shared = got instanceof Uint8Array;   // the array is the embedder's: a write copies it first (own)
      n.later = false;
      n.round = f.step;
      lazy.fetched.add(n);
      lazy.bytes += n.size;
      evict(n);
    } catch (e) {
      if (!f.controller.signal.aborted && n.later) { n.failed = true; n.failure = e; }
    } finally {
      f.done = true;
      if (n.fetching === f) n.fetching = null;
    }
  };
  const fetching = async (n: FsNode, signal: AbortSignal | undefined, step: number | undefined): Promise<void> => {
    if (calls++ === 0) round++;
    current = step === undefined ? `round ${round}` : step;
    let f = n.fetching;
    if (!f) {
      f = n.fetching = { controller: new AbortController(), waiters: 0, done: false, step: current };
      f.promise = load(n, f);
    }
    f.waiters++;
    try {
      await new Promise<void | Event>((resolve) => {
        if (signal?.aborted) { resolve(); return; }
        signal?.addEventListener('abort', resolve, { once: true });
        f.promise!.then(resolve);
      });
    } finally {
      // The last one to stop waiting lets the fetch go.
      if (--f.waiters === 0 && !f.done) { f.controller.abort(); if (n.fetching === f) n.fetching = null; }
      calls--;
    }
  };
  const unixRoutes = new Map<string, (path: string) => Connection>(Object.entries(unixSockets));
  // The answers the embedder owes (a write in the sink of a connection, a datagram), and what wait() calls when something the embedder did has arrived:
  // a chunk of standard input or of a connection, a settled write or answer.
  let awaited = 0, changes = 0, seen = 0;
  // The connections of unixSockets that are open. A write in the sink of one counts as owed only while the host reads its readable: a sink that
  // waits for the host to read (an echo) cannot settle the write while the host holds 1 MiB for the guest, and the clock must not wait for that.
  const locals = new Set<Local>();
  const owing = (): number => {
    let n = awaited;
    for (const l of locals) if (l.held < LOCAL_PENDING_MAX) n += l.inflight;
    return n;
  };
  const waiters = new Set<() => void>();
  const changed = () => {
    changes++;
    for (const resolve of [...waiters]) resolve();
  };
  const decoder = new TextDecoder(), encoder = new TextEncoder();
  let elapsed = 0n;
  const realtime = typeof realtimeNs === 'function' ? realtimeNs : () => realtimeNs;
  const now = () => realtime() + elapsed;
  // Time passes up to the largest time the clocks can report (2^63 - 1 ns on the later of the two) and stands there: a guest that sleeps for longer
  // than the clocks can count must not make them wrap into negative numbers, which the layer would take for errors.
  const first = realtime();
  const LAST = (1n << 63n) - 1n - (first > 1000000000n ? first : 1000000000n);
  const pass = (ns: bigint): void => {
    elapsed = elapsed + ns > LAST ? LAST : elapsed + ns;
  };
  // A host stream of the guest's side of a ReadableStream (standard input, or the readable of a connection): one chunk is asked for at a time, and only
  // while less than LOCAL_PENDING_MAX bytes are waiting to be read.
  const asking = (r: Input): void => {
    if (r.asked || r.ended || r.released || r.held >= LOCAL_PENDING_MAX) return;
    r.asked = true;
    r.reader.read().then(({ done, value }) => {
      r.asked = false;
      if (r.released) return;
      if (done) r.ended = true;
      else if (ArrayBuffer.isView(value)) {
        if (!r.dropping && value.byteLength > 0) {
          r.inbox.push(Uint8Array.from(new Uint8Array(value.buffer, value.byteOffset, value.byteLength)));
          r.held += value.byteLength;
        }
      } else r.error = ERRNO.EIO;   // a chunk that is no bytes is a failure of the stream
      if (r.error) r.ended = true;
      changed();
      if (r.eager && !r.ended) asking(r);
    }, () => {
      r.asked = false;
      if (r.released) return;
      r.ended = true;
      r.error = r.error || r.failure;
      changed();
    });
  };
  // eager: the next chunk is asked for as soon as one has come and the guest has room for it (a connection); otherwise only when the guest finds nothing.
  const inputOf = (stream: ReadableStream<Uint8Array>, failure: number, eager: boolean): Input => ({ reader: stream.getReader(), inbox: [], held: 0, asked: false, ended: false, released: false, dropping: false, error: 0, failure, eager });
  const readFrom = (r: Input, bytes: Uint8Array): number => {
    let n = 0;
    while (n < bytes.length && r.inbox.length) {
      const head = r.inbox[0], k = Math.min(head.length, bytes.length - n);
      bytes.set(head.subarray(0, k), n);
      n += k;
      r.held -= k;
      if (k === head.length) r.inbox.shift();
      else r.inbox[0] = head.subarray(k);
    }
    if (n > 0 && r.eager) asking(r);
    return n;
  };
  const standardInput = stdin instanceof Uint8Array ? { bytes: stdin, pos: 0 } : inputOf(stdin, ERRNO.EIO, false);
  const sinkOf = (out: Output): Handle => {
    if (typeof out === 'function') return { sink: (chunk) => { out(chunk); return chunk.length; } };
    const writer = out.getWriter();
    let failed = false, watching = false;
    const failSink = (): void => { failed = true; changed(); };
    writer.closed.catch(failSink);
    const ready = (): number => {
      const room = writer.desiredSize;
      if (failed || room === null) return 8 | 16;
      if (room > 0) return 4;
      if (!watching) {
        watching = true;
        writer.ready.then(() => { watching = false; changed(); }, failSink);
      }
      return 0;
    };
    return {
      pollSink: (events) => ready() & (events | 8 | 16),
      sink: (chunk) => {
        const state = ready();
        if (state & 8) return -ERRNO.EPIPE;
        if (chunk.length === 0) return 0;
        if (!state) return -ERRNO.EAGAIN;
        writer.write(chunk.slice()).catch(failSink);
        return chunk.length;
      },
    };
  };
  const handles = new Map<number, Handle>([[0, standardInput], [1, sinkOf(stdout)], [2, sinkOf(stderr)]]);
  let nextFd = 3;
  const names = (guestPath: Uint8Array): string[] => decoder.decode(guestPath.slice()).split('/');
  const guarded = (operation: () => number): number => {
    try { return operation(); } catch (e) {
      if (e instanceof Failure) return -e.errno;
      if (e instanceof RangeError) return -ERRNO.EFBIG;   // the allocator refused the growth of a file
      throw e;
    }
  };
  const typeBits = (n: FsNode): number => (n.kind === 'dir' ? S_IFDIR : n.kind === 'link' ? S_IFLNK : n.kind === 'fifo' ? S_IFIFO : S_IFREG);
  const putStat = (out: Uint8Array, n: FsNode): number => {
    const v = new DataView(out.buffer, out.byteOffset, 64);
    v.setBigUint64(0, n.ino, true);
    v.setBigUint64(8, BigInt(n.kind === 'file' ? n.size : n.kind === 'link' ? n.target.length : 0), true);
    v.setBigInt64(16, n.atime, true);
    v.setBigInt64(24, n.mtime, true);
    v.setBigInt64(32, n.ctime, true);
    v.setUint32(40, typeBits(n) | (n.kind === 'link' ? 0o777 : n.mode), true);
    v.setUint32(44, n.kind === 'dir' ? 2 + n.entries.subdirs : n.nlink, true);
    v.setUint32(48, n.uid, true);
    v.setUint32(52, n.gid, true);
    v.setBigUint64(56, 0n, true);
    return 0;
  };
  const touch = (n: FsNode): void => { n.mtime = n.ctime = now(); };
  // The walk of a guest path with the overlay of devices.ts applied to the path the links lead to: { claimed } when the overlay holds it.
  const walked = (guestPath: Uint8Array, follow: boolean): Walked => fs.walk(names(guestPath), follow, true);
  // The node a path names, or { claimed }.
  const lookup = (guestPath: Uint8Array, follow: boolean): FsNode | { claimed: dev.Reach } => {
    const w = walked(guestPath, follow);
    if (w.claimed) return w;
    if (!w.node) fail('ENOENT');
    return w.node;
  };
  const text = (guestPath: Uint8Array): string => decoder.decode(guestPath.slice());
  // The errno of a change to a path the overlay holds: a path below a device names nothing, and a device or /dev is not the host's to change.
  const refused = (c: dev.Claim): number => (c.below ? dev.ENOTDIR : dev.EPERM);
  const fillRandom = (bytes: Uint8Array): void => { if (random) random(bytes); else crypto.getRandomValues(bytes as Uint8Array<ArrayBuffer>); };
  // chown: an id of ID_KEEP leaves that id as it is.
  const setOwner = (n: FsNode, uid: number, gid: number): number => {
    if (uid !== ID_KEEP) n.uid = uid;
    if (gid !== ID_KEEP) n.gid = gid;
    n.ctime = now();
    return 0;
  };
  // A connection of unixSockets: the host's reader of the embedder's readable (an input, above) and writer of its writable. The guest's writes go to the
  // writer in order; each is awaited, which holds the virtual clock, until the sink has settled it.
  const localOpen = (connection: Connection): Local => {
    const l = { ...inputOf(connection.readable, ERRNO.ECONNRESET, true), writer: connection.writable.getWriter(), pending: 0, inflight: 0, writeShut: false, closed: false };
    locals.add(l);
    l.writer.closed.catch(() => { if (!l.closed && !l.error) { l.error = ERRNO.ECONNRESET; changed(); } });
    asking(l);
    return l;
  };
  const owed = (promise: Promise<unknown>, then?: () => void): void => {
    awaited++;
    promise.then(() => {}, () => then?.()).then(() => {
      awaited--;
      changed();
    });
  };
  // The end of the guest's writing: the writable is closed, once, whatever mix of shutdown, reset and close ends it, and never after the connection failed.
  const endOfWriting = (l: Local): void => {
    if (l.writeShut || l.error) return;
    l.writeShut = true;
    owed(l.writer.close(), () => { if (!l.closed) l.error = ERRNO.ECONNRESET; });
  };
  // The guest closed or reset: the connection ends. The writable is closed after what the guest wrote, then the readable is cancelled and both locks go.
  const localEnd = (l: Local, reset: boolean): void => {
    l.closed = true;
    const done = () => {
      l.released = true;
      locals.delete(l);
      l.reader.cancel().catch(() => {});
      l.reader.releaseLock();
      l.writer.releaseLock();
    };
    if (reset) {
      l.writer.abort().catch(() => {});
      done();
      return;
    }
    if (l.writeShut) { owed(l.writer.closed.then(done, done)); return; }
    l.writeShut = true;
    owed(l.writer.close().then(done, done));
  };
  const localRead = (l: Local, bytes: Uint8Array): number => {
    if (l.inbox.length) return readFrom(l, bytes);
    return l.error ? -l.error : l.ended ? 0 : -ERRNO.EAGAIN;
  };
  const localWrite = (l: Local, bytes: Uint8Array): number => {
    if (l.error) return -l.error;
    if (l.writeShut) return -ERRNO.EPIPE;
    // A sink that takes slowly does not make the host keep what the guest writes without bound: "not now" until it has taken what is queued.
    if (l.pending >= LOCAL_PENDING_MAX) return -ERRNO.EAGAIN;
    const n = bytes.length;
    l.pending += n;
    l.inflight++;
    l.writer.write(bytes.slice()).then(() => {}, () => { if (!l.closed && !l.error) l.error = ERRNO.ECONNRESET; }).then(() => {   // a copy: the sink keeps what it was given
      l.pending -= n;
      l.inflight--;
      changed();
    });
    return n;
  };

  const isEmptyDir = (n: FsNode): boolean => n.kind === 'dir' && n.entries.size === 0;

  return {
    ...streamChoices(options),
    read: (fd, bytes) => guarded(() => {
      const h = handles.get(fd);
      if (!h || h.sink || h.arrived) fail('EBADF');
      if (h.local) return localRead(h.local, bytes);
      if (h.node?.kind === 'dir' || h.vdir) fail('EISDIR');
      if (h.device) return dev.read(h as dev.DeviceHandle, bytes, fillRandom) ?? fail('EBADF');
      if (h.node && (h.flags! & O_ACCMODE) === O_WRONLY) fail('EBADF');
      if (h.node && bytes.length === 0) return 0;
      if (h.reader) {
        if (h.inbox!.length) return readFrom(h as Input, bytes);
        asking(h as Input);
        return h.error ? -h.error : h.ended ? 0 : -ERRNO.EAGAIN;
      }
      if (h.node?.later) {
        if (h.pos! >= h.node.size) return 0;
        failedOnce(h.node);
        return FETCH_FIRST;
      }
      if (h.node) used(h.node);
      const data = h.bytes ?? h.node!.data, size = h.bytes ? h.bytes.length : h.node!.size;
      const n = Math.max(0, Math.min(bytes.length, size - h.pos!));
      bytes.set(data.subarray(h.pos, h.pos! + n));
      h.pos! += n;
      return n;
    }),
    write: (fd, bytes) => guarded(() => {
      const h = handles.get(fd);
      if (!h || h.bytes || h.reader || h.node?.kind === 'dir' || h.vdir || h.arrived) fail('EBADF');
      if (h.local) return localWrite(h.local, bytes);
      if (h.device) return dev.write(h as dev.DeviceHandle, bytes) ?? fail('EBADF');
      if (h.sink) return h.sink(bytes);
      if ((h.flags! & O_ACCMODE) === O_RDONLY) fail('EBADF');
      if (bytes.length === 0) return 0;
      const n = h.node!;
      if (n.later) {
        failedOnce(n);
        return FETCH_FIRST;
      }
      const at = h.flags! & O_APPEND ? n.size : h.pos!;
      // The limit of ftruncate: a file never grows past it, whichever call asks, and the room kept for the next writes stays within it.
      if (at + bytes.length > Number(MAX_SIZE)) fail('EFBIG');
      own(n);
      if (at + bytes.length > n.data.length) {
        const bigger = new Uint8Array(Math.max(at + bytes.length, Math.min(n.data.length * 2, Number(MAX_SIZE))));
        bigger.set(n.data.subarray(0, n.size));
        n.data = bigger;
      }
      if (at > n.size) n.data.fill(0, n.size, at);   // a write past the end leaves a hole of zeros
      n.data.set(bytes, at);
      gone(n);
      n.size = Math.max(n.size, at + bytes.length);
      h.pos = at + bytes.length;
      touch(n);
      return bytes.length;
    }),
    seek: (fd, offset, whence) => BigInt(guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (h.device) return 0;   // a device answers 0 to every seek and moves nothing
      if (h.node?.kind === 'dir' || h.vdir) {
        if (offset !== 0n || whence !== 0) fail('EINVAL');
        h.index = 0;
        h.list = null;
        return 0;
      }
      if (!h.node) fail('ESPIPE');
      const next = offset + (whence === 0 ? 0n : whence === 1 ? BigInt(h.pos!) : BigInt(h.node.size));
      if (whence > 2 || next < 0n) fail('EINVAL');
      if (next > BigInt(Number.MAX_SAFE_INTEGER)) fail('EINVAL');
      h.pos = Number(next);
      return h.pos;
    })),
    close: (fd) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      // The embedder's end learns that the guest is gone, as it learns of the end of its writing, and nobody hears its answer.
      if (h.local) localEnd(h.local, false);
      else if (h.reader) {
        h.released = true;
        h.reader.releaseLock();
      }
      handles.delete(fd);
      return 0;
    }),
    open: (guestPath, flags, mode) => guarded(() => {
      const exclusive = Boolean(flags & O_CREAT && flags & O_EXCL);
      const w = walked(guestPath, !(flags & O_NOFOLLOW) && !exclusive);
      const c = w.claimed;
      if (c?.below) fail('ENOTDIR');
      if (c?.device) {
        const h = dev.open(c.device, flags);
        if (typeof h === 'number') return h;
        handles.set(nextFd, h);
        return nextFd++;
      }
      if (c?.vdir) {
        if (exclusive) fail('EEXIST');
        if ((flags & O_ACCMODE) !== O_RDONLY || flags & (O_CREAT | O_TRUNC)) fail('EISDIR');
        handles.set(nextFd, { vdir: true, index: 0 });
        return nextFd++;
      }
      const { parent, name, node } = w;
      let n = node;
      if (!n) {
        if (!(flags & O_CREAT)) fail('ENOENT');
        if (!parent || parent.kind !== 'dir') fail('ENOTDIR');
        if (flags & O_DIRECTORY) fail('ENOTDIR');
        n = fs.node('file', mode & 0o7777, now());
        parent.entries.set(name, n);
        touch(parent);
      } else {
        if (exclusive) fail('EEXIST');
        if (n.kind === 'link') fail('ELOOP');   // only reached with O_NOFOLLOW
        if (n.kind === 'dir') {
          if ((flags & O_ACCMODE) !== O_RDONLY || flags & (O_CREAT | O_TRUNC)) fail('EISDIR');
        } else if (flags & O_DIRECTORY) fail('ENOTDIR');
        if (n.kind === 'file' && flags & O_TRUNC && (flags & O_ACCMODE) !== O_RDONLY) { release(n); n.size = 0; touch(n); }
      }
      handles.set(nextFd, { node: n, pos: 0, flags, index: 0 });
      return nextFd++;
    }),
    stat: (guestPath, flags, out) => guarded(() => {
      const n = lookup(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (n.claimed) return n.claimed.below ? dev.ENOTDIR : dev.putStat(out, n.claimed);
      return putStat(out, n);
    }),
    fstat: (fd, out) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (out.byteLength >= 72) {
        const persistent = h.node?.kind === 'file' || h.node?.kind === 'dir';
        new DataView(out.buffer, out.byteOffset, out.byteLength).setBigUint64(64, persistent ? MAX_INO : 0n, true);
      }
      if (h.device) return dev.putStat(out, { device: h.device });
      if (h.vdir) return dev.putStat(out, { vdir: true });
      return putStat(out, h.node ?? { kind: 'fifo', ino: 0n, atime: 0n, mtime: 0n, ctime: 0n, mode: 0o600, uid: 0, gid: 0, nlink: 1 } as FsNode);
    }),
    readdir: (fd, bytes) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (h.vdir) {
        const r = dev.listing(bytes, h.index!);
        h.index = r.index;
        return r.used;
      }
      if (h.node?.kind !== 'dir') fail('ENOTDIR');
      // The names in the order of their bytes, taken once when the listing starts (and again after a seek to 0), so that a listing does not depend on
      // the order the files were made in, costs one sort, and goes on where it was when the guest removes what it has read. A name that has gone since
      // is skipped, and one made since is not listed, as in a directory held open on Linux.
      const isDev = h.node === fs.root.entries.get('dev');
      h.list ??= (isDev ? dev.namedWithDevices([...h.node.entries.keys()]) : [...h.node.entries.keys()]).map((n): [string, Uint8Array] => [n, encoder.encode(n)]).sort(([, a], [, b]) => { for (let i = 0; i < Math.min(a.length, b.length); i++) if (a[i] !== b[i]) return a[i] - b[i]; return a.length - b.length; });
      const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
      let used = 0;
      for (; h.index! < h.list.length; h.index!++) {
        const [key, name] = h.list[h.index!];
        const device = isDev ? dev.listedDevice(key) : null, c = device ? null : h.node.entries.get(key);
        if (c === undefined) continue;
        if (used + 11 + name.length > bytes.length) return used || -ERRNO.EINVAL;
        v.setBigUint64(used, device?.ino ?? c!.ino, true);
        v.setUint16(used + 8, name.length, true);
        v.setUint8(used + 10, device ? Number(device.mode >> 12n) : typeBits(c!) >> 12);
        bytes.set(name, used + 11);
        used += 11 + name.length;
      }
      return used;
    }),
    mkdir: (guestPath, mode) => guarded(() => {
      const { parent, name, node, claimed } = walked(guestPath, false);
      if (claimed) return claimed.below ? dev.ENOTDIR : dev.EEXIST;
      if (node) fail('EEXIST');
      if (!parent || parent.kind !== 'dir') fail('ENOTDIR');
      parent.entries.set(name, fs.node('dir', mode & 0o7777, now()));
      touch(parent);
      return 0;
    }),
    unlink: (guestPath, flags) => guarded(() => {
      const { parent, name, node, claimed } = walked(guestPath, false);
      if (flags & AT_REMOVEDIR && text(guestPath) === '/dev') return dev.EBUSY;   // it holds the devices
      if (claimed) return refused(claimed);
      if (!node) fail('ENOENT');
      if (!parent) fail('EBUSY');   // the root
      if ((node.kind === 'dir') !== Boolean(flags & AT_REMOVEDIR)) fail(node.kind === 'dir' ? 'EISDIR' : 'ENOTDIR');
      if (node.kind === 'dir' && !isEmptyDir(node)) fail('ENOTEMPTY');
      parent.entries.delete(name);
      if (node.kind !== 'dir') { node.nlink--; node.ctime = now(); }
      touch(parent);
      return 0;
    }),
    rename: (fromPath, toPath) => guarded(() => {
      const from = walked(fromPath, false), to = walked(toPath, false);
      // /dev holds the devices. A missing source is answered first.
      if (text(fromPath) === '/dev' || text(toPath) === '/dev') {
        if (text(fromPath) !== '/dev' && !from.claimed && !from.node) fail('ENOENT');
        return dev.EBUSY;
      }
      if (from.claimed ?? to.claimed) return refused(from.claimed ?? to.claimed!);
      if (!from.node) fail('ENOENT');
      if (!from.parent || !to.parent) fail('EBUSY');
      if (to.parent.kind !== 'dir') fail('ENOTDIR');
      if (to.node === from.node) return 0;
      if (to.node) {
        if (from.node.kind === 'dir' && to.node.kind !== 'dir') fail('ENOTDIR');
        if (from.node.kind !== 'dir' && to.node.kind === 'dir') fail('EISDIR');
        if (to.node.kind === 'dir' && !isEmptyDir(to.node)) fail('ENOTEMPTY');
      }
      // A directory cannot move into itself.
      if (from.node.kind === 'dir') for (let up: FsNode | null = to.parent; up; up = findParent(fs.root, up)) if (up === from.node) fail('EINVAL');
      from.parent.entries.delete(from.name);
      if (to.node && to.node.kind !== 'dir') to.node.nlink--;
      to.parent.entries.set(to.name, from.node);
      touch(from.parent);
      touch(to.parent);
      return 0;
    }),
    utimens: (guestPath, flags, atimeNs, mtimeNs) => guarded(() => {
      const n = lookup(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (n.claimed) return refused(n.claimed);
      if (atimeNs !== TIME_OMIT) n.atime = atimeNs;
      if (mtimeNs !== TIME_OMIT) n.mtime = mtimeNs;
      n.ctime = now();
      return 0;
    }),
    readlink: (guestPath, bytes) => guarded(() => {
      const n = lookup(guestPath, false);
      if (n.claimed) return n.claimed.below ? dev.ENOTDIR : -ERRNO.EINVAL;
      if (n.kind !== 'link') fail('EINVAL');
      const k = Math.min(n.target.length, bytes.length);
      bytes.set(n.target.subarray(0, k));
      return k;
    }),
    chmod: (guestPath, flags, mode) => guarded(() => {
      const n = lookup(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (n.claimed) return refused(n.claimed);
      if (n.kind === 'link') fail('EPERM');   // a link keeps 0777
      n.mode = mode & 0o7777;
      n.ctime = now();
      return 0;
    }),
    fchmod: (fd, mode) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (!h.node) fail('EPERM');   // a standard stream or a device
      h.node.mode = mode & 0o7777;
      h.node.ctime = now();
      return 0;
    }),
    chown: (guestPath, flags, uid, gid) => guarded(() => {
      const n = lookup(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      return n.claimed ? refused(n.claimed) : setOwner(n, uid, gid);
    }),
    fchown: (fd, uid, gid) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (!h.node) fail('EPERM');
      return setOwner(h.node, uid, gid);
    }),
    symlink: (target, guestPath) => guarded(() => {
      const { parent, name, node, claimed } = walked(guestPath, false);
      if (claimed) return claimed.below ? dev.ENOTDIR : dev.EEXIST;
      if (node) fail('EEXIST');
      if (!parent || parent.kind !== 'dir') fail('ENOTDIR');
      const n = fs.node('link', 0o777, now());
      n.target = Uint8Array.from(target);
      parent.entries.set(name, n);
      touch(parent);
      return 0;
    }),
    link: (fromPath, toPath) => guarded(() => {
      const from = walked(fromPath, false), to = walked(toPath, false);
      if (from.claimed) return refused(from.claimed);
      if (to.claimed) return to.claimed.below ? dev.ENOTDIR : dev.EEXIST;
      if (!from.node) fail('ENOENT');
      if (from.node.kind === 'dir') fail('EPERM');
      if (to.node) fail('EEXIST');
      if (!to.parent || to.parent.kind !== 'dir') fail('ENOTDIR');
      to.parent.entries.set(to.name, from.node);
      from.node.nlink++;
      from.node.ctime = now();
      touch(to.parent);
      return 0;
    }),
    ftruncate: (fd, size) => guarded(() => {
      const h = handles.get(fd);
      if (!h) fail('EBADF');
      if (h.node?.kind !== 'file' || (h.flags! & O_ACCMODE) === O_RDONLY) fail('EINVAL');   // a directory, a device, a stream, or a file not open for writing
      if (size < 0n) fail('EINVAL');
      if (size > MAX_SIZE) fail('EFBIG');
      const n = h.node, to = Number(size);
      if (n.later) {
        if (to === n.size) { touch(n); return 0; }
        if (to !== 0) {
          failedOnce(n);
          return FETCH_FIRST;
        }
        release(n);
      }
      own(n);
      if (to > n.data.length) {
        const bigger = new Uint8Array(to);
        bigger.set(n.data.subarray(0, n.size));
        n.data = bigger;
      } else if (to > n.size) {
        n.data.fill(0, n.size, to);
      }
      gone(n);
      n.size = to;
      touch(n);
      return 0;
    }),
    statfs: (guestPath, out) => guarded(() => {
      const at = lookup(guestPath, true);
      if (at.claimed?.below) fail('ENOTDIR');
      // A file system of 4 GiB and a million files, whatever it holds: the same numbers in every run, less what the files take.
      const used = { blocks: 0n, files: 0n, seen: new Set<FsNode>() };
      const count = (n: FsNode): void => {
        if (used.seen.has(n)) return;
        used.seen.add(n);
        used.files++;
        if (n.kind === 'file') used.blocks += BigInt(Math.ceil(n.size / FS_BLOCK));
        if (n.kind === 'dir') for (const child of n.entries.values()) count(child);
      };
      count(fs.root);
      const v = new DataView(out.buffer, out.byteOffset, 64);
      const free = (total: bigint, spent: bigint): bigint => (total > spent ? total - spent : 0n);
      [0x01021994n, BigInt(FS_BLOCK), FS_BLOCKS, free(FS_BLOCKS, used.blocks), free(FS_BLOCKS, used.blocks), FS_FILES, free(FS_FILES, used.files)].forEach((n, i) => v.setBigUint64(8 * i, n, true));
      v.setUint32(56, 255, true);
      v.setUint32(60, FS_BLOCK, true);
      return 0;
    }),
    sleep: (ns) => {
      // While an answer to a datagram is awaited the wait is handed back, so that wait() can wait for the answer.
      if (!sleep || owing() !== 0) return -ERRNO.EAGAIN;
      pass(ns);
      return 0;
    },
    poll: (fd, events) => {
      const h = handles.get(fd);
      if (!h) return -ERRNO.EBADF;
      if (h.arrived) return (h.arrived.length ? events & 1 : 0) | (h.waiting! >= DATAGRAMS_AWAITED ? 0 : events & 4);
      if (h.local) {
        const l = h.local, failed = l.error ? 8 | 16 : 0;
        return (l.inbox.length || l.ended || l.error ? events & 1 : 0) | (l.error || l.writeShut || l.pending >= LOCAL_PENDING_MAX ? 0 : events & 4) | failed | (l.ended && !l.inbox.length ? 0x2000 : 0);
      }
      if (h.pollSink) return h.pollSink(events);
      if (!h.reader) return events;
      if (!h.inbox!.length) asking(h as Input);
      return (events & ~1) | (h.inbox!.length || h.ended ? events & 1 : 0) | (h.ended && !h.inbox!.length ? 16 : 0) | (h.error ? 8 : 0);
    },
    // The streams (host.h): this host has no network, so every destination is one it does not serve, and no stream fd exists.
    connect: (kind, name) => {
      if (kind !== 2) return -ERRNO.ENETUNREACH;
      const open = unixRoutes.get(text(name));
      if (!open) return -ERRNO.ENOENT;
      let l;
      try {
        l = localOpen(open(text(name)));
      } catch {
        return -ERRNO.ECONNREFUSED;
      }
      handles.set(nextFd, { local: l });
      return nextFd++;
    },
    // A connection of the embedder is made when connect returns.
    connectStatus: (fd) => (handles.get(fd)?.local ? 0 : -ERRNO.EBADF),
    shutdown: (fd, how) => {
      const l = handles.get(fd)?.local;
      if (!l) return -ERRNO.EBADF;
      if (how === SHUT_RESET) {
        // The reset: the embedder's streams are aborted and cancelled, and the guest's own side reads and writes as a reset connection does.
        if (!l.error) l.error = ERRNO.ECONNRESET;
        l.writeShut = true;
        localEnd(l, true);
        return 0;
      }
      if (how === SHUT_WR || how === SHUT_RDWR) endOfWriting(l);
      if (how === SHUT_RD || how === SHUT_RDWR) {
        l.inbox.length = 0;
        l.held = 0;
        l.dropping = true;
      }
      return 0;
    },
    // The datagrams (host.h): an endpoint holds the answers of the udp function of the embedder, in the order they came.
    openDatagram: (kind) => {
      if (kind !== 1) return -ERRNO.ENETUNREACH;
      handles.set(nextFd, { arrived: [], waiting: 0 });
      return nextFd++;
    },
    sendto: (fd, name, bytes) => {
      const h = handles.get(fd);
      if (!h?.arrived) return -ERRNO.EBADF;
      if (!udp || name.length !== 18) return -ERRNO.ENETUNREACH;
      // An endpoint waits for at most DATAGRAMS_AWAITED answers: past them the datagram is not taken, which is "not now" (host.h). The embedder is not
      // told of it, so that a retry does not show it the same datagram twice.
      if (h.waiting! >= DATAGRAMS_AWAITED) return -ERRNO.EAGAIN;
      const from = name.slice();
      const answer = udp({ address: from.slice(0, 16), port: from[16] << 8 | from[17], bytes: bytes.slice() });
      if (answer === undefined) return -ERRNO.ENETUNREACH;
      // An answer to an endpoint that closed meanwhile, or to one that holds 64 already, is lost.
      const arrive = (a: Uint8Array | null): void => {
        if (a != null && handles.get(fd) === h && h.arrived!.length < 64) h.arrived!.push({ from, bytes: Uint8Array.from(a) });
      };
      if (typeof (answer as Promise<Uint8Array | null>)?.then !== 'function') {
        arrive(answer as Uint8Array | null);
        return bytes.length;
      }
      awaited++;
      h.waiting!++;
      // An answer that failed is a datagram that was lost.
      (answer as Promise<Uint8Array | null>).then(arrive, () => {}).then(() => {
        awaited--;
        h.waiting!--;
        changed();
      });
      return bytes.length;
    },
    recvfrom: (fd, name, bytes) => {
      const h = handles.get(fd);
      if (!h?.arrived) return -ERRNO.EBADF;
      const d = h.arrived.shift();
      if (!d) return -ERRNO.EAGAIN;
      name.set(d.from.subarray(0, name.length));
      bytes.set(d.bytes.subarray(0, Math.min(bytes.length, d.bytes.length)));
      return d.bytes.length;
    },
    // What drive awaits after a wait outcome (`DriveHooks.wait`). A deadline is virtual time: the clock moves and the wait is over. Without one the guest
    // waits for the queue: the wait is over when the queue has changed since the last call. A host without a queue has nothing to end such a
    // wait with: the guest waits for a connection from outside (Session.connect), and the wait lasts until the signal says that one came.
    // The contents of a file that was added with later, for a read, a write or a truncation that answered FETCH_FIRST (`DriveHooks.supplyFile`). Present only
    // with the fetchFile option: a host without it leaves the guest that needs such a file to drive, which stops by name.
    ...(fetchFile === undefined ? {} : {
      supplyFile: async ({ fd, step }, signal) => {
        const n = handles.get(fd)?.node;
        if (n?.later) await fetching(n, signal, step);
      },
    }),
    // What drive awaits after a wait outcome (`DriveHooks.wait`). A deadline is virtual time: the clock moves and the wait is over, unless the embedder owes an answer
    // (a write in the sink of a connection, a datagram): then no time passes and the wait is for the answer. Without a deadline the guest waits for what the
    // embedder sends: the wait is over when something has arrived since the last call. A host with nothing to wait for has nothing to end such a wait
    // with: the guest waits for a connection from outside (Session.connect), and the wait lasts until the signal says that one came.
    wait: (ns, signal) => {
      if (owing() === 0 && ns !== null) {
        pass(BigInt(Math.ceil(ns)));
        return Promise.resolve();
      }
      if (changes !== seen || signal?.aborted) {
        seen = changes;
        return Promise.resolve();
      }
      return new Promise((resolve) => {
        const done = () => {
          waiters.delete(done);
          signal?.removeEventListener('abort', done);
          seen = changes;
          resolve();
        };
        waiters.add(done);
        signal?.addEventListener('abort', done, { once: true });
      });
    },
    clock: (id) => {
      if (id !== 0 && id !== 1) return BigInt(-ERRNO.EINVAL);
      pass(TICK);
      return id === 0 ? now() : elapsed + 1000000000n;
    },
    random: (bytes) => {
      if (random) random(bytes);
      else for (let at = 0; at < bytes.length; at += 65536) crypto.getRandomValues(bytes.subarray(at, at + 65536) as Uint8Array<ArrayBuffer>);
      return 0;
    },
  };
}

// The parent of target in the tree below dir, or null.
function findParent(dir: FsNode, target: FsNode): FsNode | null {
  for (const c of dir.entries.values()) {
    if (c === target) return dir;
    if (c.kind === 'dir') {
      const found = findParent(c, target);
      if (found) return found;
    }
  }
  return null;
}

// A path that cannot be walked (a component missing or no directory, a loop of links) is the state of the file system to the caller of add and fill.
const walkOr = (fs: MemoryFs, path: string, follow: boolean, text: () => string): Walked => { try { return fs.walk(path.split('/'), follow); } catch (e) { if (e instanceof Failure) throw new ArmuserError('ERR_ARMUSER_STATE', text()); throw e; } };

export const pipedHost: (options: PipedHostOptions) => Host & Required<Pick<DriveHooks, 'wait'>> & Pick<DriveHooks, 'supplyFile'> = memoryHost as never;

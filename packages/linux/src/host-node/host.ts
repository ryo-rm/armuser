// The Node implementation of the host interface under the Linux layer. include/armuser/host.h holds the contract of each function.
// The guest sees one directory of this machine as its root. Host fds 0, 1 and 2 are the standard streams.
import { streamChoices } from '../stdio.js';
import { createHash, randomBytes, randomFillSync } from 'node:crypto';
import dgram from 'node:dgram';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { Duplex } from 'node:stream';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { DriveHooks, Host } from '../host.js';
import type { Connection } from '../armuser.js';
import * as dev from '../devices.js';
import type { Claim, DeviceHandle, DeviceName, Reach } from '../devices.js';
import { ArmuserError, HostError } from '../error.js';

export interface NodeHostOptions {
  /**
   * The directory the guest sees as "/". Without it the guest's file system is empty. The guest fills it as far as its file system has room:
   * the host sets no limit of its own on the bytes or the files a guest writes.
   */
  root?: string;
  /**
   * Persistent identity of a regular file or directory, obtained from its open OS descriptor. Return a bigint from 1 through 2^64 - 2, or undefined when
   * the identity is unknown. Keep it stable through writes, truncation, metadata changes and hard links. A different file with the same inode
   * must have a different value across every host and process restoring this root. The descriptor belongs to the host and must remain open.
   * After restore, an operation requiring a saved regular file or directory handle stops the guest without this proof. Standard streams use the restoring host.
   * A writable MAP_SHARED mapping of a file also stops if the callback returns undefined.
   * The default hashes device, inode and birth time on first open and keeps that value until the last handle closes.
   * Across hosts or later opens, a missing or mutable birth time cannot reliably distinguish inode reuse.
   */
  fileIdentity?: (fd: number) => bigint | undefined;
  /**
   * The file of this machine that keeps the owners, the set-user-id, set-group-id and sticky bits and the times the file system cannot hold as
   * given (their nanoseconds, a time before 1970) that the guest gave its files, for a host made
   * later over the same root. Default: the path of the root with ".armuser-owners" added, a file beside the root, written when a guest first
   * changes an owner. It must not be a file of the root (a TypeError). A root that is the root of a file system has nothing beside it: without
   * this option its owners live as long as the host.
   */
  ownersFile?: string;
  /**
   * An OS file descriptor (default 0), bytes the guest reads to their end, or a ReadableStream: the guest waits while the stream has nothing to read,
   * and `drive` waits with it. The host takes a reader lock on a stream, never cancels it, and releases the lock when the guest has closed the
   * descriptor or at `dispose`: the stream stays the embedder's.
   */
  stdin?: number | Uint8Array | ReadableStream<Uint8Array>;
  /**
   * An OS file descriptor (default 1), a function that receives each chunk, valid during the call, or a WritableStream: the guest waits while the stream's
   * queue is full. The host takes a writer lock on a stream, never closes or aborts it, and releases the lock as for stdin.
   */
  stdout?: number | ((chunk: Uint8Array) => void) | WritableStream<Uint8Array>;
  /** As stdout (default 2). */
  stderr?: number | ((chunk: Uint8Array) => void) | WritableStream<Uint8Array>;
  /**
   * The destinations outside the run that the guest may connect to. Default: none, and every connect outside the run fails with ENETUNREACH, as on a
   * machine without a network.
   */
  tcp?: NetworkRoute[];
  /**
   * The destinations outside the run that the guest may send datagrams to, typically the name server of its /etc/resolv.conf; `to.host` is an
   * IP address. Default: none, and every datagram outside the run fails with ENETUNREACH.
   */
  udp?: NetworkRoute[];
  /**
   * The paths the guest may connect to as local (AF_UNIX) sockets that the embedder answers, for services that are not network sockets: from an
   * absolute path of the guest, with no file at it in the guest's file system, to a function that makes the embedder's end of one connection (a
   * `Connection`: `{ readable, writable }`; `Duplex.toWeb` makes one of a Node stream), or to `{ path }`, a socket of this machine's file system the connection goes on to. Default: none, and every such connect fails as it does on a
   * kernel without a socket there (ENOENT, or ECONNREFUSED at a socket file of the guest's file system). A Connection a function returned is the host's: the
   * guest's half-close closes its writable, and the guest's close cancels its readable. A stream of it that fails is a connection that was reset. The guest sees the peer as no process
   * of its run (SO_PEERCRED: process id 0, user and group 65534).
   */
  unixSockets?: Record<string, ((path: string) => Connection) | { path: string }>;
}

/** One destination a guest may connect to, and where the connection goes on this machine's network. */
export interface NetworkRoute {
  /** The IP address the guest names: IPv4 in dotted form, or IPv6 in hexadecimal groups. */
  address: string;
  /** The port the guest names. Absent: every port of the address. */
  port?: number;
  /** Where the connection is made instead: each of the two defaults to what the guest named. */
  to?: { host?: string; port?: number };
}

/** The Node host: the table, the `wait` that `drive` awaits, and what the embedder calls on it. */
export interface NodeHost extends Host, DriveHooks, Disposable {
  /** As in `DriveHooks`, and always there: `drive` waits with it. */
  wait: NonNullable<DriveHooks['wait']>;
  /**
   * Closes what the host still holds on this machine: the files and directories a guest left open, its connections and datagram sockets, and the
   * locks the host took on the streams given as stdin, stdout and stderr. Descriptors given as standard streams stay open. The layer closes the
   * handles of a run that ends, but not those of a run that was saved or that a host failure ended (include/armuser/host.h): call this once such
   * a run is over, or a socket left open keeps the process alive. The host serves no run afterwards.
   */
  dispose(): void;
  /** Calls `dispose()` at scope exit. */
  [Symbol.dispose](): void;
}

// Linux errno numbers (asm-generic) of the codes Node reports for a file operation. The numbers of this machine's errno differ, so the table is fixed.
const ERRNO: Record<string, number> = {
  EPERM: 1, ENOENT: 2, ESRCH: 3, EINTR: 4, EIO: 5, ENXIO: 6, E2BIG: 7, ENOEXEC: 8, EBADF: 9, ECHILD: 10, EAGAIN: 11, ENOMEM: 12, EACCES: 13, EFAULT: 14,
  ENOTBLK: 15, EBUSY: 16, EEXIST: 17, EXDEV: 18, ENODEV: 19, ENOTDIR: 20, EISDIR: 21, EINVAL: 22, ENFILE: 23, EMFILE: 24, ENOTTY: 25, ETXTBSY: 26, EFBIG: 27,
  ENOSPC: 28, ESPIPE: 29, EROFS: 30, EMLINK: 31, EPIPE: 32, EDOM: 33, ERANGE: 34, EDEADLK: 35, ENAMETOOLONG: 36, ENOLCK: 37, ENOSYS: 38, ENOTEMPTY: 39,
  ELOOP: 40, ENODATA: 61, EOVERFLOW: 75, EILSEQ: 84, ENOTSUP: 95, EOPNOTSUPP: 95, ETIMEDOUT: 110, ESTALE: 116, EDQUOT: 122,
  // What a connection fails with.
  EADDRNOTAVAIL: 99, ENETDOWN: 100, ENETUNREACH: 101, ECONNABORTED: 103, ECONNRESET: 104, ENOTCONN: 107, ECONNREFUSED: 111, EHOSTUNREACH: 113,
};
const STREAM_TCP = 1, STREAM_UNIX = 2, SHUT_RD = 0, SHUT_WR = 1, SHUT_RDWR = 2, SHUT_RESET = 3;
const POLL_IN = 1, POLL_OUT = 4, POLL_ERR = 8, POLL_HUP = 16, POLL_RDHUP = 0x2000;
const DATAGRAM_UDP = 1;
// The datagrams an endpoint keeps for the guest: one that arrives when it holds this many is lost, as it is when the buffer of a socket is full.
const DATAGRAM_QUEUE = 64;

// The 16 bytes of an IP address as the host table gives one (host.h, ARMU_HOST_STREAM_TCP): an IPv4 address a.b.c.d is ::ffff:a.b.c.d.
function addressBytes(text: string): Uint8Array {
  const out = new Uint8Array(16);
  if (net.isIPv4(text)) {
    out.set([0xff, 0xff, ...text.split('.').map(Number)], 10);
    return out;
  }
  if (!net.isIPv6(text) || /[.%]/.test(text)) throw new TypeError(`an address: ${text} is not an IPv4 address or an IPv6 address in hexadecimal groups`);
  const words = (part: string): number[] => (part === '' ? [] : part.split(':').map((w) => parseInt(w, 16)));
  const [head, tail = ''] = text.split('::');
  const first = words(head), last = words(tail);
  [...first, ...new Array(8 - first.length - last.length).fill(0), ...last].forEach((w, i) => out.set([w >> 8, w & 255], 2 * i));
  return out;
}
const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString('hex');
// The address Node connects to for the 16 bytes.
function addressText(bytes: Uint8Array): string {
  if (hex(bytes.subarray(0, 12)) === '00000000000000000000ffff') return bytes.subarray(12).join('.');
  return Array.from({ length: 8 }, (_, i) => (bytes[2 * i] << 8 | bytes[2 * i + 1]).toString(16)).join(':');
}
const O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, O_ACCMODE = 3, O_CREAT = 0o100, O_EXCL = 0o200, O_TRUNC = 0o1000, O_APPEND = 0o2000, O_DIRECTORY = 0o40000, O_NOFOLLOW = 0o100000;
const AT_SYMLINK_NOFOLLOW = 0x100, AT_REMOVEDIR = 0x200, ID_KEEP = 0xffffffff;
// What the name of the root gets to name the file that keeps the owners chown gave: a JSON object from "inode:birth time" to [uid, gid],
// [uid, gid, special bits] or [uid, gid, special bits or null, times] (times: see utimens). The file is beside the root, not in it: no path of the guest names it, whatever the case rules of the file system.
const OWNERS_SUFFIX = '.armuser-owners';
// The links one path walk follows before it fails with ELOOP, as on Linux (path_resolution(7)).
const MAX_LINKS = 40;
const MAX_OFFSET = (1n << 63n) - 1n;   // the largest file offset: lseek answers EINVAL past it
const TIME_OMIT = -(1n << 63n);
const S_IFIFO = 0o010000, S_IFMT = 0o170000, S_IFLNK = 0o120000;
// Every open of a file of the root refuses a link as its last component: the host has walked the links itself by then (see locate).
const OS_NOFOLLOW = fs.constants.O_NOFOLLOW ?? 0;
const OS_NONBLOCK = fs.constants.O_NONBLOCK ?? 0;   // so that opening a FIFO that something swapped in for a file does not wait for a writer
// A directory is held by a descriptor where the system opens one (not on Windows): what is asked of the handle is then asked of that directory, wherever its name went.
const OS_DIRECTORY = process.platform === 'win32' ? undefined : fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | OS_NOFOLLOW;

// A failure the host cannot report to the guest as an errno: run() of the loader ends the run with a stop that carries the message.
export { HostError };

function modulePath(file: string | URL): string {
  return typeof file === 'string' && !file.startsWith('file:') ? file : fileURLToPath(file);
}

/**
 * The options for `start` and `run` from a local path or file URL. A plain Wasm file supplies its bytes and also works with `restore`.
 * An Emscripten ES module (.mjs) supplies the URL of its generated factory. Without a file, use the plain module this package ships.
 */
export function moduleOptions(file: URL | `file:${string}`): { module: Uint8Array } | { glue: URL };
export function moduleOptions(file?: undefined | `${string}.wasm`): { module: Uint8Array };
export function moduleOptions(file: `${string}.mjs`): { glue: URL };
export function moduleOptions(file?: string | URL): { module: Uint8Array } | { glue: URL };
export function moduleOptions(file?: string | URL): { module: Uint8Array } | { glue: URL } {
  if (file === undefined) return { module: packaged('armuser_linux.wasm') };
  const name = modulePath(file);
  return name.endsWith('.wasm') ? { module: new Uint8Array(fs.readFileSync(name)) } : { glue: pathToFileURL(name) };
}

/**
 * The loader options of the core alone (`@armuser/core`): the bytes of `armuser_core.wasm`, the one `@armuser/core` ships unless a file is given.
 * `@armuser/core` is a dependency of this package.
 */
// The loader options of the core alone (@armuser/core): the bytes of armuser_core.wasm, of the package @armuser/core (a dependency of this one) unless a
// file is given.
export function coreOptions(file?: string | URL): { module: Uint8Array } {
  if (file !== undefined) return { module: new Uint8Array(fs.readFileSync(modulePath(file))) };
  return { module: new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/core/armuser_core.wasm')))) };
}

function packaged(name: string): Uint8Array {
  try {
    return new Uint8Array(fs.readFileSync(new URL(`../${name}`, import.meta.url)));
  } catch (e) {
    if ((e as NodeError)?.code === 'ENOENT') throw new ArmuserError('ERR_ARMUSER_MODULE', `this copy of @armuser/linux has no dist/${name}: build it with "cmake --build --preset wasm32 --target armuser_package"`);
    throw e;
  }
}

/** Runs a file operation and turns a Node file error into a negated errno; one without a Linux errno is a HostError. */
// Runs a file operation and turns a Node file error into a negated errno. A Node error without a Linux errno number ends the run by name (HostError).
// Any other exception is a bug and propagates.
export function errnoOf<T>(operation: () => T): T | number {
  try {
    return operation();
  } catch (e) {
    // An error of the library has a code of its own (ERR_ARMUSER_*), which is no Node error code.
    if (e instanceof HostError) throw e;
    if (e && ERRNO[(e as NodeError).code!] !== undefined) return -ERRNO[(e as NodeError).code!];
    if (e && typeof (e as NodeError).code === 'string') throw new HostError(`the host has no errno for the file error ${(e as NodeError).code}${(e as NodeError).syscall ? ` (${(e as NodeError).syscall})` : ''}`);
    throw e;
  }
}

// A Node error as the host reads it: the code and the system call of a failed file operation.
interface NodeError { code?: string; syscall?: string }
// What the owners file keeps for a file (see OWNERS_SUFFIX): the user and the group, the special bits or null, and the times of utimens as pairs of
// the number given and the number the file system held for it.
type Owner = [number, number, (number | null)?, (string | null)[]?];
type Owners = Record<string, Owner>;
// The stream of a connection: a net.Socket, or the Duplex of a Connection of the embedder, which has no part of the methods that only a socket has.
type Wire = Duplex & Partial<Pick<net.Socket, 'destroySoon' | 'resetAndDestroy'>>;
// An endpoint for datagrams (see the entries of `open`).
interface Endpoint { sockets: Map<'udp4' | 'udp6', dgram.Socket>; queue: { from: Uint8Array; bytes: Uint8Array }[]; names: Map<string, Uint8Array> }
// An entry of `open`, with the members of the kind it is (see the comment at `open`); it is also a DeviceHandle when it has `device`.
interface OpenFile {
  identity?: FileIdentity;
  osfd?: number; pos?: number | bigint | null; append?: boolean; inherited?: boolean;
  bytes?: Uint8Array; sink?: (chunk: Uint8Array) => void;
  dir?: string; names?: string[]; dev?: bigint; ino?: bigint; entries?: string[] | null; index?: number;
  vdir?: true; device?: DeviceName; flags?: number;
  reader?: ReadableStreamDefaultReader<Uint8Array>; writer?: WritableStreamDefaultWriter<Uint8Array>;
  asked?: boolean; released?: boolean; failed?: boolean; fail?: () => void;
  socket?: Wire; made?: boolean; error?: number; pending?: Uint8Array | null; ended?: boolean; full?: boolean;
  listeners?: [string, (e: NodeError) => void][];
  endpoint?: Endpoint;
}
interface FileIdentity { key: string; value: bigint; handles: number }
// The fields of a stat that the host reads: those of a BigIntStats, and of what stands for one for a standard stream.
interface StatFields {
  ino: bigint; size: bigint; atimeNs: bigint; mtimeNs: bigint; ctimeNs: bigint; mode: bigint | number; nlink: bigint | number;
  uid: bigint | number; gid: bigint | number; birthtimeNs?: bigint;
}
// What walk and locate answer: where a guest path leads on this machine, or what the overlay of devices holds there.
interface Located { full: string; st: fs.BigIntStats | null; names: string[]; claimed?: undefined }
interface Claimed { claimed: Reach; full?: undefined; st?: undefined; names?: undefined }
type Found = Located | Claimed;

const STREAM_STAT = { ino: 0n, size: 0n, atimeNs: 0n, mtimeNs: 0n, ctimeNs: 0n, mode: S_IFIFO | 0o600, nlink: 1, uid: 0, gid: 0, dev: 0n };
// The user and the group of the process are the guest's root: a guest that is root sees its own files as its own.
const MY_UID = process.getuid?.() ?? 0, MY_GID = process.getgid?.() ?? 0;

// What NodeHostOptions leaves to this file: a connection of `tcp` is made with node:net, so its events arrive when the event loop
// runs, between two steps of the run and while wait() waits; a datagram of `udp` is sent with node:dgram from a port of this machine's
// choosing, and the guest receives only what comes back from where it sent to, under the address it named.
// A sleep of the guest of a millisecond or more is not waited for inside a step: the step returns a wait outcome and wait() sets a timer, so the event loop
// runs, and a signal can end the run, while the guest sleeps.
// The root is the guest's whole file system: the host walks every path itself and follows no link on this machine (locate), so a link resolves as it
// does for a process whose root directory is the root, an absolute target from the root and ".." at the root to the root, and names nothing outside.
// The files of the directory keep the owner of the process, which the guest sees as 0:0; an owner that chown gives is kept in the owners file, by inode
// and birth time, because a file system refuses most owners to a process that is not root, and a host made later over the same directory has to see
// them. The set-user-id, set-group-id and sticky bits that chmod gives are kept there too, because a file system may drop them (macOS does for a
// directory) and the layer relies on the set-group-id bit of a directory. A time that utimens gives and the file system cannot hold as given (the
// nanoseconds, a time before 1970) is kept there too, until the file's time changes. The rest of the modes are the file system's (a mode it cannot hold is its
// error), and the devices of /dev are served here (devices.ts) whether the directory has a /dev or not.
// The realtime clock in nanoseconds: a clock of whole milliseconds would let a guest measure a sleep as shorter than it asked for.
const REALTIME_ORIGIN_NS = BigInt(Math.round(performance.timeOrigin)) * 1000000n;

/**
 * The Node host: the guest sees one directory of this machine as its root. The table is the `Host` type (https://github.com/ryo-rm/armuser/blob/main/include/armuser/host.h for C).
 *
 * The host table over a directory. A sleep of the guest of a millisecond or more is handed back to the embedder (a wait outcome): `wait`, which `drive`
 * calls, sets a timer for it and listens to the streams.
 *
 * The root. The root is the guest's whole file system, and no path of the guest names a file outside it. The host walks every path component by
 * component and never lets this machine follow a symbolic link: it reads each link and goes on from its target as a process whose root directory
 * is the root would (chroot(2)), an absolute target from the root and ".." at the root to the root, and it opens the result refusing a link. A link
 * to "/etc/passwd" is the guest's own /etc/passwd or ENOENT, whether the guest made the link or the root came with it. Open directories are held
 * by descriptor where the system has one for a directory. What the host keeps for itself (`ownersFile`) is not in the root.
 * The limit: the host is safe against the guest, which makes no call while another runs, not against another process of this machine that
 * changes the root at the same time. Node opens by path only, so a directory of the root that such a process replaces by a link, between the
 * host's walk and its use of the path, is followed. Let nothing but hosts of this kind write to a root while a guest runs in it. A hard link in
 * the root to a file outside it, which only the embedder can make, is that file.
 */
export function nodeHost(options: NodeHostOptions = {}): NodeHost {
  const { root, ownersFile, fileIdentity, stdin = 0, stdout = 1, stderr = 2, tcp = [], udp = [], unixSockets = {} } = options;
  // A port Node refuses would throw from inside a call of the guest: a route is checked when it is given.
  for (const [option, list] of [['tcp', tcp], ['udp', udp]] as const) {
    for (const { port, to = {} } of list) {
      for (const p of [port, to.port]) if (p !== undefined && !(Number.isInteger(p) && p >= 1 && p <= 65535)) throw new TypeError(`${option}: ${p} is not a port`);
    }
  }
  const datagramRoutes = new Map<string, NonNullable<NetworkRoute['to']>>(udp.map(({ address, port, to = {} }) => {
    if (to.host !== undefined && !net.isIP(to.host)) throw new TypeError(`udp: ${to.host} is not an IP address`);
    return [`${hex(addressBytes(address))}:${port ?? '*'}`, to];
  }));
  // A source of this machine's network as the endpoints remember it: the bytes of its address and its port. Null for one no guest was sent to
  // (an address in a form addressBytes does not take was never a destination).
  const sourceKey = (address: string, port: number): string | null => {
    try {
      // The dual-stack socket of node:dgram reports an IPv4 source as ::ffff:a.b.c.d, and a route may name its destination so: both are the IPv4 address.
      return `${hex(addressBytes(address.replace(/%.*$/, '').replace(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/i, '$1')))}:${port}`;
    } catch {
      return null;
    }
  };
  const routes = new Map<string, NonNullable<NetworkRoute['to']>>(tcp.map(({ address, port, to = {} }) => [`${hex(addressBytes(address))}:${port ?? '*'}`, to]));
  // The paths the guest may connect to as local sockets of the embedder (host.h, ARMU_HOST_STREAM_UNIX), by the absolute path the guest names.
  const unixRoutes = new Map(Object.entries(unixSockets));
  const realRoot = root === undefined ? undefined : fs.realpathSync(root);
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  // One entry per open host fd:
  //   { osfd, pos, append }   a file. pos is the tracked position (Node has no lseek), or null to use the position of the OS descriptor (streams).
  //                      A file opened to append writes at its end whatever pos is, and pos is the end after the write.
  //   { bytes, pos }     input from memory.
  //   { sink }           output to a function.
  //   { dir, names, osfd, dev, ino, entries, index }   a directory: its path when it was opened, the names of that path below the root, its
  //                      descriptor (undefined where the system opens none for a directory) and its identity. entries is read at the first readdir.
  //   { socket, made, error, pending, ended, full }   a connection outside the run: error is the errno it failed with, or 0.
  //   { endpoint: { sockets, queue, names } }   an endpoint for datagrams: the socket of node:dgram of each family it has sent with, the
  //                      datagrams that arrived, and the name the guest gave each source it has sent to.
  const open = new Map<number, OpenFile>();
  // An open descriptor pins the inode, even when utimens moves its birth time or a mapping outlives the guest descriptor.
  const identities = new Map<string, FileIdentity>();
  function defaultFileIdentity(st: fs.BigIntStats): FileIdentity | undefined {
    if (fileIdentity !== undefined) return undefined;
    const key = `${st.dev}:${st.ino}`;
    let held = identities.get(key);
    if (!held) {
      const digest = createHash('sha256').update(`${key}:${st.birthtimeNs}`).digest();
      held = { key, value: 1n + (digest.readBigUInt64LE(0) % 0xffff_ffff_ffff_fffen), handles: 0 };
      identities.set(key, held);
    }
    held.handles++;
    return held;
  }
  const inside = (p: string): boolean => p === realRoot || p.startsWith(realRoot!.endsWith(path.sep) ? realRoot! : realRoot + path.sep);
  // The owners file, read again when it has changed, so that a second host over the directory sees what the first one wrote. Undefined: kept in memory.
  const ownersPath = realRoot === undefined ? undefined : ownersFile !== undefined ? path.resolve(ownersFile)
    : path.dirname(realRoot) === realRoot ? undefined : realRoot + OWNERS_SUFFIX;
  if (ownersFile !== undefined && realRoot !== undefined && inside(path.join(fs.realpathSync(path.dirname(ownersPath!)), path.basename(ownersPath!)))) {
    throw new TypeError('ownersFile: the owners file must not be a file of the root, where the guest could write it');
  }
  let ownersCache: { sig: string | null; map: Owners } = { sig: null, map: {} };
  const ownerKey = (st: StatFields): string => `${st.ino}:${st.birthtimeNs}`;   // the birth time tells a file from an earlier one whose inode number was reused
  function ownersMap(): Owners {
    if (ownersPath === undefined) return ownersCache.map;
    const st = fs.lstatSync(ownersPath, { bigint: true, throwIfNoEntry: false });
    const sig = st ? `${st.ino}:${st.size}:${st.mtimeNs}` : null;
    if (sig === ownersCache.sig) return ownersCache.map;
    // The file is the host's own: one that is no file, or does not read as what the host writes, is a failure of this machine, not an errno of the guest.
    let map: Owners | null = {};
    if (st) {
      if (!st.isFile()) throw new HostError('the owners file of the root is not a regular file');
      try {
        map = JSON.parse(fs.readFileSync(ownersPath, 'utf8'));
      } catch (e) {
        if (!(e instanceof SyntaxError)) throw e;
        map = null;
      }
      if (map === null || typeof map !== 'object' || Array.isArray(map)) throw new HostError('the owners file of the root does not hold what a host writes there');
    }
    ownersCache = { sig, map };
    return map;
  }
  let nextFd = 3;
  // What wait() waits for: the streams count their events here, and a wait is over when the count has moved since the last one.
  let changes = 0, seen = 0;
  const waiters = new Set<() => void>();
  const changed = () => {
    changes++;
    for (const resolve of [...waiters]) resolve();
  };
  // A ReadableStream given as stdin: the host holds a reader and asks it for one chunk at a time, when the guest has found nothing to read. The
  // stream is the embedder's: the host never cancels it, and gives the lock back (release).
  const reading = (s: ReadableStream<Uint8Array>): OpenFile => ({ reader: s.getReader(), pending: null, ended: false, error: 0, asked: false, released: false });
  const fill = (f: OpenFile): void => {
    if (f.asked || f.ended || f.released) return;
    f.asked = true;
    f.reader!.read().then(({ done, value }) => {
      f.asked = false;
      if (f.released) return;
      if (done) f.ended = true;
      else if (ArrayBuffer.isView(value)) {
        if (value.byteLength === 0) return fill(f);
        f.pending = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      } else {
        f.ended = true;
        f.error = ERRNO.EIO;   // a chunk that is no bytes is a failure of the stream
      }
      changed();
    }, () => {
      f.asked = false;
      if (f.released) return;
      f.ended = true;
      f.error = ERRNO.EIO;
      changed();
    });
  };
  // A WritableStream given as stdout or stderr: the host holds a writer and writes a copy of each chunk. It is full while the stream's queue holds its
  // high-water mark, and the guest waits for "ready".
  const writing = (s: WritableStream<Uint8Array>): OpenFile => {
    const f: OpenFile = { writer: s.getWriter(), full: false, failed: false, released: false };
    f.fail = () => {
      if (f.released) return;
      f.failed = true;
      changed();
    };
    f.writer!.closed.catch(f.fail);
    return f;
  };
  const stream = (s: number | Uint8Array | ((chunk: Uint8Array) => void) | ReadableStream<Uint8Array> | WritableStream<Uint8Array>, fd: number): OpenFile => {
    if (typeof s === 'number') return { osfd: s, pos: null, inherited: true };
    if (typeof s === 'function') return { sink: s };
    if (typeof (s as ReadableStream<Uint8Array>)?.getReader === 'function' || typeof (s as WritableStream<Uint8Array>)?.getWriter === 'function') {
      if ((fd === 0) !== (typeof (s as ReadableStream<Uint8Array>).getReader === 'function')) throw new TypeError(`${['stdin', 'stdout', 'stderr'][fd]} is ${fd === 0 ? 'a WritableStream' : 'a ReadableStream'}`);
      return fd === 0 ? reading(s as ReadableStream<Uint8Array>) : writing(s as WritableStream<Uint8Array>);
    }
    if (fd !== 0 || !(s instanceof Uint8Array)) throw new TypeError(fd === 0 ? 'stdin is a descriptor, a Uint8Array or a ReadableStream' : `${['stdin', 'stdout', 'stderr'][fd]} is a descriptor, a function or a WritableStream`);
    return { bytes: s, pos: 0 };
  };
  [stdin, stdout, stderr].forEach((s, fd) => open.set(fd, stream(s, fd)));
  // Whether the stream has bytes for a read now. A host stream asks for its next chunk when it has none.
  const pull = (f: OpenFile): boolean => {
    if (!f.pending?.length) {
      if (f.reader) {
        f.pending = null;
        fill(f);
      } else {
        const chunk = f.socket!.read();
        f.pending = chunk === null ? null : typeof chunk === 'string' ? Buffer.from(chunk) : chunk;
      }
    }
    return Boolean(f.pending?.length);
  };

  function putStat(out: Uint8Array, st: StatFields): number {
    const v = new DataView(out.buffer, out.byteOffset, 64);
    v.setBigUint64(0, BigInt(st.ino), true);
    v.setBigUint64(8, BigInt(st.size), true);
    v.setBigInt64(32, st.ctimeNs, true);
    // A symbolic link of Linux has every permission bit, whatever this machine keeps for it.
    const mode = Number(st.mode);
    const kept = ownersMap()[ownerKey(st)];
    const [atimeNs, mtimeNs] = shownTimes(st, kept);
    v.setBigInt64(16, atimeNs, true);
    v.setBigInt64(24, mtimeNs, true);
    v.setUint32(40, (mode & S_IFMT) === S_IFLNK ? S_IFLNK | 0o777 : kept?.[2] == null ? mode : (mode & ~0o7000) | kept[2], true);
    v.setUint32(44, Number(st.nlink), true);
    const [uid, gid] = kept ?? defaultOwner(st);
    v.setUint32(48, uid, true);
    v.setUint32(52, gid, true);
    v.setBigUint64(56, 0n, true);
    return 0;
  }
  // The access and modification times of a file as the guest sees them: the number utimens was given, for as long as the file system still holds
  // the time it stored for that number (see utimens), and the file system's own after something else moved it.
  function shownTimes(st: StatFields, kept: Owner | undefined): [bigint, bigint] {
    const t = kept?.[3];
    const shown = (k: number, own: bigint): bigint => (t?.[k] != null && BigInt(t[k + 1]!) === own ? BigInt(t[k]!) : own);
    return [shown(0, st.atimeNs), shown(2, st.mtimeNs)];
  }
  // The errno of a change to a path the overlay holds: the path below a device names nothing, and a device or /dev is not the host's to change.
  const refused = (c: Claim): number => (c.below ? dev.ENOTDIR : dev.EPERM);

  // The names of the directories, from the root down, that the walks since the last host call other than stat and readlink found to be directories and
  // not links (see walk).
  const known: string[] = [];

  // Where a guest path leads on this machine, or a negated errno: { full, st, names }. full is a path below the root none of whose components was a
  // link when it was walked, names are its components below the root, and st is the lstat of full, or null when the last component does not exist
  // (its directory does). follow tells whether a link that is the last component is followed, as every link before it is.
  // This is the one way from a guest path to a path of this machine. The system never follows a link for the guest: the walk reads each one and goes
  // on from its target as a process whose root directory is the root would, an absolute target from the root, ".." at the root to the root. So no
  // target, dangling or not, names a file outside the root, and what a call then does with full, it does without following a link (opens refuse one).
  // What is left is a race with another process of this machine: Node opens by path only, so a component that such a process replaces by a link
  // between the walk and the use is followed by the system. The guest cannot do that: it runs no call of the host while another is running.
  // The layer's walk asks for each directory of a path in turn, and a walk from the root each time would cost the square of the depth per host call. So
  // a walk passes without an lstat through the directories (not links) the walks before it found, as long as only stat and readlink were called since:
  // every other host call forgets them (see the end of nodeHost), so the guest cannot change one. The race above then also spans those calls.
  // The walk of a guest path also applies the overlay of devices.ts, to the path the links lead to: when it reaches one the overlay holds, the answer
  // is { claimed } (what claim of devices.ts says) in place of { full, st, names }.
  function locate(guestPath: Uint8Array, follow: boolean): Found | number {
    const text = decoder.decode(guestPath.slice());
    if (text.includes('\0')) return -ERRNO.EINVAL;   // no path of Linux holds one, and Node would throw
    return walk(text.split('/'), follow, true);
  }
  function walk(todo: string[], follow: boolean, overlay = false): Found | number {
    if (realRoot === undefined) {
      // No files: only the overlay can answer.
      todo = todo.slice();
      const above: string[] = [];
      while (todo.length) {
        const part = todo.shift();
        if (part === '..') { above.pop(); continue; }
        if (part === '' || part === '.') continue;
        if (!overlay) return -ERRNO.ENOENT;
        const held = dev.reach(`/${[...above, part].join('/')}`, false, todo);
        if (held?.up) continue;
        if (held?.absent || !held) return -ERRNO.ENOENT;
        return { claimed: held };
      }
      return -ERRNO.ENOENT;
    }
    // fulls[k] is the path of this machine of names[0..k) and guests[k] its guest path; both grow by one name at a time, so that a step costs the
    // length of a name and not of the path. names is always the start of known.
    const names: string[] = [], fulls = [realRoot], guests = [''];
    const sep = realRoot.endsWith(path.sep) ? '' : path.sep;
    let i = 0, end = lastName(todo);
    const remember = (part: string): void => {
      if (known[names.length] !== part) { known.length = names.length; known.push(part); }
    };
    const down = (part: string): void => {
      remember(part);
      fulls.push(`${names.length === 0 ? realRoot + sep : fulls[names.length] + path.sep}${part}`);
      guests.push(`${guests[names.length]}/${part}`);
      names.push(part);
    };
    for (let links = 0; ;) {
      if (i === todo.length) {
        const full = fulls[names.length];
        return { full, st: fs.lstatSync(full, { bigint: true }), names };
      }
      const part = todo[i++];
      if (part === '' || part === '.') continue;
      if (part === '..') {
        if (names.length > 0) { names.pop(); fulls.pop(); guests.pop(); }
        continue;
      }
      const last = i >= end;
      // The overlay claims only paths under /dev (claim of devices.ts): it is asked only there.
      const overlaid = overlay && (names.length === 0 ? part === 'dev' : names[0] === 'dev');
      if (!last && known[names.length] === part) {
        if (overlaid) {
          const held = dev.reach(`${guests[names.length]}/${part}`, true, todo, i);
          if (held?.up) continue;
          if (held?.absent) return -ERRNO.ENOENT;
          if (held) return { claimed: held };
        }
        down(part);
        continue;
      }
      const full = `${names.length === 0 ? realRoot + sep : fulls[names.length] + path.sep}${part}`;
      const st = fs.lstatSync(full, { bigint: true, throwIfNoEntry: false });
      if (st?.isSymbolicLink() && (follow || !last)) {
        // A link /dev of the root holds the devices as a mount there would: the overlay is asked about the text, since the link leads elsewhere.
        const held = overlay && names.length === 0 && part === 'dev' ? dev.reach('/dev', false, todo, i) : null;
        if (held?.up) continue;
        if (held?.absent) return -ERRNO.ENOENT;
        if (held) return { claimed: held };
        if (++links > MAX_LINKS) return -ERRNO.ELOOP;
        const target = fs.readlinkSync(full);
        if (target === '') return -ERRNO.ENOENT;
        if (target.startsWith('/')) { names.length = 0; fulls.length = 1; guests.length = 1; }
        todo = target.split('/').concat(todo.slice(i));
        i = 0;
        end = lastName(todo);
        continue;
      }
      if (overlaid) {
        const held = dev.reach(`${guests[names.length]}/${part}`, st?.isDirectory() === true, todo, i);
        if (held?.up) continue;
        if (held?.absent) return -ERRNO.ENOENT;
        if (held) return { claimed: held };
      }
      if (!st) return last ? { full, st: null, names: [...names, part] } : -ERRNO.ENOENT;
      if (last) {
        if (st.isDirectory()) remember(part);   // the next step of the layer's walk goes on from it
        return { full, st, names: [...names, part] };
      }
      if (!st.isDirectory()) return -ERRNO.ENOTDIR;
      down(part);
    }
  }
  // The index past the last component of todo that is not "" or ".": the components from there on name nothing more.
  function lastName(todo: string[]): number {
    let k = todo.length;
    while (k > 0 && (todo[k - 1] === '' || todo[k - 1] === '.')) k--;
    return k;
  }
  // The path of an open directory, if that path still names the directory that was opened: a listing has to go by path (Node lists none by descriptor),
  // and the name may since have gone to another directory, or to a link. Null then, as for a directory that was removed.
  function dirPath(f: OpenFile): string | null {
    const now = walk(f.names!, false);
    return typeof now !== 'number' && now.full === f.dir && now.st?.isDirectory() && now.st.dev === f.dev && now.st.ino === f.ino ? f.dir! : null;
  }
  const defaultOwner = (st: StatFields): [number, number] => [Number(st.uid) === MY_UID ? 0 : Number(st.uid), Number(st.gid) === MY_GID ? 0 : Number(st.gid)];

  // Lets go of what an open host fd holds on this machine. A descriptor the embedder gave (a standard stream) stays open: it is the embedder's.
  function release(f: OpenFile): void {
    if (f.identity && --f.identity.handles === 0) identities.delete(f.identity.key);
    if (f.osfd !== undefined && !f.inherited) fs.closeSync(f.osfd);
    for (const held of [f.reader, f.writer]) {
      if (!held) continue;
      f.released = true;
      try {
        held.releaseLock();
      } catch {
        // A lock the embedder's stream no longer holds has nothing to give back.
      }
    }
    if (f.socket) {
      // What was written goes out, then the end; what happens after the close is nobody's to hear.
      for (const [event, listener] of f.listeners!) f.socket.off(event, listener);
      f.socket.on('error', () => {});
      if (f.socket.destroySoon) f.socket.destroySoon();
      else if (f.socket.writableFinished || f.socket.destroyed)f.socket.destroy();
      else {
        f.socket.once('finish', () => f.socket!.destroy());
        f.socket.end();
      }
    }
    for (const socket of f.endpoint?.sockets.values() ?? []) {
      // Only the host's own listener goes: a socket that has sent in this turn of the event loop is not bound yet, and Node closes it from the listeners
      // it keeps for the end of the binding. Without them the socket would stay open and keep the process alive.
      socket.removeAllListeners('message');
      socket.close();
    }
  }

  // chown keeps the owner in the owners file (see nodeHost): the file system's own owner is not the guest's to change.
  function setOwner(st: fs.BigIntStats, uid: number, gid: number): number {
    const map = { ...ownersMap() }, was = map[ownerKey(st)];
    const [u, g, ...rest] = was ?? defaultOwner(st);
    const next: Owner = [uid === ID_KEEP ? u : uid, gid === ID_KEEP ? g : gid, ...rest];
    // A file that has no entry and is given the owner it shows without one needs none: a run that changes no owner writes no owners file.
    if (was === undefined && next[0] === u && next[1] === g) return 0;
    map[ownerKey(st)] = next;
    return writeOwners(map);
  }
  // chmod keeps the set-user-id, set-group-id and sticky bits next to the owner (see nodeHost). A file that never had them and is given none needs no entry.
  function setSpecial(st: fs.BigIntStats, mode: number): number {
    const special = mode & 0o7000, key = ownerKey(st), map = { ...ownersMap() };
    if (special === 0 && map[key]?.[2] == null) return 0;
    const [u, g, , times] = map[key] ?? defaultOwner(st);
    map[key] = times === undefined ? [u, g, special] : [u, g, special, times];
    return writeOwners(map);
  }
  // The entry first, so that when it cannot be kept the mode has not changed; and when the file system then refuses the change, the entry goes back to what it
  // was, so that no special bit shows that was never set.
  function setSpecialThen(st: fs.BigIntStats, mode: number, apply: () => void): number {
    const before = ownersMap();
    const kept = setSpecial(st, mode);
    try {
      apply();
    } catch (e) {
      if (ownersMap() !== before) writeOwners(before);
      throw e;
    }
    return kept;
  }
  function writeOwners(map: Owners): number {
    if (realRoot === undefined) return -ERRNO.EPERM;
    if (ownersPath === undefined) {
      ownersCache = { sig: null, map };
      return 0;
    }
    // A name nobody can have made before, created only if it is not there ("wx" follows no link), then moved over the file: whole or not at all.
    const tmp = `${ownersPath}.${randomBytes(8).toString('hex')}`;
    // A failure here is the host's own bookkeeping, not an answer of the guest's file system: it ends the run by name, like a broken file on read.
    try {
      fs.writeFileSync(tmp, JSON.stringify(map), { flag: 'wx', mode: 0o600 });
      fs.renameSync(tmp, ownersPath);
    } catch (e) {
      fs.rmSync(tmp, { force: true });
      throw new HostError(`the owners file of the root cannot be written (${(e as NodeError)?.code ?? 'error'})`);
    }
    return 0;
  }

  const host = {
    ...streamChoices(options),
    read: (fd, bytes) => errnoOf(() => {
      const f = open.get(fd);
      if (!f || f.sink || f.writer || f.endpoint) return -ERRNO.EBADF;
      if (f.dir || f.vdir) return -ERRNO.EISDIR;
      if (f.device) return dev.read(f as DeviceHandle, bytes, randomFillSync) ?? -ERRNO.EBADF;
      if (f.reader || f.socket) {
        // The bytes that arrived before a failure come first, then its errno.
        if (!pull(f)) return f.error ? -f.error : f.ended ? 0 : -ERRNO.EAGAIN;
        const n = Math.min(bytes.length, f.pending!.length);
        bytes.set(f.pending!.subarray(0, n));
        f.pending = f.pending!.subarray(n);
        return n;
      }
      if (f.bytes) {
        const n = Math.min(bytes.length, f.bytes.length - (f.pos as number));
        bytes.set(f.bytes.subarray(f.pos as number, (f.pos as number) + n));
        (f.pos as number) += n;
        return n;
      }
      let n;
      try {
        n = fs.readSync(f.osfd!, bytes, 0, bytes.length, f.pos as bigint | null);
      } catch (e) {
        if ((e as NodeError).code !== 'EOF') throw e;   // a closed pipe on Windows
        n = 0;
      }
      if (f.pos !== null) (f.pos as bigint) += BigInt(n);
      return n;
    }),
    write: (fd, bytes) => errnoOf(() => {
      const f = open.get(fd);
      if (!f || f.bytes || f.reader || f.dir || f.vdir || f.endpoint) return -ERRNO.EBADF;
      if (f.device) return dev.write(f as DeviceHandle, bytes) ?? -ERRNO.EBADF;
      if (f.socket) {
        if (f.error) return -f.error;
        if (!f.made || f.full) return -ERRNO.EAGAIN;
        f.full = !f.socket.write(Buffer.from(bytes));   // a copy: the stream keeps the chunk after the call
        return bytes.length;
      }
      if (f.writer) {
        if (f.failed) return -ERRNO.EPIPE;
        if (f.full) return -ERRNO.EAGAIN;
        f.writer.write(bytes.slice()).catch(f.fail);   // a copy: the stream keeps the chunk after the call
        if (f.writer.desiredSize === null) f.failed = true;
        else if (f.writer.desiredSize <= 0) {
          f.full = true;
          f.writer.ready.then(() => { f.full = false; changed(); }, f.fail);
        }
        return bytes.length;
      }
      if (f.sink) {
        f.sink(bytes);
        return bytes.length;
      }
      // Past 2^53 the position is not a safe Number, so Node would write at the OS position instead: refuse as a file system does past its maximum size.
      if (!f.append && f.pos !== null && (f.pos as bigint) > BigInt(Number.MAX_SAFE_INTEGER)) return -ERRNO.EFBIG;
      for (;;) {
        try {
          // writeSync takes a position only as a Number, and writes at the position of the OS descriptor for anything else.
          const n = fs.writeSync(f.osfd!, bytes, 0, bytes.length, f.pos === null || f.append ? null : Number(f.pos));
          if (f.append) f.pos = fs.fstatSync(f.osfd!, { bigint: true }).size;
          else if (f.pos !== null) (f.pos as bigint) += BigInt(n);
          return n;
        } catch (e) {
          if ((e as NodeError).code !== 'EAGAIN') throw e;
          // A full non-blocking pipe of the embedder's: the layer waits (host.h allows "not now" from fd 1 and 2, and poll() says when it is writable again), so
          // a reader that has stopped does not pin this thread, and the abort signal and the timers of the embedder still run.
          if (f.pos === null) return -ERRNO.EAGAIN;
        }
      }
    }),
    seek: (fd, offset, whence) => BigInt(errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.device) return 0;   // a device answers 0 to every seek and moves nothing
      if (f.dir || f.vdir) {
        if (offset !== 0n || whence !== 0) return -ERRNO.EINVAL;
        f.entries = null;
        f.index = 0;
        return 0;
      }
      if (f.osfd === undefined || f.pos === null) return -ERRNO.ESPIPE;
      const next = offset + (whence === 0 ? 0n : whence === 1 ? (f.pos as bigint) : fs.fstatSync(f.osfd, { bigint: true }).size);
      if (whence > 2 || next < 0n || next > MAX_OFFSET) return -ERRNO.EINVAL;   // past the largest offset a sum would wrap into a negative number, which is no position
      f.pos = next;
      return next;
    })),
    close: (fd) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      open.delete(fd);
      release(f);
      return 0;
    }),
    // Not a function of the table (`Host`): closes what the host still holds for a run that is over.
    [Symbol.dispose](): void { this.dispose(); },
    dispose() {
      for (const [fd, f] of [...open]) {
        open.delete(fd);
        try {
          release(f);
        } catch {
          // A descriptor this machine fails to close is not the embedder's to handle: the rest is still let go of.
        }
      }
      for (const resolve of [...waiters]) resolve();
    },
    open: (guestPath, flags, mode) => errnoOf(() => {
      // An exclusive creation fails at a link, wherever the link leads (open(2), O_EXCL), so the link is not followed for it.
      const exclusive = Boolean(flags & O_CREAT && flags & O_EXCL);
      const at = locate(guestPath, !(flags & O_NOFOLLOW) && !exclusive);
      if (typeof at === 'number') return at;
      const c = at.claimed;
      if (c?.below) return -ERRNO.ENOTDIR;
      if (c?.device) {
        const h = dev.open(c.device, flags);
        if (typeof h === 'number') return h;
        open.set(nextFd, h);
        return nextFd++;
      }
      if (c?.vdir) {
        if (flags & O_CREAT && flags & O_EXCL) return -ERRNO.EEXIST;
        if ((flags & O_ACCMODE) !== O_RDONLY || flags & (O_CREAT | O_TRUNC)) return -ERRNO.EISDIR;
        open.set(nextFd, { vdir: true, index: 0 });
        return nextFd++;
      }
      const { full, st } = at as Located;
      if (st && exclusive) return -ERRNO.EEXIST;
      if (st?.isSymbolicLink()) return -ERRNO.ELOOP;   // only reached with O_NOFOLLOW
      // A FIFO, a socket or a device node of this machine is no file of the guest's: a FIFO would wait for a writer, a device would be this machine's.
      if (st && !st.isFile() && !st.isDirectory()) return -ERRNO.ENXIO;
      if (st?.isDirectory()) {
        if ((flags & O_ACCMODE) !== O_RDONLY || flags & (O_CREAT | O_TRUNC)) return -ERRNO.EISDIR;
        const osfd = OS_DIRECTORY === undefined ? undefined : fs.openSync(full, OS_DIRECTORY);
        const held = osfd === undefined ? st : fs.fstatSync(osfd, { bigint: true });
        open.set(nextFd, { dir: full, names: at.names, osfd, dev: held.dev, ino: held.ino, entries: null, index: 0,
          identity: osfd === undefined ? undefined : defaultFileIdentity(held) });
        return nextFd++;
      }
      if (flags & O_DIRECTORY) return st ? -ERRNO.ENOTDIR : -ERRNO.ENOENT;
      const k = fs.constants;
      const osFlags = ((flags & O_ACCMODE) === O_RDWR ? k.O_RDWR : (flags & O_ACCMODE) === O_WRONLY ? k.O_WRONLY : k.O_RDONLY) |
        (flags & O_CREAT ? k.O_CREAT : 0) | (flags & O_EXCL ? k.O_EXCL : 0) | (flags & O_TRUNC ? k.O_TRUNC : 0) | (flags & O_APPEND ? k.O_APPEND : 0) | OS_NOFOLLOW;
      const osfd = fs.openSync(full, osFlags | OS_NONBLOCK, mode);
      try {
        // What the walk saw may have been replaced since by a file of another kind: the descriptor tells.
        const held = fs.fstatSync(osfd, { bigint: true });
        if (!held.isFile()) throw Object.assign(new Error('not a regular file'), { code: 'ENXIO' });
        if (!st && flags & O_CREAT) fs.fchmodSync(osfd, mode);   // the bits the layer asked for, whatever the umask of this process is
        open.set(nextFd, { osfd, pos: 0n, append: Boolean(flags & O_APPEND), identity: defaultFileIdentity(held) });
      } catch (e) {
        // The open failed as a whole: the descriptor is closed and the file that this call made is not left, as the guest was told that nothing was made.
        fs.closeSync(osfd);
        if (!st && flags & O_CREAT) fs.rmSync(full, { force: true });
        throw e;
      }
      return nextFd++;
    }),
    stat: (guestPath, flags, out) => errnoOf(() => {
      const at = locate(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (typeof at === 'number') return at;
      if (at.claimed) return at.claimed.below ? -ERRNO.ENOTDIR : dev.putStat(out, at.claimed);
      return at.st ? putStat(out, at.st) : -ERRNO.ENOENT;
    }),
    fstat: (fd, out) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.device) return dev.putStat(out, { device: f.device });
      if (f.vdir) return dev.putStat(out, { vdir: true });
      if (f.dir && f.osfd === undefined) {
        const still = dirPath(f);
        return still === null ? -ERRNO.ENOENT : putStat(out, fs.lstatSync(still, { bigint: true }));
      }
      if (f.osfd === undefined) return putStat(out, STREAM_STAT);
      const st = fs.fstatSync(f.osfd, { bigint: true });
      if (!f.inherited && (st.isFile() || st.isDirectory()) && out.byteLength >= 72) {
        const identity = fileIdentity === undefined ? f.identity?.value : fileIdentity(f.osfd);
        if (identity !== undefined && (typeof identity !== 'bigint' || identity <= 0n || identity >= 0xffff_ffff_ffff_ffffn)) {
          throw new HostError('fileIdentity must return a bigint from 1 through 2^64 - 2, or undefined');
        }
        new DataView(out.buffer, out.byteOffset).setBigUint64(64, identity ?? 0n, true);
      }
      // A socket of this process given as a standard stream is a pipe to the guest. The guest holds no socket of this host: a program that finds a socket and asks
      // its name (libuv in a Node guest does) gets no answer, and that Node then writes its console output nowhere. A FIFO it writes to.
      return putStat(out, st.isSocket() ? { ...st, mode: (st.mode & ~BigInt(S_IFMT)) | BigInt(S_IFIFO) } : st);
    }),
    readdir: (fd, bytes) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.vdir) {
        const r = dev.listing(bytes, f.index!);
        f.index = r.index;
        return r.used;
      }
      if (!f.dir) return -ERRNO.ENOTDIR;
      const dir = dirPath(f);
      if (dir === null) return -ERRNO.ENOENT;
      const isDev = f.names!.length === 1 && String(f.names![0]) === 'dev';
      if (!f.entries) {
        f.entries = isDev ? dev.namedWithDevices(fs.readdirSync(dir)) : fs.readdirSync(dir);
        f.index = 0;
      }
      const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
      let used = 0;
      for (; f.index! < f.entries.length; f.index!++) {
        const name = encoder.encode(f.entries[f.index!]);
        const st = (isDev ? dev.listedDevice(f.entries[f.index!]) : null) ?? fs.lstatSync(path.join(dir, f.entries[f.index!]), { bigint: true, throwIfNoEntry: false });
        if (!st) continue;   // removed since the directory was read
        if (used + 11 + name.length > bytes.length) return used || -ERRNO.EINVAL;
        v.setBigUint64(used, st.ino, true);
        v.setUint16(used + 8, name.length, true);
        v.setUint8(used + 10, Number(st.mode >> 12n) & 15);
        bytes.set(name, used + 11);
        used += 11 + name.length;
      }
      return used;
    }),
    mkdir: (guestPath, mode) => errnoOf(() => {
      const at = locate(guestPath, false);
      if (typeof at === 'number') return at;
      if (at.claimed) return at.claimed.below ? dev.ENOTDIR : dev.EEXIST;
      if (at.st) return -ERRNO.EEXIST;
      fs.mkdirSync(at.full, mode);
      fs.chmodSync(at.full, mode);   // the bits the layer asked for, whatever the umask of this process is
      return 0;
    }),
    unlink: (guestPath, flags) => errnoOf(() => {
      const at = locate(guestPath, false);
      if (typeof at === 'number') return at;
      if (flags & AT_REMOVEDIR && decoder.decode(guestPath.slice()) === '/dev') return dev.EBUSY;   // it holds the devices
      if (at.claimed) return refused(at.claimed);
      const { full, st } = at;
      if (!st) return -ERRNO.ENOENT;
      if (at.names.length === 0) return -ERRNO.EBUSY;   // the root is not the guest's to remove
      if (st.isDirectory() !== Boolean(flags & AT_REMOVEDIR)) return st.isDirectory() ? -ERRNO.EISDIR : -ERRNO.ENOTDIR;
      if (st.isDirectory()) fs.rmdirSync(full);
      else fs.unlinkSync(full);
      return 0;
    }),
    rename: (fromPath, toPath) => errnoOf(() => {
      const isDev = (p: Uint8Array) => decoder.decode(p.slice()) === '/dev';
      const from = locate(fromPath, false), to = locate(toPath, false);
      if (typeof from === 'number') return from;
      // /dev holds the devices. A missing source is answered first.
      if (isDev(fromPath) || isDev(toPath)) return isDev(fromPath) || from.claimed || from.st ? dev.EBUSY : -ERRNO.ENOENT;
      if (typeof to === 'number') return to;
      if (from.claimed ?? to.claimed) return refused((from.claimed ?? to.claimed)!);
      if (!from.st) return -ERRNO.ENOENT;
      if (from.names.length === 0 || to.names.length === 0) return -ERRNO.EBUSY;   // the root is not the guest's to move or to replace
      fs.renameSync(from.full, to.full);
      return 0;
    }),
    utimens: (guestPath, flags, atimeNs, mtimeNs) => errnoOf(() => {
      const at = locate(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (typeof at === 'number') return at;
      if (at.claimed) return refused(at.claimed);
      const { full, st } = at;
      if (!st) return -ERRNO.ENOENT;
      // Node sets a time from seconds in a double, which hold no nanoseconds, and takes a negative number as the time now. So the file system gets
      // the nearest time it can be given, and when what it then holds is not the number asked, the number is kept beside the owner with the time
      // the file system holds for it: stat reports the number until the file system's time moves again (shownTimes).
      const before = ownersMap(), key = ownerKey(st), was = before[key];
      const shown = shownTimes(st, was);
      const want = [atimeNs === TIME_OMIT ? shown[0] : atimeNs, mtimeNs === TIME_OMIT ? shown[1] : mtimeNs];
      fs.lutimesSync(full, Number(want[0]) / 1e9, Number(want[1]) / 1e9);   // full is the file itself: the links are walked already
      const now = fs.lstatSync(full, { bigint: true });
      const held = [now.atimeNs, now.mtimeNs];
      const times = held[0] === want[0] && held[1] === want[1] ? undefined
        : [0, 1].flatMap((k) => (held[k] === want[k] ? [null, null] : [String(want[k]), String(held[k])]));
      // A time before the birth time moves the birth time on some file systems (macOS), and with it the key of the file: what is kept for the file
      // goes to the new key.
      const moved = ownerKey(now);
      if (moved === key && times === undefined && was?.[3] === undefined) return 0;
      const map = { ...before };
      delete map[key];
      const [u, g, special] = was ?? defaultOwner(st);
      if (times !== undefined) map[moved] = [u, g, special ?? null, times];
      else if (special != null) map[moved] = [u, g, special];
      else if (was !== undefined) map[moved] = [u, g];
      return writeOwners(map);
    }),
    readlink: (guestPath, bytes) => errnoOf(() => {
      const at = locate(guestPath, false);
      if (typeof at === 'number') return at;
      if (at.claimed) return at.claimed.below ? dev.ENOTDIR : -ERRNO.EINVAL;
      if (!at.st) return -ERRNO.ENOENT;
      if (!at.st.isSymbolicLink()) return -ERRNO.EINVAL;
      const target = encoder.encode(fs.readlinkSync(at.full));
      const n = Math.min(target.length, bytes.length);
      bytes.set(target.subarray(0, n));
      return n;
    }),
    chmod: (guestPath, flags, mode) => errnoOf(() => {
      const at = locate(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (typeof at === 'number') return at;
      if (at.claimed) return refused(at.claimed);
      if (!at.st) return -ERRNO.ENOENT;
      if (at.st.isSymbolicLink()) return -ERRNO.EPERM;   // only reached with the flag: a link keeps 0777
      return setSpecialThen(at.st, mode, () => fs.chmodSync(at.full, mode & 0o7777));
    }),
    fchmod: (fd, mode) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.dir && f.osfd === undefined) {
        const still = dirPath(f);
        if (still === null) return -ERRNO.ENOENT;
        return setSpecialThen(fs.lstatSync(still, { bigint: true }), mode, () => fs.chmodSync(still, mode & 0o7777));
      }
      if (f.osfd === undefined || f.inherited) return -ERRNO.EPERM;   // a standard stream or a device
      return setSpecialThen(fs.fstatSync(f.osfd, { bigint: true }), mode, () => fs.fchmodSync(f.osfd!, mode & 0o7777));
    }),
    chown: (guestPath, flags, uid, gid) => errnoOf(() => {
      const at = locate(guestPath, !(flags & AT_SYMLINK_NOFOLLOW));
      if (typeof at === 'number') return at;
      if (at.claimed) return refused(at.claimed);
      return at.st ? setOwner(at.st, uid, gid) : -ERRNO.ENOENT;
    }),
    fchown: (fd, uid, gid) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.dir && f.osfd === undefined) {
        const still = dirPath(f);
        return still === null ? -ERRNO.ENOENT : setOwner(fs.lstatSync(still, { bigint: true }), uid, gid);
      }
      if (f.osfd === undefined || f.inherited) return -ERRNO.EPERM;
      return setOwner(fs.fstatSync(f.osfd, { bigint: true }), uid, gid);
    }),
    symlink: (target, guestPath) => errnoOf(() => {
      const at = locate(guestPath, false);
      if (typeof at === 'number') return at;
      if (at.claimed) return at.claimed.below ? dev.ENOTDIR : dev.EEXIST;
      if (at.st) return -ERRNO.EEXIST;
      fs.symlinkSync(decoder.decode(target.slice()), at.full);
      return 0;
    }),
    link: (fromPath, toPath) => errnoOf(() => {
      const from = locate(fromPath, false), to = locate(toPath, false);
      if (typeof from === 'number') return from;
      if (typeof to === 'number') return to;
      if (from.claimed) return refused(from.claimed);
      if (to.claimed) return to.claimed.below ? dev.ENOTDIR : dev.EEXIST;
      const st = from.st;
      if (!st) return -ERRNO.ENOENT;
      if (to.st) return -ERRNO.EEXIST;
      if (st.isDirectory()) return -ERRNO.EPERM;
      // Linux names the link itself; macOS names its target, which is not what the guest asked for, so the layer stops by name instead.
      if (st.isSymbolicLink() && process.platform !== 'linux') return -ERRNO.ENOSYS;
      fs.linkSync(from.full, to.full);
      return 0;
    }),
    ftruncate: (fd, size) => errnoOf(() => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.osfd === undefined || f.inherited || f.dir) return -ERRNO.EINVAL;   // a directory, a device, or a stream
      if (size < 0n) return -ERRNO.EINVAL;
      if (size > BigInt(Number.MAX_SAFE_INTEGER)) return -ERRNO.EFBIG;
      fs.ftruncateSync(f.osfd, Number(size));
      return 0;
    }),
    statfs: (guestPath, out) => errnoOf(() => {
      const first = locate(guestPath, true);
      if (typeof first === 'number') return first;
      if (first.claimed?.below) return -ERRNO.ENOTDIR;
      const at = first.claimed ? walk([], true) : first;
      if (typeof at === 'number') return at;
      if (!at.st) return -ERRNO.ENOENT;
      const st = fs.statfsSync(at.full, { bigint: true });
      const v = new DataView(out.buffer, out.byteOffset, 64);
      // The type is the file system's magic number of Linux where this machine is one; elsewhere it names none, and tmpfs stands for "memory or disk".
      v.setBigUint64(0, process.platform === 'linux' ? BigInt(st.type) : 0x01021994n, true);
      [st.bsize, st.blocks, st.bfree, st.bavail, st.files, st.ffree].forEach((n, i) => v.setBigUint64(8 + 8 * i, BigInt(n), true));
      v.setUint32(56, 255, true);   // Node does not report the longest name
      v.setUint32(60, Number(st.bsize), true);
      return 0;
    }),
    // A sleep shorter than a timer can measure is waited for here; a longer one is handed back (a wait outcome), and wait() sets the timer.
    sleep: (ns) => {
      if (ns >= 1000000n || typeof SharedArrayBuffer !== 'function') return -ERRNO.EAGAIN;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Number(ns) / 1e6);
      return 0;
    },
    poll: (fd, events) => {
      const f = open.get(fd);
      if (!f) return -ERRNO.EBADF;
      if (f.reader) return (events & ~1) | (pull(f) || f.ended ? events & 1 : 0) | (f.ended && !f.pending?.length ? 16 : 0) | (f.error ? 8 : 0);
      if (f.writer) return (events & ~4) | (f.full ? 0 : events & 4) | (f.failed ? 8 : 0);
      if (f.socket) {
        const input = pull(f);
        if (f.error) return events | POLL_ERR | POLL_HUP;
        return (input || f.ended ? events & POLL_IN : 0) | (f.made && !f.full ? events & POLL_OUT : 0) | (f.ended && !input ? POLL_RDHUP : 0);
      }
      if (f.endpoint) return (f.endpoint.queue.length ? events & POLL_IN : 0) | (events & POLL_OUT);
      return events;
    },
    // The streams (host.h): a connection to a destination the embedder listed in streams, made by node:net.
    connect: (kind, name) => {
      let socket, made = false, fallback = ERRNO.EIO;
      if (kind === STREAM_UNIX) {
        const to = unixRoutes.get(decoder.decode(name));
        if (!to) return -ERRNO.ENOENT;
        if (typeof to === 'function') {
          // The embedder's own end of the connection: a Connection made for this connection, which is made at once. It is the host's from here on: it
          // ends with the guest's socket. A stream of it that fails is a connection that was reset.
          try {
            socket = Duplex.fromWeb(to(decoder.decode(name)) as Parameters<typeof Duplex.fromWeb>[0], { allowHalfOpen: true });
          } catch {
            return -ERRNO.ECONNREFUSED;
          }
          made = true;
          fallback = ERRNO.ECONNRESET;
        } else {
          socket = new net.Socket({ allowHalfOpen: true });
          socket.connect({ path: to.path });
        }
      } else {
        if (kind !== STREAM_TCP || name.length !== 18) return -ERRNO.ENETUNREACH;
        const address = name.subarray(0, 16), port = name[16] << 8 | name[17];
        const to = routes.get(`${hex(address)}:${port}`) ?? routes.get(`${hex(address)}:*`);
        if (!to) return -ERRNO.ENETUNREACH;
        // allowHalfOpen: the end of the peer does not end the writing of the guest, and the reverse. The guest's writes are not held back (host.h).
        socket = new net.Socket({ allowHalfOpen: true });
        socket.setNoDelay(true);
        socket.connect({ host: to.host ?? addressText(address), port: to.port ?? port });
      }
      const f: OpenFile = { socket, made, error: 0, pending: null, ended: false, full: false };
      // The host removes only these when the guest closes: a stream of the embedder keeps the listeners it put on it.
      f.listeners = [
        ['connect', () => { f.made = true; changed(); }],
        ['readable', changed],
        ['end', () => { f.ended = true; changed(); }],
        ['drain', () => { f.full = false; changed(); }],
        // A failure Node has no Linux errno for is still a failure of the connection, not of the run.
        ['error', (e) => { f.error = ERRNO[e.code!] ?? fallback; changed(); }],
      ];
      for (const [event, listener] of f.listeners) socket.on(event, listener);
      open.set(nextFd, f);
      return nextFd++;
    },
    connectStatus: (fd) => {
      const f = open.get(fd);
      if (!f?.socket) return -ERRNO.EBADF;
      return f.error ? -f.error : f.made ? 0 : -ERRNO.EAGAIN;
    },
    shutdown: (fd, how) => {
      const f = open.get(fd);
      if (!f?.socket) return -ERRNO.EBADF;
      if (how === SHUT_RESET) {
        if (f.socket.resetAndDestroy) f.socket.resetAndDestroy();
        else f.socket.destroy(Object.assign(new Error('reset'), { code: 'ECONNRESET' }));
        return 0;
      }
      if (how === SHUT_WR || how === SHUT_RDWR) f.socket.end();
      if (how === SHUT_RD || how === SHUT_RDWR) {
        // Without a listener for "readable" the stream flows, and with none for "data" what flows is dropped.
        f.socket.off('readable', f.listeners![1][1]);
        f.socket.resume();
        f.pending = null;
      }
      return 0;
    },
    // The datagrams (host.h): an endpoint sends to the destinations the embedder listed in udp, with node:dgram.
    openDatagram: (kind) => {
      if (kind !== DATAGRAM_UDP) return -ERRNO.ENETUNREACH;
      open.set(nextFd, { endpoint: { sockets: new Map(), queue: [], names: new Map() } });
      return nextFd++;
    },
    sendto: (fd, name, bytes) => {
      const e = open.get(fd)?.endpoint;
      if (!e) return -ERRNO.EBADF;
      if (name.length !== 18) return -ERRNO.ENETUNREACH;
      const address = name.subarray(0, 16), port = name[16] << 8 | name[17];
      const to = datagramRoutes.get(`${hex(address)}:${port}`) ?? datagramRoutes.get(`${hex(address)}:*`);
      if (!to) return -ERRNO.ENETUNREACH;
      const host = to.host ?? addressText(address), toPort = to.port ?? port;
      const type = net.isIPv6(host) ? 'udp6' : 'udp4';
      let socket = e.sockets.get(type);
      if (!socket) {
        socket = dgram.createSocket(type);
        // What arrives from a source the guest has not sent to is not handed over (host.h): nobody outside was told of this port by the guest.
        socket.on('message', (message, from) => {
          const key = sourceKey(from.address, from.port);
          const named = key === null ? undefined : e.names.get(key);   // a source with no key is nobody the guest sent to
          if (!named || e.queue.length >= DATAGRAM_QUEUE) return;
          e.queue.push({ from: named, bytes: message });
          changed();
        });
        // A datagram this machine could not send is a datagram that was lost.
        socket.on('error', () => {});
        e.sockets.set(type, socket);
      }
      const key = sourceKey(host, toPort);
      if (key === null) return -ERRNO.ENETUNREACH;   // an address no key can be made of cannot be told from a stranger when it answers
      e.names.set(key, name.slice());
      if (toPort === 0) return -ERRNO.EINVAL;   // no datagram goes to port 0 (the layer refuses it too), and Node throws for it
      socket.send(Buffer.from(bytes), toPort, host, () => {});   // a copy: the socket keeps the bytes after the call
      return bytes.length;
    },
    recvfrom: (fd, name, bytes) => {
      const e = open.get(fd)?.endpoint;
      if (!e) return -ERRNO.EBADF;
      const d = e.queue.shift();
      if (!d) return -ERRNO.EAGAIN;
      name.set(d.from.subarray(0, name.length));
      bytes.set(d.bytes.subarray(0, Math.min(bytes.length, d.bytes.length)));
      return d.bytes.length;
    },
    // What drive awaits after a wait outcome (`DriveHooks.wait`): the deadline on a timer, or an event of a stream since the last call, whichever is first.
    // A standard stream that is an OS descriptor has no event to wait for, so a wait without a deadline asks again every 10 ms.
    wait: (ns, signal) => new Promise((resolve) => {
      let timer: NodeJS.Timeout | undefined;
      const done = () => {
        clearTimeout(timer);
        waiters.delete(done);
        seen = changes;
        resolve();
      };
      if (changes !== seen || signal?.aborted) return done();
      const ms = ns !== null ? Math.min(Math.ceil(ns / 1e6), 2 ** 31 - 1) : [...open.values()].some((f) => f.inherited) ? 10 : null;
      if (ms !== null) timer = setTimeout(done, ms);
      waiters.add(done);
      signal?.addEventListener('abort', done, { once: true });
    }),
    clock: (id) => (id === 0 ? REALTIME_ORIGIN_NS + BigInt(Math.round(performance.now() * 1e6)) : id === 1 ? process.hrtime.bigint() : BigInt(-ERRNO.EINVAL)),
    random: (bytes) => {
      randomFillSync(bytes);
      return 0;
    },
  } satisfies NodeHost;
  // Any call but these two may change what a name of the root is (or run while the guest has changed it): the next walk finds every directory again.
  for (const [name, fn] of Object.entries(host)) {
    if (name === 'stat' || name === 'readlink') continue;
    (host as Record<string, unknown>)[name] = function (this: unknown, ...args: unknown[]) {
      known.length = 0;
      return (fn as (...args: unknown[]) => unknown).apply(this, args);
    };
  }
  return host;
}

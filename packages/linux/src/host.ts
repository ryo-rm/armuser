/**
 * The host table: what the Linux layer reaches files, time and randomness through. The contract of each function is that of the C table,
 * https://github.com/ryo-rm/armuser/blob/main/include/armuser/host.h; the comments here say how the C signature maps to JavaScript. packages/linux/test/conformance.ts of that repository is the list of checks every host passes.
 *
 * Every function is synchronous. `jobChange` and `processExit` return no value. Other functions return a value >= 0 on success and a negated Linux errno number on failure (-2 is ENOENT), as the C table does.
 * A failure that has no errno is a thrown HostError (see `@armuser/linux`): the run stops by name with its message. Any other exception is a bug and propagates.
 *
 * A path is a Uint8Array of the bytes of an absolute, normalized path (no NUL, no empty, "." or ".." component). A buffer (`buf`, `out`) is a view of the
 * memory of the module, valid during the call only: do not keep it. A 64-bit value is a bigint. A host fd is a small non-negative integer the host
 * chooses; 0, 1 and 2 are open at the start. The layer follows the renames and removals the run makes through `rename` and `unlink`: a directory
 * that a rename moved is closed and opened again by its new path before the layer next uses it, so a host may hold a directory by its path.
 * An open the host refuses there is what the call answers, and the next use asks again.
 *
 * The table. Hosts the package provides: `nodeHost` (`@armuser/linux/host-node`) and `memoryHost` (`@armuser/linux/host-memory`). A function is required unless it is
 * marked optional here, as in host.h: `start` and `restore` throw a TypeError that names the required functions a host lacks.
 * A later release adds optional functions at the end; the layer passes a host the flags and values this file lists and no other, unless the embedder asked (host.h).
 */
export interface Host {
  /**
   * armu_host.read: reads at most `buf.length` bytes at the position of `fd` and advances it. Returns the bytes read, 0 at the end of the file. From an inherited stream or a device of the host (see `ioctl`),
   * -11 (EAGAIN) is "not now": the guest waits and the step returns a wait outcome when nothing else can run. From a file opened by its path, -65536
   * (FETCH_FIRST) is "fetch first" (host.h): nothing moved, the step returns a fetch outcome, and the call is made again after `DriveHooks.supplyFile`. `write`
   * and `ftruncate` may answer it too, and no other function.
   */
  read(fd: number, buf: Uint8Array): number;
  /**
   * Writes `buf` at the position of `fd` and advances it. Returns the bytes written. To an inherited stream or a device of the host, -11 (EAGAIN) is "not now", as for read.
   * Returning -32 (EPIPE) sends SIGPIPE to the writing guest thread. If the system call returns, it reports the bytes already written by that call, or EPIPE if none were written.
   */
  write(fd: number, buf: Uint8Array): number;
  /** armu_host.seek: moves the position and returns the new one (a negated errno, as a bigint, on failure). `whence`: 0 SET, 1 CUR, 2 END. */
  seek(fd: number, offset: bigint, whence: number): bigint;
  /** armu_host.close. */
  close(fd: number): number;
  /** armu_host.open: returns a host fd. `flags` are the ARMU_HOST_O_* values of host.h, those of Linux for arm64: the access mode under O_ACCMODE 3 (RDONLY 0, WRONLY 1, RDWR 2), CREAT 0o100, EXCL 0o200, TRUNC 0o1000, APPEND 0o2000, DIRECTORY 0o40000, NOFOLLOW 0o100000. */
  open(path: Uint8Array, flags: number, mode: number): number;
  /** armu_host.stat: `out` is the 96 bytes of armu_host_stat: a host writes the first 64 and may set the little-endian uint64 at offset 72 to 1 (ST_RDONLY) on a read-only mount and the one at offset 80 to a mount id (zero for the default mount). `flags`: 0x100 is ARMU_HOST_AT_SYMLINK_NOFOLLOW. */
  stat(path: Uint8Array, flags: number, out: Uint8Array): number;
  /** armu_host.fstat: the first 64 bytes and optional mount flags and id at offsets 72 and 80 match stat. An open regular file or directory may also supply its persistent identity as a little-endian uint64 at offset 64 (host.h). */
  fstat(fd: number, out: Uint8Array): number;
  /** armu_host.readdir: copies whole directory records into `buf` and returns the bytes used; 0 is the end. */
  readdir(fd: number, buf: Uint8Array): number;
  /** armu_host.clock: nanoseconds of clock `id` (0 realtime, 1 monotonic). */
  clock(id: number): bigint;
  /** armu_host.random: fills `buf` with cryptographically secure random bytes and returns 0. */
  random(buf: Uint8Array): number;
  /** armu_host.mkdir. */
  mkdir(path: Uint8Array, mode: number): number;
  /** armu_host.unlink: `flags` 0x200 is ARMU_HOST_AT_REMOVEDIR. */
  unlink(path: Uint8Array, flags: number): number;
  /** armu_host.rename. */
  rename(from: Uint8Array, to: Uint8Array): number;
  /** armu_host.utimens: times in nanoseconds since 1970, or -(2n ** 63n) (ARMU_HOST_TIME_OMIT) to keep one. `stat` reports the numbers that were set. */
  utimens(path: Uint8Array, flags: number, atimeNs: bigint, mtimeNs: bigint): number;
  /** armu_host.readlink: copies the target into `buf` with no terminator and returns the bytes copied. */
  readlink(path: Uint8Array, buf: Uint8Array): number;
  /**
   * armu_host.sleep: waits `ns` nanoseconds (> 0) and returns 0; the wait suspends every process of the run. Or returns -11 (EAGAIN) at once: the step
   * returns a wait outcome and the embedder waits as it chooses (`drive` calls `DriveHooks.wait`). Optional: a host without it does not sleep (the loader answers
   * -11). The loader also answers -11 without calling it while the embedder has not read what the guest wrote to a connection (Session.connect): drive then waits
   * for a read before the time passes (see `drive`).
   */
  sleep?(ns: bigint): number;
  /** armu_host.chmod. */
  chmod(path: Uint8Array, flags: number, mode: number): number;
  /** armu_host.fchmod. */
  fchmod(fd: number, mode: number): number;
  /** armu_host.chown: 0xffffffff (ARMU_HOST_ID_KEEP) leaves the user or the group as it is. */
  chown(path: Uint8Array, flags: number, uid: number, gid: number): number;
  /** armu_host.fchown. */
  fchown(fd: number, uid: number, gid: number): number;
  /** armu_host.symlink: makes the link `path` with the target `target`, kept as given. The guest layer rejects an empty target with ENOENT before calling the host. */
  symlink(target: Uint8Array, path: Uint8Array): number;
  /** armu_host.link: a second name `to` for `from`, including a symbolic link itself. A host that would link its target returns -ENOSYS. An absent hook or -ENOSYS stops the run by name. */
  link?(from: Uint8Array, to: Uint8Array): number;
  /** armu_host.ftruncate. */
  ftruncate(fd: number, size: bigint): number;
  /** armu_host.statfs: `out` is the 96 bytes of armu_host_statfs: a host writes the first 64 and leaves the rest alone. */
  statfs(path: Uint8Array, out: Uint8Array): number;
  /**
   * armu_host.poll: which of `events` (1 readable, 4 writable) the inherited stream or device `fd` is ready for now, with 16 when the other side is gone and 8 for
   * a stream that failed. A host whose streams never answer EAGAIN returns `events`, and so does the loader for a host without the function.
   */
  poll?(fd: number, events: number): number;
  /**
   * armu_host.connect: starts a connection outside the run and returns its host fd at once. `kind` 1 (ARMU_HOST_STREAM_TCP): `name` is 16 bytes of
   * IP address (IPv4 as ::ffff:a.b.c.d) and 2 of port, in network order. -101 (ENETUNREACH) for a destination the host does not serve. A host
   * has `connect`, `connectStatus` and `shutdown` together or none of them: without them a connect of the guest outside the run stops the run by name.
   * `kind` 2 (ARMU_HOST_STREAM_UNIX): `name` is the absolute path the guest connected an AF_UNIX socket to, where its file system has no file or has a
   * socket file; -2 (ENOENT) for a path this host does not serve, which is what a host serves by default.
   */
  connect?(kind: number, name: Uint8Array): number;
  /** armu_host.connect_status: 0 once the connection of `fd` is made, -11 (EAGAIN) while it is being made, the negated errno it failed with from then on. */
  connectStatus?(fd: number): number;
  /** armu_host.shutdown: `how` is 0 (reading: drop what arrives), 1 (writing: the half-close, the peer reads the end), 2 (both) or 3 (ARMU_HOST_SHUT_RESET: abort, the peer sees a reset). */
  shutdown?(fd: number, how: number): number;
  /**
   * armu_host.open_datagram: makes an endpoint for datagrams and returns its host fd. `kind` 1 (ARMU_HOST_DATAGRAM_UDP): a destination and a source are
   * 18 bytes, as for `connect`. A host has `openDatagram`, `sendto` and `recvfrom` together or none of them: without them the first datagram a guest
   * sends outside the run stops the run by name.
   */
  openDatagram?(kind: number): number;
  /**
   * armu_host.sendto: sends `bytes` as one datagram from the endpoint `fd` to the destination `name` and returns their count. -101 (ENETUNREACH)
   * for a destination the host does not serve, -11 (EAGAIN) when there is no room now.
   */
  sendto?(fd: number, name: Uint8Array, bytes: Uint8Array): number;
  /**
   * armu_host.recvfrom: takes the datagram that arrived first at `fd`: its first bytes go to `bytes`, the 18 bytes of its source to `name`, and the
   * result is its whole length, which may be more than `bytes` holds. -11 (EAGAIN) when none has arrived.
   */
  recvfrom?(fd: number, name: Uint8Array, bytes: Uint8Array): number;
  /**
   * armu_host.ioctl: the ioctl of a guest on `fd`, an inherited stream or a character device the host opened by path (host.h and linux.h, "Devices of the host"). A host that has it
   * gets every request but FIOCLEX, FIONCLEX and FIONBIO, which the layer keeps; a host without it leaves the requests as they are for any file. Returns the result of the ioctl (>= 0), a negated errno (-25, ENOTTY, for a request the device does not
   * know), `NOT_NOW` (-65537) or -65536 (FETCH_FIRST) as `call.read` and `call.write` returned it. Any other value stops the run.
   * Whether the run has devices of the host is chosen by the host given to `start` or `run`, and a restore keeps that choice whatever its host has.
   */
  ioctl?(fd: number, call: IoctlCall): number;
  /** armu_host.mappable: may the device `fd` be mapped shared at [`offset`, `offset + length`) with the protection `prot`? 0 grants; -22 (EINVAL) and -19 (ENODEV) refuse, any other negated errno is the answer of mmap, and any other value stops the run. Asked only for a host that also has `ioctl`. Without it the answer is -19. */
  mappable?(fd: number, offset: bigint, length: bigint, prot: number): number;
  /** Checks permission and sends a signal outside the run. Signal 0 only probes existence and permission. Return 0 or an integer from -4095 to -1 (negated Linux errno). Other answers give -5 (EIO). Without this function the answer is -3 (ESRCH). */
  kill?(call: KillCall): number;
  /** Observes process stops and continuations in transition order during a step, including changes without SIGCHLD.
   * The process and group IDs are those at the transition. The wait4 status is (signal << 8) | 0x7f
   * for a stop and 0xffff for a continuation. Send any response between steps. This hook omits exits and
   * restoration of an already reported state. */
  jobChange?(pid: number, pgid: number, wstatus: number): void;
  /** Observes each process exit once during a step, in order with jobChange. Do not reenter the run.
   * The tid is the thread taking the fatal signal, even for a process-directed signal. For a normal exit or a kill
   * without a receiving thread, tid is 0 and threadComm is empty. No event for exec,
   * a thread exit while the process lives, or a live process dropped at the end of the run. Restoring a snapshot does not replay events. */
  processExit?(event: ProcessExit): void;
}

/** A process exit (`armu_host_process_exit` of host.h). Signal fields are zero on normal exit. */
export interface ProcessExit {
  /** Size of the underlying C structure in bytes. */
  readonly size: number;
  readonly pid: number;
  readonly tid: number;
  /** Complete wait4 status. */
  readonly wstatus: number;
  /** The fatal signal's si_code. */
  readonly signalCode: number;
  /** The fault's si_addr, or 0n otherwise. */
  readonly faultAddress: bigint;
  /** The sender's si_pid for SI_USER, SI_TKILL and SI_QUEUE, zero for Session.sendSignal and other signal codes. */
  readonly senderPid: number;
  /** The sender's si_uid for SI_USER, SI_TKILL and SI_QUEUE, zero for Session.sendSignal and other signal codes. */
  readonly senderUid: number;
  /** Leader name, even after its exit, decoded as UTF-8. */
  readonly comm: string;
  /** Receiving thread name decoded as UTF-8, empty for tid 0. */
  readonly threadComm: string;
}

/** A signal or probe for a process outside the run (`armu_host_kill_call` of host.h). */
export interface KillCall {
  /** Positive target process ID. */
  readonly pid: number;
  /** Signal 1 to 64, or 0 for a probe, including a probe for an invalid signal. */
  readonly sig: number;
  /** Guest process ID of the sender. */
  readonly senderPid: number;
  /** Real user ID of the sender. */
  readonly senderUid: number;
  /** Effective user ID of the sender. */
  readonly senderEuid: number;
  /** Whether CAP_KILL is effective for the sender. */
  readonly senderCapKill: boolean;
}

/**
 * What a guest's ioctl asks of a host (`armu_host_ioctl_call` of host.h). `read` and `write` copy the guest memory of the call, from inside `Host.ioctl` only:
 * they return 0, a negated errno (-14 EFAULT when the bytes are not all memory of the process, -5 EIO anywhere else) or -65536 (FETCH_FIRST) for a page that is not at hand, in which case `ioctl` returns it having changed nothing.
 */
export interface IoctlCall {
  /** The calling process. */
  readonly pid: number;
  /** The calling thread: it pairs a repeated call with the operation it started. */
  readonly tid: number;
  /** The request as the guest passed it, its low 32 bits. */
  readonly request: number;
  /** The argument as passed: a value, or a guest address (zero-extended for a 32-bit caller). */
  readonly arg: bigint;
  /** The ELF class of the caller. */
  readonly bits: 32 | 64;
  /** The O_* status flags of the open file, O_NONBLOCK among them. */
  readonly status: number;
  /** Copies `bytes.length` bytes of guest memory at `addr` into `bytes`. */
  read(addr: bigint, bytes: Uint8Array): number;
  /** Copies `bytes` into guest memory at `addr`. */
  write(addr: bigint, bytes: Uint8Array): number;
}

/**
 * What `drive` awaits from a host: asynchronous, so no function of the table (which is synchronous and called inside a step). A host object carries
 * them next to its table, and `drive` calls the ones it has. A later release adds optional functions at the end; the layer passes a host the flags and values this file lists and no other, unless the embedder asked (host.h).
 */
export interface DriveHooks {
  /**
   * What `drive` awaits when a step returned a wait outcome. Resolves when `ns` nanoseconds have passed on the clock the
   * host shows the guest (null: no deadline), or sooner when something changed since the last call: bytes or the end for a read that answered
   * EAGAIN, room for a write, a connection that was made or failed. When `signal` aborts, the host lets go of its timer and listeners and resolves. A host that never answers EAGAIN
   * needs none.
   */
  wait?(ns: number | null, signal: AbortSignal): Promise<void>;
  /**
   * What `drive` awaits when a step returned a fetch outcome for a file (`FetchRequest` of `@armuser/linux`): it resolves to nothing, whereas
   * `MemoryHostOptions.fetchFile` resolves to the bytes. Resolves when
   * the `length` bytes at `offset` of the file this host opened as `fd` by `path` are at hand, or cannot be had: the function of the table
   * that answered FETCH_FIRST is then called again and answers with the bytes, or with an errno (-5, EIO), which the guest gets. The contents
   * stay at hand until that call was made, and, when the request names a `step`, until a step with another number was made: one call that needs two files in two rounds finds both. When `signal` aborts, the host lets go and resolves. A host that never answers FETCH_FIRST needs none.
   */
  supplyFile?(request: { fd: number; path: string; offset: number; length: number; step?: number }, signal: AbortSignal): Promise<void>;
}

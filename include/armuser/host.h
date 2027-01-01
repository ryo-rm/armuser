/* armuser linux: the host interface.

   The Linux layer reaches files, clocks, random numbers, processes and connections to the world outside the run only through this table. A host fills it once.
   The WebAssembly modules of the wasm crate import the host functions and leave sock_diag NULL.
   Every function is synchronous. job_change and process_exit return no value. Other functions return a value >= 0 on success and a negated ARMU_ERRNO_E*
   number on failure. The ARMU_ERRNO_E* numbers are the Linux errno numbers,
   so the layer passes them to the guest unchanged. The sign is written once, here: where this header or linux.h says that a function answers, returns
   or fails with ARMU_ERRNO_EX, the value it returns is -ARMU_ERRNO_EX, and no function returns a positive errno number.

   File descriptors. A host fd is a small non-negative integer the host chooses. Host fds 0, 1 and 2 are open at start: standard input, output and error.
   The Linux layer owns the guest's fd table and maps guest fds to host fds, so dup and close-on-exec never reach the host.
   A host fd is a cache of the open file, which the layer describes by its path, its flags and its position: after a snapshot is restored (linux.h) the
   host has only the inherited streams (0, 1 and 2 and those of armu_linux_install_fd), and the layer calls open again for each file it uses, with the flags of the first open less ARMU_HOST_O_CREAT,
   ARMU_HOST_O_EXCL and ARMU_HOST_O_TRUNC and with mode 0, then seek to the position it kept. So the only state a host has to keep for a run is its files,
   its handle table, and its clocks; the layer never closes a handle of the host that served the snapshotted run.
   The path of an open file is the one it has after the renames of the run. A directory that a rename moved is closed and opened again by its new
   path before the layer next uses its handle, and keeps the position of its listing, so a host may hold a directory by its path. An open the host
   refuses there is what the call answers, and the next use asks again.
   The files include what the host keeps for them: a host made over the same files reports the same owner (chown), and the same ino for every file, and
   no two files have one ino.
   Permissions. A host keeps the owner and the mode of a file and checks nothing against them: the layer checks them for the ids of the guest process (a process
   with a file-system user id other than 0), from the owner, group and mode that stat reports, and calls the host only for what is allowed.
   Guest file calls reach the host's files under /proc like any other host files. A host that forbids writes, removals or renames there refuses those calls itself.

   packages/linux/test/host_conformance.test.ts runs the checks in packages/linux/test/conformance.ts on both JavaScript hosts.

   Not now. A read or a write of an inherited stream (including 0, 1 and 2) may return ARMU_ERRNO_EAGAIN when the stream has no bytes yet (and has not ended) or no room: the host
   says "not now, I will tell you". A guest descriptor without O_NONBLOCK then waits inside the layer: the call is made again at each turn of its
   thread, and when nothing else can run armu_linux_step returns ARMU_LINUX_WAIT (linux.h). The host tells by armu_linux_notify, or by calling
   armu_linux_step again. poll says the same without moving bytes, for ppoll, pselect6 and epoll of the guest. A file opened by its path never waits:
   ARMU_ERRNO_EAGAIN from it goes to the guest as the error it is, unless it is a device of the host (linux.h, "Devices of the host"): read, write and
   poll of such a device say "not now" as a standard stream does, and so does ioctl with ARMU_HOST_NOT_NOW. The layer keeps nothing of a "not now" but
   the waiting thread, which is in the snapshot, and the host keeps no promise: after a restore the host of the restored run is asked again for every
   such wait before the run reports ARMU_LINUX_WAIT, and re-signals nothing. What it must hold is the stream itself: bytes the old host had queued and
   the guest had not read are not in the snapshot.

   Streams. A connection to the world outside the run is a host fd too: connect makes it, read, write, poll and close are the functions above,
   and connect_status and shutdown are its own. The layer may buffer input for peeking, readiness thresholds and bytes already readable before
   read shutdown. "Not now" is the same answer as for a standard stream: ARMU_ERRNO_EAGAIN from read when no byte
   has arrived and the peer has not ended, from write when there is no room, and from connect_status while the connection is being made; the guest
   thread waits or its descriptor reports EAGAIN, poll, ppoll and epoll of the guest ask poll, and the host tells by armu_linux_notify or by
   calling armu_linux_step again. No function waits. A stream that failed (refused, reset, timed out) says so by the errno of connect_status, read and
   write, the same at every call until close: the layer closes it at the first one and tells the guest once, as a kernel does.
   A host decides which destinations exist. One it does not serve, and every one for a host without a network, answers ARMU_ERRNO_ENETUNREACH from
   connect, which is what a kernel without a route answers: a program fails as it would offline. A table whose connect is null (or answers
   ARMU_ERRNO_ENOSYS) has no streams at all, and a connect of the guest to an address outside the run stops the run by name.
   A stream does not survive a snapshot: its bytes in flight are the host's and the peer's. After a restore the layer calls no function for a
   stream fd it held, not even close, and the guest's descriptor behaves as a connection reset by the peer (ECONNRESET once, then the end);
   a connect that was in progress fails the same way. A host that outlives the snapshotted run drops its streams itself.
   A host sends what write took without holding it back to coalesce (TCP_NODELAY), so that the delay of a guest's request does not depend on
   the host: the layer accepts the option from the guest and does not pass it. It does not pass SO_KEEPALIVE and the keep-alive times
   either: probing an idle connection is the embedder's policy, and a platform without it would otherwise fail a guest that asks.
   The other direction, a connection from outside to a server of the guest, takes no function of this table: the embedder makes it through the
   entry points of the layer (linux.h, "Connections from outside"), which answer the embedder as the stream functions here answer the layer.

   Datagrams. A datagram socket of the guest that sends to the world outside the run has an endpoint of the host, which is a host fd too: open_datagram
   makes it, sendto carries one datagram with its destination, recvfrom returns one with its source, and poll and close are the functions above.
   A datagram is carried whole or not at all, and two are never joined: the layer keeps the guest's socket (its name, the destination of a
   connect, its options) and no datagram. "Not now" is ARMU_ERRNO_EAGAIN from recvfrom when none has arrived and from sendto when there is no room; the
   guest thread waits or its descriptor reports EAGAIN, the waits of the guest ask poll, and the host tells by armu_linux_notify. No function waits.
   A host decides which destinations exist, as for a stream: sendto answers ARMU_ERRNO_ENETUNREACH for one it does not serve, and a host hands over only
   the datagrams of sources its endpoint has sent to, under the name the guest sent to. The layer asks the host nothing when the guest binds
   a datagram socket or connects it: the socket shows the unspecified address and a port of the layer's choosing, a connect only keeps the
   destination (and the layer drops what arrives from another source), and a destination the host does not serve shows at the first sendto.
   A table whose open_datagram is null (or answers ARMU_ERRNO_ENOSYS) has no datagrams, and the first datagram a guest sends outside the run stops the run by name.
   An endpoint is a cache, as the host fd of a file is: a datagram may be lost on its way, so the host holds nothing that was promised to the
   guest. After a restore the layer calls no function for an endpoint it held, not even close, and makes a new one with open_datagram at the next
   sendto or recvfrom of the socket, which goes on as it was. The datagrams that were on their way are lost, to which a program answers as it
   answers any lost datagram: a resolver asks again. A host that outlives the snapshotted run drops its endpoints itself.
   An embedder without datagrams of its own can still serve a resolver: what the C library of a guest sends to the name server of its
   /etc/resolv.conf is one DNS message (RFC 1035) per datagram, which is the body that DNS over HTTPS takes and returns (RFC 8484). sendto starts
   the request, and recvfrom hands over the body of the response as a datagram from the destination of the query.

   Fetch first. A host whose files have contents that are not at hand (kept outside the memory of the embedder, and brought by an operation that
   cannot finish inside a call) answers ARMU_HOST_FETCH_FIRST where the bytes of a file are needed: "fetch them first, then call again". Three functions
   may answer it, each for a host fd of a regular file opened by its path and for nothing else: read (the bytes at the position), write (a host
   that cannot take bytes into a file before it holds what the file has) and ftruncate (likewise, for a size above 0). The function has then done
   nothing: no byte moved, the position and the file are as they were. Everything else about the file is at hand from the start: open, stat,
   fstat, seek, readdir and the other functions answer from what the host knows of the file without its contents (its size among it), and never
   with this value; an inherited stream, a stream of connect and an endpoint of datagrams say "not now" (ARMU_ERRNO_EAGAIN), never this.
   The guest never sees it. The layer ends the step: armu_linux_step returns ARMU_LINUX_FETCH, the embedder learns what is wanted from
   armu_linux_fetch_requests (linux.h, "Fetch": the host fd, the path the file was opened by, and the range of the file the system call needs),
   brings the contents into its host, and calls armu_linux_step again; the system call that needed them is then made again from its start, as if it
   had not been made (linux.h says what the layer does so that no call runs by halves). The host keeps no promise, as for "not now": the layer asks
   again and the host answers by what it holds then. A host that cannot get the contents answers an errno at the next call (ARMU_ERRNO_EIO, as a
   kernel answers for a disk that failed), which goes to the guest. Contents that were given stay at hand at least until the call that asked for
   them has been made again; a host that lets contents go again later (to bound what it holds) answers ARMU_HOST_FETCH_FIRST again then.
   It is one answer for files and for the pages of a page source (linux.h, armu_page_source_fn), because the embedder does the same for both:
   it ends its step, fetches, and steps again. A host that never answers it, as every host that holds its files does, pays nothing.
   A host that answers it for a descriptor that is no regular file opened by its path (a standard stream, a socket, a pipe) breaks this contract:
   the run stops by name.
   A snapshot holds nothing of it: which contents a host has at hand is the host's state, and a restored run asks the new host.

   Paths. A path is path_len bytes, not NUL-terminated, absolute, and normalized by the layer: it starts with "/", and has no empty, "." or ".." component.
   The host maps it into the file system it shows to the guest. The layer keeps the working directory and resolves relative paths and directory fds itself, and follows the renames and removals the run makes
   through rename and unlink; nothing is promised for a change from outside the run. */
#ifndef ARMUSER_LINUX_HOST_H
#define ARMUSER_LINUX_HOST_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
  ARMU_ERRNO_EPERM = 1, ARMU_ERRNO_ENOENT = 2, ARMU_ERRNO_ESRCH = 3, ARMU_ERRNO_EIO = 5, ARMU_ERRNO_ENXIO = 6, ARMU_ERRNO_EBADF = 9, ARMU_ERRNO_EAGAIN = 11, ARMU_ERRNO_ENOMEM = 12, ARMU_ERRNO_EACCES = 13, ARMU_ERRNO_EFAULT = 14, ARMU_ERRNO_EEXIST = 17, ARMU_ERRNO_ENODEV = 19, ARMU_ERRNO_ENOTDIR = 20,
  ARMU_ERRNO_EISDIR = 21, ARMU_ERRNO_EINVAL = 22, ARMU_ERRNO_EMFILE = 24, ARMU_ERRNO_ENOTTY = 25, ARMU_ERRNO_EFBIG = 27, ARMU_ERRNO_ENOSPC = 28, ARMU_ERRNO_ESPIPE = 29, ARMU_ERRNO_EROFS = 30, ARMU_ERRNO_EPIPE = 32, ARMU_ERRNO_ERANGE = 34,
  ARMU_ERRNO_ENAMETOOLONG = 36, ARMU_ERRNO_ENOSYS = 38, ARMU_ERRNO_ENOTEMPTY = 39, ARMU_ERRNO_ELOOP = 40, ARMU_ERRNO_EOVERFLOW = 75,
  /* What a stream fails with. */
  ARMU_ERRNO_EMSGSIZE = 90, ARMU_ERRNO_ENETUNREACH = 101, ARMU_ERRNO_ECONNABORTED = 103, ARMU_ERRNO_ECONNRESET = 104, ARMU_ERRNO_ENOTCONN = 107, ARMU_ERRNO_ETIMEDOUT = 110, ARMU_ERRNO_ECONNREFUSED = 111, ARMU_ERRNO_EHOSTUNREACH = 113
};

/* "Fetch first" (above): what read, write and ftruncate of a file, and a page source (linux.h), return when the contents are not at hand. It is
   returned as it is (it is negative already, and is no errno: the Linux errno numbers end at 4095, so no errno and no count is taken for it). */
#define ARMU_HOST_FETCH_FIRST (-65536)

/* ioctl only: the answer is not ready. The thread waits as for "not now" (above), whether or not the descriptor has O_NONBLOCK, and the call is made
   again at each turn of the thread with the same arguments: tid pairs it with the operation it started. A signal ends the wait as it ends the wait of
   a stream: the call fails with EINTR, or under SA_RESTART is made again after the handler, and the host keeps no promise for a call it is not asked
   again. Like ARMU_HOST_FETCH_FIRST it is negative and no errno. */
#define ARMU_HOST_NOT_NOW (-65537)

/* open flags: the values of Linux for arm64. The access mode is a value under ARMU_HOST_O_ACCMODE, not a bit: a host tests
   (flags & ARMU_HOST_O_ACCMODE) != ARMU_HOST_O_WRONLY for "may read". The layer passes ARMU_HOST_O_RDONLY, _WRONLY or _RDWR and never 3. */
enum {
  ARMU_HOST_O_RDONLY = 0, ARMU_HOST_O_WRONLY = 1, ARMU_HOST_O_RDWR = 2, ARMU_HOST_O_ACCMODE = 3,
  ARMU_HOST_O_CREAT = 0100, ARMU_HOST_O_EXCL = 0200, ARMU_HOST_O_TRUNC = 01000, ARMU_HOST_O_APPEND = 02000,
  ARMU_HOST_O_DIRECTORY = 040000,  /* fail with ARMU_ERRNO_ENOTDIR unless the path is a directory */
  ARMU_HOST_O_NOFOLLOW = 0100000   /* fail with ARMU_ERRNO_ELOOP if the last component is a symbolic link */
};
enum { ARMU_HOST_SEEK_SET = 0, ARMU_HOST_SEEK_CUR = 1, ARMU_HOST_SEEK_END = 2 };
/* stat, utimens, chmod and chown flags (AT_SYMLINK_NOFOLLOW of Linux): the symbolic link itself, not its target */
enum { ARMU_HOST_AT_SYMLINK_NOFOLLOW = 0x100 };
/* Mount flags in armu_host_stat.reserved[0], with the Linux statfs values. */
enum { ARMU_HOST_ST_RDONLY = 1 };
enum { ARMU_HOST_CLOCK_REALTIME = 0, ARMU_HOST_CLOCK_MONOTONIC = 1 };
/* unlink flags (AT_REMOVEDIR of Linux): remove an empty directory */
enum { ARMU_HOST_AT_REMOVEDIR = 0x200 };
enum { ARMU_HOST_POLL_IN = 1, ARMU_HOST_POLL_OUT = 4, ARMU_HOST_POLL_ERR = 8, ARMU_HOST_POLL_HUP = 16, ARMU_HOST_POLL_RDHUP = 0x2000 };  /* poll: the values of Linux poll events */
/* connect: the kinds of destination. ARMU_HOST_STREAM_TCP: name is 18 bytes, an IPv6 address (an IPv4 address a.b.c.d as ::ffff:a.b.c.d) and the port, both in
   network byte order. The other values are reserved. */
enum { ARMU_HOST_STREAM_TCP = 1 };
/* connect: ARMU_HOST_STREAM_UNIX: a destination named by a path, which the embedder answers itself (a key-value store, a metadata service, a logging sink: what is
   not a network socket). name is the path, absolute with "." and ".." resolved and no NUL, as the layer resolved it in the guest's file system. It is the kind of a guest's connect
   on an AF_UNIX (AF_LOCAL) stream socket.
   Which paths the host is asked about: those of a guest connect(2) that name no socket of the run, in the guest's file system, that is a path where there is no file
   at all, or a file of type socket (the host's own: the files of the run's sockets are regular files to the host). A regular file or a directory there, an
   abstract name (a leading NUL) and a path under a file that is no directory (ENOTDIR) are the kernel's answers, whatever the host has; the host is not asked.
   A path whose directory is missing counts as a path with no file: the host is asked.
   A guest that probes /var/run/docker.sock or /dev/log is asked about, and the default of every host must be to serve nothing: a host answers
   ARMU_ERRNO_ENOENT for a path it does not serve (also ARMU_ERRNO_ENETUNREACH, as a host that does not know the kind, and ARMU_ERRNO_ENOSYS for a table with
   no streams), and the layer gives the guest what a kernel does: ENOENT for no file, ECONNREFUSED for a socket file nobody listens at. Another errno of
   the host (ARMU_ERRNO_ECONNREFUSED, ARMU_ERRNO_EACCES, ...) reaches the guest as it is, and the first status can fail the connect the same way. A table
   without streams answers ENOENT for the missing path, and stops the run by name at a socket file of the host (a listener may be there, which it cannot say).
   The stream is the stream of ARMU_HOST_STREAM_TCP in everything after connect: the same read, write, poll, shutdown and close, the same half-close, reset and
   "not now", and the same rule for a snapshot (the guest sees a reset). A connect_status that is not final when the guest does not wait is EINPROGRESS (a
   kernel's local connect is made at once: a host that can answers at once). The guest sees the path it gave as the name of its peer (getpeername), an unnamed
   socket of its own (getsockname), and as SO_PEERCRED a process id 0, the user 65534 and the group 65534, on every host: the other end is no process of the run.
   The stream carries bytes alone: a send of a descriptor (SCM_RIGHTS) on it is ETOOMANYREFS, and the credentials of
   SCM_CREDENTIALS are checked and not sent (linux.h, "Ancillary data"). */
enum { ARMU_HOST_STREAM_UNIX = 2 };
/* datagram: the kinds of endpoint. ARMU_HOST_DATAGRAM_UDP: a destination and a source are 18 bytes, in the form of ARMU_HOST_STREAM_TCP. The other values are reserved. */
enum { ARMU_HOST_DATAGRAM_UDP = 1 };
/* shutdown: how, a value. The first three are SHUT_RD, SHUT_WR and SHUT_RDWR of Linux; ARMU_HOST_SHUT_RESET is the table's own: abort the connection. */
enum { ARMU_HOST_SHUT_RD = 0, ARMU_HOST_SHUT_WR = 1, ARMU_HOST_SHUT_RDWR = 2, ARMU_HOST_SHUT_RESET = 3 };
#define ARMU_HOST_ID_KEEP UINT32_MAX                       /* chown: leave the user or the group as it is */
#define ARMU_HOST_TIME_OMIT INT64_MIN                      /* utimens: leave this time as it is */

/* 96 bytes, little-endian. mode holds the Linux st_mode bits: the file type in 0170000 (0100000 regular, 0040000 directory, 0120000 symbolic link,
   0020000 character device, 0010000 FIFO) and the permissions in 07777. Times are nanoseconds since 1970-01-01 UTC. uid and gid are the owner as the
   host stores it (0 for a file nobody changed the owner of, in a host that keeps none). rdev is the device number of a character device in the encoding
   of the stat structure of AArch64 Linux, (major << 8) | (minor & 0xff) | ((minor & ~0xff) << 12), and 0 for any other file. A symbolic link has size
   the length of its target, a file or a device its size in bytes (0 for a device), and nlink the number of names the file has (0 after the last was
   removed and a handle still holds it). On fstat of an open regular file or directory, file_identity is for snapshot restore and for a MAP_SHARED mapping of the file (linux.h, "Shared files"). Zero means that the host cannot prove
   the file's identity after its handle closes. UINT64_MAX means the host guarantees that this inode is never reused for another file in the file system
   supplied at restore. Otherwise it is a persistent generation of this open file: the same through all its hard links and changes of contents and metadata,
   and different for another file that can have the same inode. Use the same identity provider across hosts and process restarts. file_identity and reserved
   are zero when the host is called. On stat and fstat the host may set reserved[0] to ARMU_HOST_ST_RDONLY for a file or directory on a
   read-only mount. A host with multiple mounts can set reserved[1] to a stable mount id, distinct even for bind mounts of the same
   file system. Zero names the default mount. Leave reserved[2] zero. Report the mount of the object stat describes, including the link
   itself with ARMU_HOST_AT_SYMLINK_NOFOLLOW.
   The layer checks the directory for changes to entries and the file for changes to its contents or metadata. The host must still refuse
   writes to a read-only mount. A host can leave file_identity alone. The guest's stat and directory entries report ino as before. */
typedef struct {
  uint64_t ino, size;
  int64_t atime_ns, mtime_ns, ctime_ns;
  uint32_t mode, nlink;
  uint32_t uid, gid;
  uint64_t rdev;
  uint64_t file_identity;
  uint64_t reserved[3];
} armu_host_stat;

/* 96 bytes, little-endian: the facts of the file system a path is on, in the fields of the Linux statfs structure. type is a file-system magic number of
   Linux (0x01021994 for a host that has none to name); blocks, bfree and bavail count units of frsize. A host that does not bound its space reports a
   fixed size and counts what is stored against it, so that two runs read the same numbers. reserved is zero when the host is called, and a host leaves it alone: a member defined there later reads 0 as what this version does. */
typedef struct {
  uint64_t type, bsize, blocks, bfree, bavail, files, ffree;
  uint32_t namelen, frsize;
  uint64_t reserved[4];
} armu_host_statfs;
/* What a guest's ioctl asks of a host (armu_host.ioctl). */
typedef struct {
  int64_t pid, tid;       /* the caller: tid pairs a repeated call with the operation it started */
  uint64_t request;       /* as the guest passed it, the low 32 bits */
  uint64_t arg;           /* as passed: a value, or a guest address (zero-extended for an ELF32 caller) */
  uint32_t bits;          /* 32 or 64: the ELF class of the caller */
  uint32_t status;        /* the O_* status flags of the open file, O_NONBLOCK among them */
  uint64_t reserved;      /* 0 */
} armu_host_ioctl_call;

/* The sizes are fixed, as the layout is checked where the language can (cpu.h). */
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_host_stat) == 96, "armu_host_stat is 96 bytes for good");
static_assert(sizeof(armu_host_statfs) == 96, "armu_host_statfs is 96 bytes for good");
static_assert(sizeof(armu_host_ioctl_call) == 48, "armu_host_ioctl_call is 48 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_host_stat) == 96, "armu_host_stat is 96 bytes for good");
_Static_assert(sizeof(armu_host_statfs) == 96, "armu_host_statfs is 96 bytes for good");
_Static_assert(sizeof(armu_host_ioctl_call) == 48, "armu_host_ioctl_call is 48 bytes for good");
#endif

/* A signal or probe for a process outside the run (armu_host.kill). The layer fills this structure. New members go at the end.
   The host reads only members covered by size and ignores any extra bytes. */
typedef struct {
  uint32_t size;             /* sizeof(armu_host_kill_call) in the layer */
  int32_t pid;               /* positive target process id */
  uint32_t sig;              /* 1 to 64, or 0 to probe */
  int32_t sender_pid;        /* guest process id */
  uint32_t sender_uid;       /* real user id */
  uint32_t sender_euid;      /* effective user id */
  uint32_t sender_cap_kill;  /* 1 if CAP_KILL is effective, 0 otherwise */
} armu_host_kill_call;

/* One process exit (armu_host.process_exit). The host reads only members covered by size. New members go at the end.
   The signal fields are those a handler would see in siginfo, all zero on a normal exit.
   SI_USER, SI_TKILL and SI_QUEUE carry the sender's si_pid and si_uid. Both are zero for signals
   from armu_linux_send_signal and for all other signal codes. */
typedef struct {
  uint32_t size;           /* sizeof(armu_host_process_exit) in the layer */
  int32_t pid;             /* process that ended */
  int32_t tid;             /* thread that took the fatal signal, even for a process-directed signal, or 0 if none */
  uint32_t wstatus;        /* complete wait4 word, including the core bit */
  int32_t signal_code;     /* si_code, SI_KERNEL (0x80) for an out-of-memory kill or an invalid or unwritable signal frame */
  uint64_t fault_address;  /* si_addr for a fault, 0 otherwise */
  int32_t sender_pid;      /* si_pid */
  uint32_t sender_uid;     /* si_uid */
  char comm[16];           /* NUL-terminated name of the leader, even after its exit */
  char thread_comm[16];    /* NUL-terminated name of the receiving thread, empty for tid 0 */
} armu_host_process_exit;

/* One host-only socket. Zero-initialize the row and set size to sizeof(armu_host_sock_diag). New fields go at the end.
   For AF_UNIX the fields follow unix_diag_msg and UNIX_DIAG_NAME in sock_diag(7). The layer reads the row only during emit. */
typedef struct {
  uint32_t size;
  uint8_t family;          /* udiag_family, the requested Linux address family */
  uint8_t type;            /* udiag_type, SOCK_STREAM (1), SOCK_DGRAM (2) or SOCK_SEQPACKET (5) */
  uint8_t state;           /* udiag_state, TCP_ESTABLISHED (1), TCP_CLOSE (7) or TCP_LISTEN (10) */
  uint32_t inode;          /* udiag_ino, zero for a connection awaiting accept */
  uint32_t name_len;       /* UNIX_DIAG_NAME payload length in bytes, zero for an unnamed socket */
  uint8_t name[108];       /* sun_path bytes, including any newlines. A leading NUL marks an abstract name and counts in
                              name_len along with any embedded NULs. A pathname may include one trailing NUL. */
} armu_host_sock_diag;

typedef struct armu_host_sock_rows armu_host_sock_rows;
typedef int32_t (*armu_host_sock_emit)(armu_host_sock_rows *rows, const armu_host_sock_diag *socket);

/* The table. Start from ARMU_HOST_INIT, which sets size, and fill the functions; armu_linux_new (linux.h) copies the table: it reads size first
   and of the table only its first size bytes. The table grows at its end: a table that ends before a function is that of a host built with older
   headers, and that function is NULL; a function this library does not know, in a longer table, is never called. A size below 4, above 65536 or
   not 4, 8 or 8 plus whole function pointers is ARMU_ERR_SIZE; reserved not 0 is ARMU_ERR_ARG.
   Required and optional. A function is required unless it is named here, and a table in which a required one is NULL is ARMU_ERR_ARG from
   armu_linux_new, not a failure at its first use. The optional ones, and what the layer does for a NULL:
     sleep                               as a host that answers ARMU_ERRNO_EAGAIN: it does not sleep, and armu_linux_step returns ARMU_LINUX_WAIT.
     poll                                as a host whose streams never say "not now": every event asked is ready.
     link                                as a host that answers ARMU_ERRNO_ENOSYS: the layer stops by name at a guest's link.
     connect, connect_status, shutdown   no streams ("Streams" above): the three come together, and one of them NULL is all of them NULL.
     open_datagram, sendto, recvfrom     no datagrams ("Datagrams" above), likewise.
     ioctl, mappable                     no devices of the host ("Devices of the host" in linux.h): with armu_linux_config.host_devices 1, ioctl NULL is
                                         ARMU_ERR_ARG from armu_linux_new; mappable NULL answers ARMU_ERRNO_ENODEV.
     kill                                ARMU_ERRNO_ESRCH.
     job_change, process_exit            no notification.
     sock_diag                           no additional socket rows. */
typedef struct armu_host {
  uint32_t size;      /* sizeof(armu_host) as the host compiled it: the first member in every version */
  uint32_t reserved;  /* 0, else ARMU_ERR_ARG */
  void *user;  /* passed back as the first argument of every function */
  /* Read or write at most n bytes at the position of fd and advance it. They return the number of bytes moved. A read returns 0 at the end of the file.
     ARMU_ERRNO_EAGAIN from an inherited stream is "not now" (above). ARMU_HOST_FETCH_FIRST from a file opened by its path is "fetch first" (above): nothing moved. */
  int32_t (*read)(void *user, int32_t fd, void *buf, size_t n);
  /* ARMU_ERRNO_EPIPE from write means the read end is closed. The writing guest thread gets SIGPIPE. If the call returns, it reports
     the bytes already written by this system call, or EPIPE if none were written. */
  int32_t (*write)(void *user, int32_t fd, const void *buf, size_t n);
  /* Move the position of fd and return the new position. ARMU_ERRNO_ESPIPE for a stream. On a directory only offset 0 with ARMU_HOST_SEEK_SET is valid: it rewinds readdir. */
  int64_t (*seek)(void *user, int32_t fd, int64_t offset, int32_t whence);
  int32_t (*close)(void *user, int32_t fd);
  /* Open a file or a directory and return its host fd. mode holds the permission bits of a file that ARMU_HOST_O_CREAT creates (the layer has applied
     its umask). A file opened with ARMU_HOST_O_APPEND has a position like any other: reads start there, and every write goes to the end of the file
     and leaves the position there. */
  int32_t (*open)(void *user, const char *path, size_t path_len, uint32_t flags, uint32_t mode);
  /* The layer walks a path of the guest itself where it has to (a ".." in it, a process without the privilege, a link at its end that it checks the way
     through): it asks stat (with ARMU_HOST_AT_SYMLINK_NOFOLLOW) once for each name of the path and readlink once for each symbolic link it follows, and at most 8192
     calls in all for one path, whatever the path (a path that needs more is ARMU_ERRNO_ENAMETOOLONG to the guest). The bound is on the number of calls:
     a host whose stat and readlink take time linear in the length of the path keeps one lookup short, and one that walks the path again from the
     root for each of its names makes each of those calls cost the square of the depth. */
  int32_t (*stat)(void *user, const char *path, size_t path_len, uint32_t flags, armu_host_stat *out);
  int32_t (*fstat)(void *user, int32_t fd, armu_host_stat *out);
  /* Copy the next entries of the directory fd into buf, whole records only, and return the bytes used. 0 means the end of the directory.
     One record is: ino (8 bytes, little-endian), name_len (2 bytes, little-endian), type (1 byte, the st_mode file type shifted right by 12), then name_len
     bytes of name. The host does not list "." and "..", lists each name once in an order of its own that does not change between two listings of an
     unchanged directory, and a name made or removed while the listing is going on may or may not appear. A buffer too small for the next record is ARMU_ERRNO_EINVAL. */
  int32_t (*readdir)(void *user, int32_t fd, void *buf, size_t n);
  /* Nanoseconds of the clock id: since 1970-01-01 UTC for ARMU_HOST_CLOCK_REALTIME, since an arbitrary fixed point for ARMU_HOST_CLOCK_MONOTONIC. */
  int64_t (*clock)(void *user, int32_t id);
  /* Fill buf with n cryptographically secure random bytes. Returns 0. */
  int32_t (*random)(void *user, void *buf, size_t n);
  /* Create a directory with the permission bits mode (the layer has applied its umask). ARMU_ERRNO_EEXIST if the path exists, ARMU_ERRNO_ENOENT if the parent does not. */
  int32_t (*mkdir)(void *user, const char *path, size_t path_len, uint32_t mode);
  /* Remove a file or a symbolic link. With ARMU_HOST_AT_REMOVEDIR remove an empty directory instead. ARMU_ERRNO_EISDIR for a directory without the flag, ARMU_ERRNO_ENOTDIR for
     another kind with it, ARMU_ERRNO_ENOTEMPTY for a directory that has entries. An open handle of the removed file keeps it. */
  int32_t (*unlink)(void *user, const char *path, size_t path_len, uint32_t flags);
  /* Move a path as rename(2) does, replacing an existing target of a compatible kind. An open handle of the file that moves, or of the file that is replaced, keeps its file. */
  int32_t (*rename)(void *user, const char *from, size_t from_len, const char *to, size_t to_len);
  /* Set the access and modification times, in nanoseconds since 1970-01-01 UTC, or ARMU_HOST_TIME_OMIT to keep one. flags: ARMU_HOST_AT_SYMLINK_NOFOLLOW. A host keeps
     each time to the nanosecond: stat and fstat report the number that was set, a negative one (a time before 1970) too, until something
     changes the file's time. A host whose file system cannot store the number keeps it beside the file, as it keeps the owner. */
  int32_t (*utimens)(void *user, const char *path, size_t path_len, uint32_t flags, int64_t atime_ns, int64_t mtime_ns);
  /* Copy the target of a symbolic link into buf, at most n bytes, with no terminator, and return the bytes copied. ARMU_ERRNO_EINVAL if the path is not a symbolic link. */
  int32_t (*readlink)(void *user, const char *path, size_t path_len, void *buf, size_t n);
  /* Optional. Wait for ns nanoseconds (ns > 0) and return 0: the layer then takes the time as passed, whatever the clock reads. The wait suspends every
     process of the run, not only the caller. Or return ARMU_ERRNO_EAGAIN at once: armu_linux_step returns ARMU_LINUX_WAIT, the embedder waits as it
     chooses (the timeout_ns of the outcome says how long), and the deadline is judged by clock when it calls again. */
  int32_t (*sleep)(void *user, int64_t ns);
  /* Set the permission bits (07777, the set-user-id, set-group-id and sticky bits among them, which a host keeps and reports whatever its file system does;
     the type bits of a mode are not the host's to change) of the file at path, which is the target of a symbolic link
     unless flags has ARMU_HOST_AT_SYMLINK_NOFOLLOW (a link keeps 0777: ARMU_ERRNO_EPERM then), or of the open file fd. ARMU_ERRNO_ENOENT, ARMU_ERRNO_ENOTDIR, ARMU_ERRNO_ELOOP as stat. */
  int32_t (*chmod)(void *user, const char *path, size_t path_len, uint32_t flags, uint32_t mode);
  int32_t (*fchmod)(void *user, int32_t fd, uint32_t mode);
  /* Set the owner and the group of the file at path (as chmod follows links) or of the open file fd. ARMU_HOST_ID_KEEP leaves one as it is. A file,
     a directory or a symbolic link that a guest creates has the owner 0:0 until the layer, right after the creation, gives it the file-system ids of the
     creating process (the group of the directory it is in when that has the set-group-id bit, which a new directory has too): through fchown on
     the handle that created a file, by path for the others. */
  int32_t (*chown)(void *user, const char *path, size_t path_len, uint32_t flags, uint32_t uid, uint32_t gid);
  int32_t (*fchown)(void *user, int32_t fd, uint32_t uid, uint32_t gid);
  /* Make a symbolic link at path whose target is the target_len bytes of target, kept as given (it need not be a normalized path, or exist). The layer rejects an empty
     target with ARMU_ERRNO_ENOENT before calling this function. ARMU_ERRNO_EEXIST if the
     path exists, ARMU_ERRNO_ENOENT if its parent does not, ARMU_ERRNO_ENOTDIR if a component of the parent is not a directory. */
  int32_t (*symlink)(void *user, const char *target, size_t target_len, const char *path, size_t path_len);
  /* Optional. Make a second name, to, for the file from, which is not a directory (ARMU_ERRNO_EPERM). The file has one more name; ARMU_ERRNO_EEXIST if to exists, ARMU_ERRNO_ENOENT if from or
     the parent of to does not. If from is a symbolic link, the new name is of the link itself (as on Linux; the layer follows a link itself when the guest asks
     for it). A host whose file system would name the target instead (macOS) returns ARMU_ERRNO_ENOSYS, and the layer stops by name. */
  int32_t (*link)(void *user, const char *from, size_t from_len, const char *to, size_t to_len);
  /* Set the size of the open file fd, which was opened for writing: a smaller size drops the bytes beyond it, a larger one adds zeros. The position of fd
     does not change. ARMU_ERRNO_EINVAL if fd is not a regular file opened for writing, ARMU_ERRNO_EFBIG if the host cannot hold the size, ARMU_HOST_FETCH_FIRST
     ("Fetch first" above) if the host needs the contents first: nothing changed. */
  int32_t (*ftruncate)(void *user, int32_t fd, int64_t size);
  /* The facts of the file system of the file at path, which is the target of a symbolic link. ARMU_ERRNO_ENOENT, ARMU_ERRNO_ENOTDIR, ARMU_ERRNO_ELOOP as stat. */
  int32_t (*statfs)(void *user, const char *path, size_t path_len, armu_host_statfs *out);
  /* Optional. An endpoint of datagram is ready for ARMU_HOST_POLL_IN when a datagram has arrived and for ARMU_HOST_POLL_OUT when sendto would take one.
     Which of events an inherited stream, or a stream of connect, is ready for now: ARMU_HOST_POLL_IN when a read would return bytes or the end,
     ARMU_HOST_POLL_OUT when a write would take bytes, of those asked in events; with ARMU_HOST_POLL_HUP when the other side is gone and
     ARMU_HOST_POLL_ERR for a stream that failed, asked or not. A stream of connect that failed reports both, and ARMU_HOST_POLL_RDHUP, asked or not,
     once the host knows that the peer ended its side (a host may learn it only when the bytes before the end were read). A host whose streams
     never answer ARMU_ERRNO_EAGAIN returns events. It moves no bytes and does not wait. */
  int32_t (*poll)(void *user, int32_t fd, uint32_t events);
  /* Optional, the three together: a host without them has no streams ("Streams" above).
     Start a connection to the destination name of the kind (ARMU_HOST_STREAM_*) and return its host fd at once, without waiting for the peer: connect_status
     tells when it is made. ARMU_ERRNO_ENETUNREACH for a destination this host does not serve (also for a kind it does not know, or a name of another length; ARMU_ERRNO_ENOENT for a path of ARMU_HOST_STREAM_UNIX), ARMU_ERRNO_EMFILE when it has no fd left. The host chooses the
     local address and port, and the layer does not ask for them. */
  int32_t (*connect)(void *user, uint32_t kind, const void *name, size_t name_len);
  /* The state of a stream of connect: 0 once the connection is made and has not failed, ARMU_ERRNO_EAGAIN while it is being made, and the errno it
     failed with from then on (ARMU_ERRNO_ECONNREFUSED, ARMU_ERRNO_ETIMEDOUT, ARMU_ERRNO_EHOSTUNREACH, ARMU_ERRNO_ENETUNREACH; ARMU_ERRNO_ECONNRESET, ARMU_ERRNO_EPIPE for one that was made).
     It moves no bytes and does not wait. */
  int32_t (*connect_status)(void *user, int32_t fd);
  /* End a direction of a stream of connect and return 0. ARMU_HOST_SHUT_WR: the peer reads the end after the bytes written so far, and reads go
     on (the half-close). ARMU_HOST_SHUT_RD: what arrives from now on is dropped. ARMU_HOST_SHUT_RDWR: both. ARMU_HOST_SHUT_RESET: the connection is aborted and the peer sees
     a reset, which the layer asks for before the close of a socket that lingers for 0 seconds. A close without it sends the bytes written and
     then the end. */
  int32_t (*shutdown)(void *user, int32_t fd, uint32_t how);
  /* Optional, the three together: a host without them has no datagrams ("Datagrams" above).
     Make an endpoint for datagrams of the kind (ARMU_HOST_DATAGRAM_*) and return its host fd. ARMU_ERRNO_ENETUNREACH for a kind the host does not
     know, ARMU_ERRNO_EMFILE when it has no fd left. The host chooses the local address and port, and the layer does not ask for them. */
  int32_t (*open_datagram)(void *user, uint32_t kind);
  /* Send the n bytes of buf (at most 65535, and 0 is a datagram too) as one datagram from the endpoint fd to the destination name, and return n.
     ARMU_ERRNO_ENETUNREACH for a destination this host does not serve (also for a name of another length), ARMU_ERRNO_EAGAIN when there is no room now,
     ARMU_ERRNO_EMSGSIZE for a datagram longer than the host carries. A datagram the host took may still be lost. It does not wait. */
  int32_t (*sendto)(void *user, int32_t fd, const void *name, size_t name_len, const void *buf, size_t n);
  /* Take the datagram that arrived first at the endpoint fd: copy its first n bytes to buf and the name of its source to name (name_len is
     18), and return its whole length, which may be more than n: the bytes beyond n are dropped with the datagram. ARMU_ERRNO_EAGAIN when none has
     arrived. The layer takes a length above 65535 as 65535. It does not wait. */
  int32_t (*recvfrom)(void *user, int32_t fd, void *name, size_t name_len, void *buf, size_t n);
  /* Optional, and called only with armu_linux_config.host_devices 1 ("Devices of the host" in linux.h). The ioctl of a guest on fd, an inherited stream
     or a character device that the host opened by path. Returns the result of the ioctl (>= 0), a negated errno (ARMU_ERRNO_ENOTTY for a request the
     device does not know), ARMU_HOST_NOT_NOW (above), or ARMU_HOST_FETCH_FIRST exactly as armu_linux_ioctl_read or _write returned it, having changed
     nothing: the host reads its inputs and touches its output range before it acts, and the call is made again after the fetch (linux.h, "Devices of the
     host"). Any other value stops the run with ARMU_STOP_HOST. FIOCLEX, FIONCLEX and FIONBIO are the layer's and never come here. The guest memory of
     the call is reached by those two functions, from inside this one only. */
  int32_t (*ioctl)(void *user, int32_t fd, const armu_host_ioctl_call *call);
  /* Optional (NULL: ARMU_ERRNO_ENODEV), and called only with armu_linux_config.host_devices 1, for MAP_SHARED of a character device that the host opened by path. May the
     device fd be mapped at [offset, offset + len) with the protection prot (PROT_* of Linux)? 0 grants; ARMU_ERRNO_EINVAL or ARMU_ERRNO_ENODEV refuse, and any other
     negated errno is the answer of mmap. Any other value stops the run with ARMU_STOP_HOST. The host maps nothing: the pages are the process's own ("Devices of the host"
     in linux.h). */
  int32_t (*mappable)(void *user, int32_t fd, uint64_t offset, uint64_t len, uint32_t prot);
  /* Optional. The host checks existence and permission and sends the signal only for nonzero sig. The layer permits a signal
     within the run if the sender has effective CAP_KILL or either sender uid matches the target's real or saved user id. SIGCONT also permits a sender in the same session.
     The call is valid only during this function. Return 0 or a negated Linux errno (-4095 to -1). Other answers give the guest EIO.
     An invalid signal reaches the host as a probe (sig 0). For that probe 0 and -ARMU_ERRNO_EPERM give the guest EINVAL,
     and -ARMU_ERRNO_ESRCH remains ESRCH. After argument validation, rt_sigqueueinfo and rt_tgsigqueueinfo return ESRCH
     for a pid outside the run without calling the host. */
  int32_t (*kill)(void *user, const armu_host_kill_call *call);
  /* Optional. The stepping thread reports stops and continuations in transition order, even without a parent or SIGCHLD.
     pid and pgid identify the process and its group at the transition. wstatus is the wait4 word (signal << 8 | 0x7f for a stop,
     0xffff for a continuation). The callback observes the change only. It does not reenter the run. Send signals between steps.
     This hook omits exits and restoration of an already reported state. */
  void (*job_change)(void *user, int32_t pid, int32_t pgid, uint32_t wstatus);
  /* Optional. Once per process exit, including death by signal, on the stepping thread in transition order with job_change.
     Observe only, do not reenter the run. The event is valid only during the call. Its tid identifies the thread that took
     the signal even if sent to the process, or 0 for a normal exit or a kill without a receiving thread.
     No notice for exec, an individual thread exit, or a live process dropped when the run ends. Restoring a snapshot
     does not replay notices. */
  void (*process_exit)(void *user, const armu_host_process_exit *event);
  /* Optional. Report sockets outside the run for sock_diag_req.sdiag_family (AF_UNIX, 1, for /proc/net/unix and NETLINK_SOCK_DIAG).
     For an unknown family return 0 without emitting rows. NULL adds none. Called once when a nonempty read builds
     a snapshot, including on a read at offset zero. Later reads at nonzero offsets reuse the snapshot.
     Each AF_UNIX diagnostic dump also takes a snapshot. A failed dump replies with NLMSG_ERROR.
     Call emit(rows, &socket) synchronously on this thread for each socket. Neither argument may be retained.
     Return 0 on success, the first nonzero result of emit, or a negated Linux errno. A null or short row, a different
     family or an invalid type, state, name or result fails the read with EIO. If the snapshot exceeds the remaining
     memory budget, emit returns -ENOMEM. A failed read publishes no rows. */
  int32_t (*sock_diag)(void *user, uint8_t family, armu_host_sock_rows *rows, armu_host_sock_emit emit);
} armu_host;
#ifdef __cplusplus
/* As ARMU_LINUX_CONFIG_INIT (linux.h): the braces `{ sizeof(armu_host) }` draw -Wmissing-field-initializers. */
static inline armu_host armu_host_init_(void) { armu_host h = {}; h.size = sizeof h; return h; }
#define ARMU_HOST_INIT armu_host_init_()
#else
#define ARMU_HOST_INIT { .size = sizeof(armu_host) }
#endif

#ifdef __cplusplus
}
#endif
#endif

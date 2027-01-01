/* armuser linux: runs an AArch64 or little-endian ARM EABI Linux program (EABI version 1 or later), and the processes and threads it makes, in user mode.

   One armu_linux is one run: the initial process and its descendants. Each process owns a core engine, its guest memory, its stack,
   the brk and mmap bookkeeping, its fd table and its signal handlers; each of its threads is one cpu of that engine. The threads of all processes take
   turns on the calling thread inside armu_linux_step (no host thread is made): one runs until it waits, until its slice of instructions ends, or until it
   exits. A thread that loses its turn to another thread of its process loses its exclusive monitor, as at a thread switch of a kernel: its next
   store-exclusive fails. The layer reaches the outside only through the armu_host table (host.h).

   A run reports a made-up success only where this header says so: the vfork of a process with several threads, below, and the calls listed under
   "Taken without effect". It stops only where going on would compute something wrong without telling the guest: armu_linux_message
   names what it stopped at. A system-call number that no call has is ENOSYS. An unknown option, an unsupported flag and a call outside the layer's scope that a kernel itself may refuse fail with the
   errno that a kernel without the feature, or one asked by a process without privilege, gives. A reserved encoding and an instruction of a feature the
   engine does not report are SIGILL; a known gap of the core stops the run ("Faults", below).
   Processes. clone makes a process for fork (SIGCHLD alone) and for vfork (CLONE_VM | CLONE_VFORK | SIGCHLD), each also with CLONE_CHILD_SETTID and
   CLONE_CHILD_CLEARTID; CLONE_PIDFD gives the parent a pidfd of the child (EINVAL for a thread). Without SIGCHLD the parent is told nothing of the end of the child and takes it with __WCLONE or
   __WALL alone, until the child execs or passes to another parent. A thread is described below, and every other flag stops the run. The child gets a copy of the registers of the calling thread
   and of the mapped memory (shared memory is shared: see "Shared memory"), has that one thread, and shares the open files with their positions. The child of a vfork runs on the memory of its parent, and the calling thread waits until the child execs or exits: it then finds what the child stored. A signal for the
   waiting thread is acted on after that. The child may not make a thread, and a shared mapping that a fork could not share (see "Shared memory") that it made stops the run when it gives the memory back. A parent with several
   threads waits the same, but its child gets a copy: what that child stores does not reach the parent, so glibc's posix_spawn reports success there for a program that cannot be
   executed, and the child exits with status 127. A run has at most 1536 tasks. Each live thread counts once, including the first thread
   of each process. Each exited child awaiting collection counts once. At the limit, fork, vfork and thread creation all return EAGAIN.
   Fork charges copies of mapping metadata, descriptor tables and AArch32 page permissions to the run's memory budget before creating the child.
   A vfork that borrows the address space avoids the cost of copying it. Insufficient budget returns ENOMEM and creates no child.
   PR_SET_PDEATHSIG asks for a signal at the exit of the thread that made the calling process, also when its process goes on. A forked process and a new
   thread start with none. A change of an effective or a file-system id takes the request back, which the change of a file-system id to the effective one by
   execve is, and so does an execve that gives AT_SECURE 1 or gives a permitted capability back.
   ETXTBSY. execve of a file that a description of the run has open for writing (also a script's interpreter and the interpreter of an ELF file), and an
   open for writing, an O_TRUNC or a truncate of a file that a process of the run execed and still runs, fail with ETXTBSY. The program the embedder
   started the run with, and what is written from outside the run, are not seen.
   execve loads an ELF file into the calling process, read through the host, and leaves the calling thread as its only thread. The layer keeps no copy of
   the file: it reads it through once, a piece at a time, while the old program is there, so that a file that cannot be read or ends early fails the call
   (one that is not at hand is fetched, "Fetch"), and reads it again into the memory of the new program; a read that fails then, when there is no
   program to return to, kills the process with SIGSEGV. A program header table longer than 65536 bytes is ENOEXEC.
   A script (a file that begins with #!) runs its interpreter: the
   interpreter and the one optional argument of the first line come first, then the script as execve was given it, then the arguments after the first; AT_EXECFN and the name
   of the thread stay the script's. The interpreter may be a script itself, up to 5 levels (ELOOP after that), and a first line that cannot be parsed is ENOEXEC. A program with PT_INTERP is not linked by the layer, as a kernel does not link it: the layer loads the interpreter too (a missing one
   fails the call with its errno before the old program goes) and starts it at its entry with the program's AT_PHDR, AT_PHENT, AT_PHNUM and AT_ENTRY and
   its own base in AT_BASE, so that the guest's dynamic linker opens, maps and relocates the libraries as guest code. A file that is no ELF file for this layer (another
   machine, an object file, a header table that is not usable) fails the call with ENOEXEC, and an image that has no room in the memory with ENOMEM, before the
   old program goes; the file needs the execute permission of the class of the caller (any execute bit for root). A file with the set-user-id or set-group-id
   bit that would give ids the process does not have stops the run, unless the process may not gain privileges (PR_SET_NO_NEW_PRIVS). The interpreter goes below the stack.
   An AArch64 ET_DYN program starts near one sixteenth of the block up to 6 MiB, subject to alignment, preferring 6 MiB over a base in [4 MiB, 6 MiB).
   The loader leaves at least 48 MiB between the program and 64 MiB when the aligned image and that space fit below 64 MiB.
   A larger image starts at the first aligned base. The interpreter, stack and mappings above the program limit brk.
   An ARM EABI
   ET_DYN program starts one sixteenth of the way into memory, subject to alignment. The heap follows the program. The vector holds AT_PHDR, AT_PHENT, AT_PHNUM, AT_PAGESZ, AT_BASE, AT_FLAGS, AT_ENTRY, AT_UID, AT_EUID, AT_GID, AT_EGID,
   AT_PLATFORM, AT_HWCAP, AT_CLKTCK, AT_SECURE, AT_RANDOM, AT_HWCAP2 and AT_EXECFN; it has no vDSO (AT_SYSINFO_EHDR). AT_SECURE is 0 for the program
   the run starts with, and after execve what a kernel makes of the ids and the capabilities. wait4 and waitid report exits and requested stops
   (WUNTRACED or WSTOPPED) and continuations (WCONTINUED), with the processor time and peak memory the layer has for each child.
   WNOWAIT leaves the event available. A new transition supersedes the opposite report. SA_NOCLDSTOP suppresses the corresponding SIGCHLD. The run ends when the
   initial process exits, and the processes alive then are dropped.
   Threads. clone with CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD makes a thread: a cpu with a copy of the caller's registers,
   the stack given, and the caller's signal mask. CLONE_SYSVSEM, CLONE_SETTLS, CLONE_PARENT_SETTID, CLONE_CHILD_SETTID, CLONE_CHILD_CLEARTID and
   CLONE_DETACHED are honoured; a thread that would not share one of the five stops the run. Processes and threads draw their pids and tids from one
   sequence that wraps at 2^22 to 300 and skips numbers held by processes, threads, zombies, process groups, sessions, terminal foreground
   groups and SIGEV_THREAD_ID timers. exit ends the calling thread, and the process when it is the last one. exit_group ends
   the process. The exit of a thread walks its robust list (set_robust_list), up to a lock word it cannot reach, then zeroes the word of set_tid_address or CLONE_CHILD_CLEARTID and
   wakes one waiter on it. When a process ends, or runs another program, the lists of all its threads are walked if it shows shared memory or is
   the child of a vfork on its parent's memory; the initial process, whose end ends the run, if it shows a shared file. sched_yield gives the turn away. membarrier and rseq answer ENOSYS, as a kernel built without them does.
   Kernel release. uname reports Linux 5.10.0, with the machine aarch64 by default for both ABIs, or armv8l under PER_LINUX32. It is the baseline of the system-call table: a later call without a backport answers ENOSYS whatever its
   arguments, as a 5.10 kernel does, so that a program that probes for it goes on without it (fchmodat2, the Landlock calls). 5.10 is
   an LTS release in wide use and newer than what the supported C libraries need (glibc 3.2, musl and the runtimes of the tests 4.18 at most).
   The auxiliary vector likewise shows no AT_HWCAP or AT_HWCAP2 bit that Linux defined after 5.10 (crates/linux/src/table.rs lists each bit with its
   release), while the ID registers show what the engine's features say.
   The answers the tests compare with a kernel's are those of a newer kernel (tests/e2e/linux/expected/KERNEL): where an older call answers
   otherwise since 5.10, the layer gives the newer answer.
   The layer backports epoll_pwait2 and the flags MADV_POPULATE_READ, MADV_POPULATE_WRITE and RWF_NOAPPEND. The calls of 5.10 or older that the layer lacks fail with the errno the coverage report
   (cargo run -p armuser-linux --example syscalls) gives each, split there into out of scope (administration and privilege) and todo.
   Futexes. FUTEX_WAIT, FUTEX_WAKE, FUTEX_WAIT_BITSET, FUTEX_WAKE_BITSET, FUTEX_REQUEUE, FUTEX_CMP_REQUEUE and FUTEX_WAKE_OP. With
   FUTEX_PRIVATE_FLAG a futex is an address of the process. Without it, a word of shared memory ("Shared memory", "Shared files") is one futex for
   every mapping and process that shows it, named by the object or the file and the place in it, and any other word is an address of the process.
   A wake or a requeue takes waits of its own kind only: on an address of the process, one with the flag never reaches a wait without it.
   The wakes at the end of a thread (its robust list and its clear-child-tid word) are without the flag. Waiters wake in the order they began to wait. A timeout runs on the clock of
   the host: relative for FUTEX_WAIT, a point of the monotonic clock for FUTEX_WAIT_BITSET, or of the realtime clock with FUTEX_CLOCK_REALTIME.
   The priority-inheritance operations are ENOSYS.
   Waiting. A thread waits for a futex, for a sleep (nanosleep, clock_nanosleep), for a pipe, for a child or for the host (a read or a write of a
   standard stream or of a connection outside the run that the host answers with ARMU_ERRNO_EAGAIN, a connect it has not made yet, a wait for events on one), and the others run meanwhile. When every thread of every
   process waits, armu_linux_step asks the host to sleep until the earliest deadline (armu_host.sleep), or returns ARMU_LINUX_WAIT: when the host
   does not sleep, and when no wait has a deadline and a thread waits for the host. When no wait has a deadline and none is for the host, the run
   stops as a deadlock unless signal waiting is enabled or an outside terminal master can wake a foreground job.
   A stopped process takes no turns and keeps its waits. Its waits and their deadlines do not by themselves keep the run alive.
   Paths. The layer resolves relative paths, directory fds and "..", and hands the host absolute paths. The parent of a directory reached through a
   symbolic link is the parent of the directory the link leads to, and the working directory is the directory itself: for both the layer follows
   the links with the host's stat and readlink. The working directory, the directory descriptors and the other open files of the host follow every
   rename and removal the run makes: each names its file, not what has the old name, as /proc/PID/cwd and /proc/PID/fd read, and getcwd of a
   removed directory is ENOENT. A change from outside the run is not followed: calls act on what has the name. Renaming or removing /proc or /sys
   is EBUSY, as for a mount point. Where this differs from a kernel: "." of a removed directory (open, stat, chdir) and ".." past a removed
   parent are ENOENT, and below a directory whose path reached PATH_MAX every lookup is ENOENT.
   Events. epoll watches are level-triggered or edge-triggered (EPOLLET), with EPOLLONESHOT; with EPOLLEXCLUSIVE an event of a pipe, an eventfd
   or a socket of the run reaches one set whose waiter was blocked, and every other watch of the file is told as without it; a close or a shutdown is told to every watch. An edge is a wake-up of the file as a kernel counts them: bytes or a connection that arrive, room that appears where there
   was none, an expiry of a timerfd, a signal for a signalfd, a shutdown or a close of the other end. Of a stream of the host and of a
   connection or a datagram socket the host carries, the layer knows only what armu_host.poll says: such a file is reported again when it becomes
   ready after an epoll_pwait saw that it was not, and after the guest read from it or wrote to it, not when more arrives at a stream that was
   ready already. Sets nest five deep at most (ELOOP), and a call looks at each set once however many sets watch it.
   Pipes. A pipe has sixteen 4096-byte slots. A write of at most 4096 bytes goes in whole and may fit at the end of the last page.
   vmsplice into a pipe copies each page fragment of each vector element into its own slot and returns when the slots fill.
   splice between a pipe and a pseudoterminal uses the terminal line discipline in either direction. sendfile can
   copy from a regular file or memfd to a pseudoterminal and from a pseudoterminal to a pipe. A terminal offset gives ESPIPE.
   A read frees a slot only when it drains that page. Poll reports room when a slot is free. O_NONBLOCK and O_CLOEXEC are honoured.
   An eventfd read needs at least eight bytes and consumes the counter before copying the result to the guest. ppoll answers for pipes,
   reports a file of the host opened by its path as ready and an inherited stream as the host says (armu_host.poll). It waits for the given timeout,
   indefinitely or not at all. A signal mask supplied to ppoll, pselect6, epoll_pwait or epoll_pwait2 replaces the calling thread's mask for the wait.
   SIGKILL and SIGSTOP remain unblockable. A handler that interrupts the wait runs under the temporary mask with the usual handler additions.
   Its frame saves the mask from before the call for rt_sigreturn, and a call that returns without a handler puts that mask back.
   Sockets. Stream sockets of the local family (a path name or an abstract name) and of the two internet families connect the processes of one run:
   one listens and the others connect. Sequenced-packet sockets of the local family connect the same way, and datagram sockets of the local family
   send to a name without a connection (below). A connect of a local stream socket to a path where the run has no socket and the file system has no file, or has a socket
   file of the host, is a stream of the host (armu_host.connect with ARMU_HOST_STREAM_UNIX; host.h, "Streams"), like a connect outside to an internet address. The internet addresses of the run are the loopback addresses (127.0.0.0/8 and ::1) and the wildcard address,
   which means them. A connect to any other address is a connection outside the run, which the host makes (armu_host.connect; host.h, "Streams"):
   the layer keeps the socket and the host the bytes, a read or a write that the host answers with ARMU_ERRNO_EAGAIN waits or reports EAGAIN as one
   of a standard stream does, a connect that does not wait answers EINPROGRESS and SO_ERROR or the next connect tells how it ended, shutdown
   passes the half-close on, and a close that lingers for 0 seconds resets. A destination the host does not serve fails the connect with the
   host's errno, ENETUNREACH for a host without a network; a host table without connect stops the run by name there, as a bind to such an
   address always does. What the host reports as failed (refused, reset, timed out) the guest is told as a connection of the run tells a
   reset: the errno once, then the end, EPIPE and SIGPIPE for a write. An outside connection is not in the snapshot: after a restore its
   descriptor is a connection the peer reset (ECONNRESET), and a listening socket or a connection of the run is as it was. The address an
   outside connection leaves from is the host's, and the layer does not ask for it: getsockname reports the unspecified address of the family
   and the port the socket was bound to or one the layer chooses, the same on every host. A connect outside from a socket bound to a loopback address, and sendfile to
   an outside connection stop the run by name; FIONREAD and TIOCOUTQ there are ENOTTY. MSG_PEEK and poll keep the bytes they inspect in the layer
   for the receives that follow; a close that leaves some is a reset. On a socket of the run TIOCOUTQ tells the bytes sent that the other end
   has not read, of the local family, and 0 of the internet families. SO_RCVLOWAT sets the threshold for blocking stream receives and
   for read readiness of TCP connections, including those the host carries. TCP, UDP and local socket peeks advance a nonnegative
   SO_PEEK_OFF and reads move it back toward zero.
   TCP_NODELAY, TCP_CORK, SO_KEEPALIVE, the keep-alive times and the buffer sizes are kept and read back for every
   socket and are not passed to the host (host.h says why: nothing is held back). TCP_INFO (read only) tells tcpi_state, which a program tests to find a peer that
   went away (TCP_CLOSE for a socket that is not connected or whose two directions are done, TCP_LISTEN, TCP_ESTABLISHED, TCP_FIN_WAIT2 after the guest shut its
   writing, TCP_CLOSE_WAIT after the peer did), and a listener's queue and backlog; the layer models nothing else, so the timers, sizes, windows and counters that a kernel fills (rto, mss, pmtu,
   rtt, cwnd and the rest) are zero, and the length is the least of the one asked and 280, the structure of the pinned kernel. A connection of the run
   holds 65536 bytes each way or the TCP receive threshold if larger, and a port the layer chooses is the next free one from 32768, so that two runs name the same ports. A path name is
   an empty regular file that bind creates through the host table (armu_host.open): the layer shows it to the guest as a socket, refuses to open
   it, and finds its listener by the inode number the host reports for it. A host that did not make the name (a second host, or the host's own
   programs) sees an empty file, and a connect to it is refused, as a kernel refuses the name of a socket nobody listens at. The connections of the run, the
   bytes in them and the names are in the snapshot; a path name is found again after a restore if its path still has the inode number it had; after a restore onto a host where it has another one (or none) the run stops by name at the next call, since that file would otherwise be taken for the socket.
   Messages. A datagram or sequenced-packet socket of the local family (a raw one is a datagram socket) moves whole messages between the sockets of
   the run, with the answers of a kernel: socketpair, bind (a path name, an abstract name, which each type has of its own, or with no name one the
   layer chooses), connect, and for sequenced packets listen and accept. A receive takes one message and drops what does not fit (MSG_TRUNC,
   MSG_PEEK). A message waits until it is received: it takes of its sender's SO_SNDBUF what the pinned kernel takes for it, and a datagram socket
   that is not connected back to the sender takes 11 messages; a send that finds no room waits or is EAGAIN. A send is EMSGSIZE when the message is
   longer than SO_SNDBUF less 32 bytes. No send raises SIGPIPE. The messages are in the snapshot and count against the memory of the run. A socket
   of the host is reached by streams alone: a connect or a send of a datagram or sequenced-packet socket to one stops the run by name, as does
   sendfile to such a socket. A connect or a send to a path that does not exist answers ENOENT.
   Timeouts. SO_RCVTIMEO and SO_SNDTIMEO, in either of their two forms, end a receive, an accept, a send or a connect to a local listener that would
   wait, with EAGAIN, when that much time has passed on the monotonic clock of the host; a signal ends such a wait with EINTR whatever SA_RESTART
   says. A connect to an internet address and a splice do not look at them.
   Ancillary data. sendmsg and recvmsg of a local socket of the run carry descriptors (SCM_RIGHTS, at most 253 in a message; MSG_CMSG_CLOEXEC and MSG_CTRUNC as a
   kernel has them) and the sender's credentials (SCM_CREDENTIALS, for a socket with SO_PASSCRED), in the layout of the guest's ABI. A descriptor on its way is
   part of the snapshot, and is closed when the socket that would receive it closes, also when it can only be reached through sockets that no process holds.
   A sender whose user is not 0 and has more descriptors on their way than the sender may open gets ETOOMANYREFS, as does a send of one on a stream of the host.
   Credentials name a process, thread, process group or session of the run (ESRCH for another id). A stream of the host carries bytes alone: the
   credentials of a send are checked and not sent. A netlink socket takes SCM_CREDENTIALS as a local one does and answers SCM_RIGHTS with EINVAL. A socket of an
   internet family drops SCM_RIGHTS and SCM_CREDENTIALS. Another control message to such a socket stops the run by name.
   MSG_WAITALL can return a short read at EOF, on timeout or on interruption. recvmmsg checks its timeout after each message. An option the layer does not have is ENOPROTOOPT. SO_REUSEPORT is kept, but no port is shared: a second bind is EADDRINUSE. A socket of a kind or a family it does not have is refused:
   EPERM for packet and raw sockets of the other families, ESOCKTNOSUPPORT or EAFNOSUPPORT for the others.
   Datagram sockets of the two internet families send to addresses outside the run through the host (armu_host.open_datagram, sendto, recvfrom; host.h,
   "Datagrams"), which is how the resolver of a guest's C library reaches the name server of /etc/resolv.conf: a datagram goes whole with its
   destination, the answer comes whole with its source, and one longer than the buffer of the receive is cut (MSG_TRUNC). bind takes the
   wildcard address and the loopback addresses, connect keeps a destination and asks the host nothing, and FIONREAD tells the length of the next datagram. A datagram
   socket is in the snapshot with its name and its destination, and goes on after a restore with an endpoint of the new host; the datagrams
   that were on their way are lost. A datagram to a loopback address goes to the socket of the run bound there, in any process of the run, and is
   dropped when its receive queue is full, as a kernel drops it. recvmsg supplies requested packet information, original destination,
   hop count and traffic class for datagrams from the run. For datagrams from outside, the host supplies only the source and recvmsg
   omits those control messages. A receive that waits on a socket with no name that has sent nothing
   outside stops the run by name. A stream that its first
   send opens (TCP_FASTOPEN_CONNECT, sendmsg with MSG_FASTOPEN, as a resolver sends a query whose answer did not fit a datagram) connects as
   a connect that does not wait: EINPROGRESS, and no byte goes with it.
   Connecting a TCP socket to AF_UNSPEC disconnects it and leaves the descriptor available for another connect.
   A connection the embedder makes to a listening socket of an internet family is described at armu_linux_conn_open.
   Netlink. A socket of AF_NETLINK, type SOCK_RAW or SOCK_DGRAM, protocol NETLINK_ROUTE answers the dumps of RTM_GETLINK and RTM_GETADDR (every family, and
   the one of AF_INET or AF_INET6) with the one interface a guest has, the loopback interface "lo" with 127.0.0.1/8 and ::1/128, in the messages of the pinned
   kernel (RTM_NEWLINK or RTM_NEWADDR, each answer a datagram of its own, then NLMSG_DONE; a second request while a dump is not read is told EBUSY; the
   counters and the time stamps are zero): getifaddrs of the C libraries and the address sorting of getaddrinfo ask no more. Outside destinations are
   reached through the host, which names no interface. NETLINK_SOCK_DIAG answers SOCK_DIAG_BY_FAMILY dumps for AF_UNIX
   from the sockets of the run and armu_host.sock_diag. It filters by state and supplies type, state, inode and the
   requested UNIX_DIAG_NAME, then NLMSG_DONE. Other diagnostic requests receive NLMSG_ERROR.
   bind keeps the port and the groups (no group ever sends), getsockname and getpeername tell them. Another
   netlink protocol is EPROTONOSUPPORT. Another request is answered with an error message, EOPNOTSUPP for a question and EPERM for a change; a
   message to another port of the run or to groups is EPERM, and an option of SOL_NETLINK ENOPROTOOPT.
   Files the layer answers. The layer owns /proc/self, /proc/thread-self and the directories of each process and thread of the run,
   including children that have exited and have yet to be waited for. Unknown names in a live task's net directory go to the host,
   as do other numeric names under /proc and unanswered names under /proc/sys. Once a process or thread takes a number,
   lookups use its directory even if the host has the same number.
   Linux does not guarantee directory order. A listing of /proc keeps the fixed names first, then the run's pids in ascending order,
   then the remaining names of the host's /proc in host order. Each name appears once. The listing lasts until a rewind or close.
   Guest file calls reach the host's files under /proc like any other host files. A host that forbids writes, removals or renames
   there refuses those calls itself.
   A process of the run has exe, cwd, root, fd/, fdinfo/, cmdline and environ (as the program started with them), comm (a thread may write those of
   its process), stat, statm, status, maps, limits, auxv, cgroup ("0::/"), mounts, mountinfo, and task/TID/ with the files of a thread. The link of a descriptor
   whose file has no path reads pipe:[n], socket:[n], anon_inode:[eventfd] (eventpoll, timerfd, signalfd, pidfd, mqueue), "/memfd:NAME (deleted)", or /dev/null,
   /dev/tty, a pipe or a socket for a standard stream; opening the link gives a new end of a pipe, a new open file of a memfd, the same open file for a standard
   stream, and ENXIO for the others. The first program is given as bytes: its exe is the file that argv[0] names (searched along PATH) when that file has the
   same size as the program starts, and is not there otherwise. environ, auxv, maps, smaps, fdinfo and the links are read by the process itself, by one whose
   filesystem ids are the ids of the process, and by a privileged one; after PR_SET_DUMPABLE 0, only by itself and by a privileged one. The files keep their owner,
   and a change of ids does not clear "dumpable", so the layer lets some reads through that a kernel refuses.
   stat gives the byte bounds of code and data, the initial stack pointer and break, and the argument and environment ranges.
   Threads report the same layout and the same [stack] and [heap] in maps. A core without the bounds at exec leaves those fields zero.
   status has no VmPeak. smaps gives the sizes of the memory report (diagnostics.h) without Shared_Clean and Shared_Dirty: a fork copies, so the layer has no pages that a parent and its child share. It also
   lacks Private_Clean and Private_Dirty for a shared mapping and for every mapping of a file, the writable data of a program included (their written pages are not
   told apart), and Pss for a shared mapping: a sum over such a field leaves those mappings out. The inode numbers of these files fit 32 bits.
   /proc/net is a symbolic link to self/net. The net directory of a live process or thread lists only unix, with the AF_UNIX sockets
   of the run and those reported by armu_host.sock_diag. An open unix file survives the task's exit and reuse of its number.
   A zombie's net directory opens, but listing it gives EINVAL and looking up unix gives ENOENT. Num is zero. RefCount counts two references plus incoming peer
   references in the run. Host rows use three for connecting or connected sockets and two otherwise. Protocol is zero.
   TCP_LISTEN sets Flags to 00010000. TCP_ESTABLISHED gives St 02 for inode zero and 03 otherwise. Other states give St 01.
   /proc/meminfo, stat, cpuinfo, uptime, loadavg, version, cmdline, devices, fs, filesystems and mounts. Under /proc/sys/kernel the layer supplies
   ostype, osrelease, hostname ("armuser"), pid_max, random/uuid, random/boot_id, tainted, version, cap_last_cap, overflowuid, overflowgid,
   randomize_va_space, shmmax, shmall, shmmni, sem, msgmni, msgmax and msgmnb. Other entries under /proc/sys are vm/overcommit_memory,
   vm/max_map_count, vm/mmap_min_addr, fs/pipe-max-size, fs/file-max, fs/file-nr and user/max_user_namespaces. The limits describe the
   recorded kernel. The run still has its own memory and descriptor budgets. A process has uid_map and gid_map. MemTotal, MemFree and MemAvailable follow reported_memory_bytes.
   A field with no meaning here is 0. By default /proc/uptime, CLOCK_MONOTONIC, CLOCK_BOOTTIME and sysinfo uptime (rounded up to seconds)
   count from armu_linux_new or continue from the elapsed time of a core file. See monotonic_passthrough below.
   The three averages of loadavg are 0. Its thread counts are those of the run and its final field is the last pid or tid allocated.
   The processes field of stat counts the initial task and each successful process or thread creation. A core without these counters
   starts with the count and highest id of the tasks it names. stat and cpuinfo have one entry per configured
   processor: the time the threads have run is shared evenly between them, BogoMIPS is a constant, and Features are the hwcaps of the auxiliary vector (the list
   and the lines of an AArch32 process for one).
   /sys/devices/system/cpu lists cpu0 to cpuN, possible, present, online, offline and kernel_max ("511"), and /sys and the directories on the way to it can be
   listed where the host has none. Each cpu has a topology directory with one thread per core and all cores in one cluster and package.
   The layer supplies missing links from /dev/fd, /dev/stdin, /dev/stdout and /dev/stderr into /proc/self/fd and from /dev/shm to /tmp
   when the host has /tmp. A listing of /dev includes the host's entries, these links and the pseudoterminal entries described under
   "Terminals", each name once.
   The layer mounts its sysfs read-only. A write open there is EROFS. Except for comm, the files the layer supplies under /proc are read-only.
   A write open of net/unix fails with EACCES even for a privileged process. On the other read-only files under /proc, a privileged
   process can open for writing but the write fails with EIO, or EINVAL for status. Without file privilege the open fails with EACCES.
   A file is made when it is first read at position 0 and is charged to the memory budget while it is open.
   A core file does not carry them: a run started from a core is refused where the process held one open.
   Interfaces by ioctl. On a socket of any family SIOCGIFNAME, SIOCGIFINDEX, SIOCGIFFLAGS, SIOCGIFMTU, SIOCGIFHWADDR, SIOCGIFMETRIC, SIOCGIFTXQLEN, SIOCGIFMAP and
   SIOCGIFCONF answer for that same interface, and on an AF_INET socket SIOCGIFADDR, SIOCGIFDSTADDR, SIOCGIFBRDADDR and SIOCGIFNETMASK do (ENOTTY on the other families);
   any other name or index is ENODEV. The requests that change an interface are EPERM.
   Signals. The handlers belong to the process; the mask, the alternate stack (sigaltstack) and the signals of tkill and tgkill belong to a thread.
   SS_AUTODISARM disables the alternate stack on handler entry. rt_sigreturn restores it from the signal frame.
   For a positive id outside the run, kill and tkill ask armu_host.kill, as does tgkill when pid and tid are equal. Signal 0 checks
   existence and permission. An invalid signal reaches the host as signal 0. The guest gets EINVAL if the host answers 0 or EPERM,
   and ESRCH if the process is absent. A missing function gives ESRCH. Group signals and pidfds stay within the run.
   After argument validation, pidfd_open, rt_sigqueueinfo and rt_tgsigqueueinfo return ESRCH for a pid outside the run without asking the host.
   The host's files under /proc and its answers to signals are independent.
   kill of one process, a write to a pipe without a reader (SIGPIPE) and the exit of a child (SIGCHLD) send a signal to a process: the first of its
   threads that does not block it takes it. A signal can stop, resume or end the process. It can also be ignored or run a handler on a signal frame (struct rt_sigframe of AArch64
   Linux: siginfo, then a ucontext with the registers, the fpsimd record and after a memory fault the esr record), which returns through rt_sigreturn
   with whatever the handler changed in the frame; a blocked signal waits until it is unblocked. A system call that waits fails with EINTR when a
   handler interrupts it, or runs again with SA_RESTART (a sleep, a timed futex wait and a pseudoterminal read with an active deadline do not).
   SA_ONSTACK, SA_RESETHAND and SA_NODEFER are honoured. A handler without SA_RESTORER returns through two instructions (mov x8, #139; svc #0)
   that the layer writes in the tail of the siginfo, where the kernel's vDSO has its trampoline.
   An orphaned process group discards SIGTSTP, SIGTTIN and SIGTTOU with the default action. In other groups their default action
   stops the process, as SIGSTOP does in every group. SIGCONT resumes it even when blocked or ignored. SIGKILL ends it even while stopped. The siginfo of a signal the kernel sends (an interval timer) has no sender (si_pid and si_uid 0), and that of a child has the child's pid and real user. A signal that ends the
   initial process stops the run, and the message names the signal. A signal below SIGRTMIN that is sent while one of its number waits is not
   sent again, and the siginfo that waits stays; a real-time signal waits behind the others of its number, whoever sends it, up to 1024 for a
   process (EAGAIN to all senders but kill, whose signal is dropped). Setting an action that ignores a signal discards the ones that wait.
   What a guest makes the layer keep is charged to the memory budget of the run (the size of guest memory): an epoll watch costs 128 bytes, and EPOLL_CTL_ADD fails with ENOSPC, the answer of a kernel at max_user_watches, when the budget has no room.
   F_SETLKW fails with EDEADLK when its wait would close a circle of processes that wait for each other's record locks.
   The F_OFD_ commands lock for an open file instead of a process; its locks go when the file closes. No lease is granted: F_GETLEASE answers F_UNLCK.
   preadv2 and pwritev2 take RWF_HIPRI, RWF_DSYNC, RWF_SYNC and RWF_NOAPPEND; RWF_NOWAIT, RWF_APPEND, and RWF_NOAPPEND on a file opened with
   O_APPEND, stop the run by name. execveat with
   AT_EMPTY_PATH runs a file that its path still reaches, and stops the run for one that has none (a memfd, a removed file).
   Faults. A fault of guest code is the signal Linux sends, delivered at once to the thread that faulted with si_code and si_addr set: SIGSEGV for
   a read, a write or a fetch outside guest memory (SEGV_MAPERR, or SEGV_ACCERR where a mapping holds the address), SIGBUS for an alignment fault (BUS_ADRALN) and for a page past the end of shared memory (BUS_ADRERR), SIGILL for every undefined instruction (ILL_ILLOPC):
   an encoding the architecture leaves unallocated, UDF, an instruction of a feature the engine does not report (AT_HWCAP and the ID registers say it is absent,
   so a library may probe for it by executing one under a handler). A known gap of the core stops the run by name instead: a 32-bit instruction that is unpredictable or
   that the core does not support, and a form of a feature of its list that the decoder has no case for. SIGTRAP is
   for BRK (TRAP_BRKPT). pc in the frame is the faulting instruction, and a handler that moves it on continues. A thread that blocks or ignores the signal, or has
   the default action, ends its process by it, as the kernel does (killed by that signal); for the initial process the message then names the fault too: the
   instruction word, pc, and the feature when the core knows it. An mrs or msr of a system register that the engine does not report, or that a kernel does
  not let a program use, is SIGILL too.
   Memory. memory_bytes (armu_linux_config) sets the size of the logical block of a process. A process starts flat. Its direct region,
   [65536, 65536 + memory_bytes), holds the program, heap, stack and direct mappings. The next page stays free. Lazy areas start above
   that page and extend up to 2^47 on AArch64. A paged process has only lazy areas, from 65536 up to the same limit. The block supplies
   their pages. fork preserves the layout and execve starts flat again. The plain WebAssembly modules and 32-bit Emscripten back the block in pieces on first use.
   memory_bytes is also the limit of what the
   process holds, counted in 4 KiB pages, as the memory limit of a control group is: a mapping is granted whatever its size, as a kernel that
   overcommits grants it, and a page counts once it holds something. So no process makes the layer keep more than memory_bytes, and a snapshot never
   holds more than that for it. The memory budget of the run is a second limit of the same size, shared by the whole run: what the layer keeps outside guest
   memory for the guest (65536 bytes for each pipe, taken when it is made, the bytes of a socket, a queue, a file in memory, open host files, record locks, timers,
   queued signals, tables copied by fork, the System V objects and each direction of a connection from outside) may not sum to more than memory_bytes, and the call that
   would pass it fails with the errno of the kernel limit it stands for (ENOMEM, ENOBUFS, ENFILE, ENOSPC, EAGAIN or ENOLCK, by call) where a kernel would fail much later. It is not the budget of armu_linux_step, which counts instructions. A lazy area is a mapping whose pages get memory at their first touch: by default an anonymous mapping of 1 MiB or
   more, those that "Placement" below names, and a mapping that the direct region has no room or no free pages for. By default lazy areas lie above the direct region, from 2^47 down.
   Their pages use the page map of the core, which is slower to reach. The memory of such a page is a free page of the block: of the gap
   below the program first, then the lowest, and when the heap or a mapping of the direct region needs that page the contents move to another one.
   The stack is held whole from the start (one eighth of memory_bytes, at most 8 MiB), irrespective of when its backing is allocated. For page-by-page first touches see diagnostics.h, "First touch".
   A new anonymous mapping reads as zeros. On hosts that commit memory lazily, the layer avoids writing pages that are already zero.
   The touch that needs a page when none is free kills the process with SIGKILL, as a kernel kills a process over its limit: its parent sees the
   signal, and for the initial process the run stops and the message says so. A system call that writes to such a page does the same. mmap fails
   with ENOMEM only where the address space or RLIMIT_AS has no room, where the switch lacks memory, where the process has as many areas or mappings as a kernel allows (65530; mprotect and
   mremap answer ENOMEM too where they would pass it), or where a file has to be copied into pages that are not free. A fixed mapping beyond 2^47 stops the run by name on AArch64.
   A range past 2^48 returns ENOMEM. A nonzero hint names its page. A free range outside the guard gap and the main stack takes the mapping at that page.
   Automatic placement skips holes in the main stack. Regrowth into a hole keeps the same guard gap as MAP_GROWSDOWN.
   Placement. A flat process switches to paged when a free hint needs lazy placement in the direct region or the page just above it.
   So does a fixed request there for MAP_GROWSDOWN, a shared object, a mapping across the boundary or a lazy mapping that needs any free page there.
   A fixed private file mapping there with whole pages past the end of the file switches if the block has fewer free pages than
   the mapping needs. While direct, the block holds zero padding for those pages. Once paged, they take no memory and an access
   to one gives SIGBUS.
   Replacing program or interpreter pages switches too. MREMAP_FIXED and MREMAP_DONTUNMAP switch if either range reaches
   the direct region or the next page. Moving or unmapping
   program, interpreter, heap or main stack pages also switches, as does extending the image or stack. A same-size mremap
   without a move stays flat. A probe that cannot grow in place without MAYMOVE returns ENOMEM. An unmapped source returns EFAULT.
   The switch preserves addresses, bytes and held pages. It enforces protection throughout the address space, including on existing
   mappings. A fixed mmap over the main stack or brk heap stops by name, except a fixed anonymous mapping wholly inside the heap.
   MAP_FIXED_NOREPLACE maps at the address as MAP_FIXED does and answers EEXIST where a page of the range is mapped (Ruby's YJIT reserves its code region so,
   with PROT_NONE and mprotect later).
   MAP_HUGETLB answers as a kernel with no huge page reserved: ENOMEM, or EINVAL for a size, length or address no huge page could have (PHP's opcache then maps
   ordinary pages), also with MAP_NORESERVE. ITIMER_VIRTUAL and ITIMER_PROF count the time the process has run (CLOCK_PROCESS_CPUTIME_ID, on the
   host's monotonic clock), both the same, and send SIGVTALRM and SIGPROF when it has passed; a process that waits is not signalled.
   Taken without effect, where the guest can tell only by what does not happen: O_SYNC, O_DSYNC and O_DIRECT on regular files (the layer has no cache of its own to bypass), the
   locks of mlock and MS_INVALIDATE (nothing is locked or swapped by the layer's choice),
   F_SETOWN, F_SETOWN_EX and F_SETSIG (kept and read back; no SIGIO is sent), and a
   resource limit the layer does not enforce (kept and read back). F_SETPIPE_SZ keeps the capacity at 65536 bytes for requests up to that size.
   It returns EPERM for larger requests through 2^31 and EINVAL above that, using the low 32 bits of the argument.
   No SIGIO is sent, so F_SETFL or FIOASYNC that turns on O_ASYNC of a pipe, a socket, a character device or a standard stream stops the run; a file
   has nothing to signal and keeps the flag as its open gave it. F_SETFL that changes O_APPEND of a host file opens it again by its path, and stops
   the run for one that its path no longer reaches, one a shared mapping writes through, a directory or a device. A limit that would be passed without the layer noticing is not taken: lowering
   RLIMIT_CPU, RLIMIT_FSIZE, RLIMIT_DATA, RLIMIT_NPROC or RLIMIT_SIGPENDING below its default stops the run.
   Capabilities. A process has the sets of capabilities(7) and the securebits, one of each for all its threads, where a kernel keeps them for each
   thread. A process of user 0 starts with every capability and any other with none. capget, capset, the prctl options of the bounding and the
   ambient set, of the securebits and of PR_SET_KEEPCAPS, the setuid family and execve change them as a kernel does, and what a capability
   permits is asked of the effective set. A file has no capabilities of its own.
   Files. A file, a directory or a symbolic link a process creates belongs to its file-system ids (setfsuid, setfsgid, setuid), or to the group of the directory
   it is in when that has the set-group-id bit, which a new directory then has too; the layer gives the owner through the host table (host.h, chown) and the
   permission bits are the mode asked less the umask. O_NOATIME is for the owner of the file and for a process with CAP_FOWNER, and EPERM for the
   others (the layer keeps no access times). lseek SEEK_DATA and SEEK_HOLE of a regular file answer as a kernel does for a file system without holes: data to
   the end of the file, one hole there, ENXIO from the end on and for a negative offset, EINVAL for a directory.
   munmap and MAP_FIXED return replaced lazy pages to the block. MADV_DONTNEED leaves shared bytes intact and makes private anonymous pages
   read as zeros, returning lazy pages to the block. It reloads a private file mapping from the mapped offset, including zeros after the end of the file.
   It stops by name for the program, interpreter or a copy whose original
   file the layer cannot reopen and identify (including a mapping restored from a core file).
   MREMAP_FIXED with MREMAP_MAYMOVE moves mappings to the requested address, preserving contents and protection. A fixed move of private anonymous memory
   gives the pages new addresses without copying or taking more pages. The destination is a lazy area. MREMAP_DONTUNMAP requires MREMAP_MAYMOVE and equal page-rounded lengths. The source stays
   mapped with the same contents as after MADV_DONTNEED. Private anonymous pages there read as zeros on first touch.
   Growth of a file-backed load segment continues at the next file offset. If the layer cannot identify the original file,
   the new pages give SIGBUS on access, as do pages wholly past its end. For a program started from bytes that no guest file identifies,
   this also applies to the file pages left at the old address by MREMAP_DONTUNMAP. Growing an ordinary file mapping, moving a shared
   mapping of a regular file or keeping the source of a shared copy stops the run by name.
   fork copies private pages that hold something, and the child has the same lazy areas. mincore
   reports a page of a lazy area as in memory once it was touched and every page of the direct region that a mapping holds as in memory
   except whole pages of padding past EOF in a fixed private file mapping. A reservation that mprotect has not opened holds none
   (see diagnostics.h, "Memory report"). sysinfo reports
   the same total and free memory as /proc/meminfo (reported_memory_bytes); ru_maxrss of getrusage is the most the process held at a time. The lazy areas and
   the pages they hold are state of the process, inside the snapshot like the rest of it.
   mmap accepts private mappings, anonymous or of a file, anonymous MAP_SHARED mappings (see "Shared memory"), of a file (see "Shared files") and of
   a memory file (see "Memory files").
   Protection. In the lazy areas the guest is held to the protection of mmap and mprotect: a load, a store or an instruction fetch that it does not
   allow is SIGSEGV (SEGV_ACCERR), where PROT_WRITE and PROT_EXEC give reading too, and a private mapping of a file there is SIGBUS (BUS_ADRERR) on
   a page wholly past the end of the file. Outside lazy areas the loads, stores and instructions of the guest are not held to it. Direct memory stays
   accessible when mprotect takes the access away. A system call follows the protection in both: EFAULT for a buffer that it may not read or write.
   MAP_FIXED maps at its address. Without a fixed address or a usable hint these lie among the lazy areas at any size: a shared object (see "Shared memory"),
   a private anonymous PROT_NONE mapping without MAP_DENYWRITE (a guard page, or an arena to open later) and a mapping with MAP_GROWSDOWN. The
   first two lie in the direct region where the lazy areas have no room. A PROT_NONE mapping with MAP_DENYWRITE, as the loader of glibc makes for a
   library, is placed as any other mapping.
   A private anonymous mapping with MAP_GROWSDOWN that lies among the lazy areas grows down to the page of an access below it, while the mapping
   that grows stays within RLIMIT_STACK, and keeps 256 pages from an accessible mapping below; so do a signal frame, the buffer of read and write and
   a result that a system call copies out below it, and no other access of a system call. A mapping that stays direct does not grow. No hint places a
   mapping within the 256 pages below it, and mprotect with PROT_GROWSDOWN reaches its start. MAP_SHARED with MAP_GROWSDOWN is EINVAL.
   Where the guest has no memory in the direct region, at an address that no mapping holds or in a reservation that mprotect has not opened (a
   private anonymous PROT_NONE mapping: see diagnostics.h, "Memory report"), a system call fails with EFAULT, for a buffer it would read as for one it would
   write, and no byte moves; a read or a write whose buffer begins in memory and runs out of it moves the bytes that fit; a receive from a unix stream of the run takes each send (all the ranges of one writev or sendmsg) whole or not at all, and is EFAULT when the first
   does not fit (of the sends waiting on a stream, those past a bound on the record of their lengths count as one send); one from a TCP socket of the run takes nothing and is EFAULT; a datagram or a seqpacket is taken whole or is EFAULT (a buffer whose end is not below 2^48 is EFAULT first, as a kernel
   checks it); the count of a read or a write of a file is the whole of it, up to the end of the file and the end of the buffer's memory (for a read, of the memory that may be written), whether the buffer is in the block or in a lazy area. An instruction of the
   guest faults there once the process switches to the page map. Before the switch the direct region permits instruction accesses throughout. What it reaches is a
   page of the block of its own process, and nothing else: a free page, which holds zeros or what this program left there, or a page that holds
   a page of one of the lazy areas of the process, the same bytes the process has at another address. execve makes every page zero that a
   mapping, a lazy area or the loader had since the last execve, so its cost follows the memory the program used and not memory_bytes. Not covered:
   bytes that a program stored by an instruction at an address it never had a mapping for stay readable by the next program of the same process,
   by an instruction at such an address, until a mapping takes the page (a new mapping reads as zeros). No other process ever sees them.
   In the plain WebAssembly module, freeing a process clears every allocated piece while any run can snapshot it, including pieces touched only by
   instructions at unbooked addresses. Clearing the last run's pieces is deferred until the next run is created, before it can use or snapshot them. No memory of another process and none
   of the layer is in the block. With first_touch_frames set the instruction faults (see
   diagnostics.h, "First touch"). A file is read into a mapping when mmap is called (through the host's seek and read, the
   position of the file restored), so a later change shows in a private copy only on reload, and pages past the end of the file read as zeros in the direct region
   instead of raising SIGBUS. A private mapping of a file has what its shared mappings stored before mmap. These stop the run by name: fork of a process that holds a writable shared mapping of a device of the host, or a writable MAP_SHARED copy made
   over the heap or where the lazy areas have no room. Guest addresses below 65536 are unmapped, so address 0 faults.

   Shared files. A MAP_SHARED mapping of a regular file of the host shows a shared object of that file, which every mapping of the file in every
   process of the run shares: the file that fstat names by its st_ino and file_identity, through whatever descriptor. Its
   pages lie where the lazy areas lie. A page is read from the file at its first touch, with up to 15 pages after it, and counts against the memory
   budget of the run. A store is seen at once by every mapping, by a private mapping made later and by read, pread, readv, sendfile, splice and
   copy_file_range of the file; what write, pwrite, those calls into the file, ftruncate, truncate, fallocate, O_TRUNC and MADV_REMOVE change is seen
   by every mapping. The first store to a page marks it, and a marked page is written to the file, as far as the file goes, before one of those calls
   reads the file and at msync, fsync, fdatasync, sync_file_range, sync, syncfs, the end of the last mapping of the file (munmap, execve, exit), the
   end of the run and armu_linux_free. Other bytes stored past the end of the file never reach it. A touch of a page wholly past the end of the file is
   SIGBUS (BUS_ADRERR). mprotect and a store need PROT_WRITE of the mapping (EACCES for mprotect where the descriptor was not open for writing; SIGSEGV
   for a store, EFAULT for a system call). The layer writes through the descriptor that was mapped, or for one that appends through one of its own,
   opened by the file's name. A mapping without PROT_WRITE of such a descriptor shows the file also where no name leads to it, and
   mprotect adding PROT_WRITE to it then stops the run by name. A change of the file that the host makes from outside the run does not show in a page that was read. A host that does
   not take the whole of a write back stops the run with ARMU_STOP_HOST. A host page not at hand is asked for as that of a read is (paging.h). A
   snapshot holds the pages, and a resident limit does not evict them. armu_linux_core_write writes the core of a process with such a mapping, and armu_linux_exec_core refuses
   that core (ARMU_ERR_UNIMPL).
   A mapping of a file is a copy instead where the host gives it no identity (st_ino 0 or file_identity 0)
   or where the lazy areas have no room. A copy that can be written is refused: ENOMEM where there is no room, and a stop by name
   otherwise. While a copy lives, a write to its file, O_TRUNC of it, mprotect adding PROT_WRITE to it and an mremap that moves it stop the run by
   name. MAP_SHARED with PROT_WRITE of a file that is not a regular file stops the run by name.

   Shared memory. A MAP_SHARED mapping that is anonymous or of /dev/zero shows a shared object, of as many bytes as the mapping was made with. It
   uses a lazy area, whatever its size. It is the process's own memory instead for a fixed anonymous mapping over the heap or
   where the lazy areas have no room. A mapping of /dev/zero through a descriptor that is not open for writing shows no object either: it is zero
   memory, to which mprotect with PROT_WRITE and MADV_REMOVE answer EACCES.
   fork gives the child the same mapping of the same object: what either stores, the other reads. The object lives while a mapping of it does. A
   page of the object gets memory at its first touch by any process, counts against the memory budget of the run and not against the memory_bytes
   of a process (a touch that the budget has no room for kills the process with SIGKILL), and is freed with the last mapping. mremap may grow a
   mapping past the end of its object: a touch there is SIGBUS (BUS_ADRERR) for an instruction and EFAULT for a system call, and so is
   MADV_POPULATE_READ or MADV_POPULATE_WRITE (EFAULT). MADV_DONTNEED keeps the bytes; MADV_FREE and MADV_WIPEONFORK are EINVAL; MADV_REMOVE zeroes
   them. The pages of the objects are part of the memory the layer keeps: a snapshot holds them there, and a resident limit (paging.h) does not
   evict them.

   Memory files. The file of memfd_create is a shared object of the size of the file, which read, write and ftruncate reach and every MAP_SHARED
   mapping of the file shows, in every process that has the descriptor: by fork, or over a local socket. It lives while a descriptor or a mapping
   does, and its pages are those of "Shared memory". A touch of a page wholly past its end is SIGBUS, until the
   file grows over it: a private mapping made before shows what the file then holds there. It gets a copy of those bytes at once; in the lazy areas
   only while a quarter of memory_bytes stays free in its process, and a page there is no such room for stays SIGBUS. F_ADD_SEALS and F_GET_SEALS of fcntl and the
   flags MFD_ALLOW_SEALING, MFD_NOEXEC_SEAL and MFD_EXEC answer as in Linux; MFD_HUGETLB is ENOSYS. A mapping without PROT_WRITE keeps stores
   out: SIGSEGV for a store, EFAULT for a system call. An ic ivau through one mapping serves every address the bytes may be executed at.
   fallocate (mode 0, KEEP_SIZE and PUNCH_HOLE), MADV_REMOVE, fchmod, fsync and the advisory calls answer as for a file of tmpfs, seals
   included. Where the lazy areas have no room, a shared mapping is ENOMEM. The following operations stop the run by name.
   They include preadv, pwritev, sendfile, copy_file_range of the file and a splice that would move its bytes, SEEK_DATA and
   SEEK_HOLE, and fchown that gives it another owner. F_GET_SEALS of a regular file of the host that armu_host.statfs places on a tmpfs answers F_SEAL_SEAL.

   System V shared memory. A segment of shmget is a shared object of the size of the segment, and every shmat of it in every process of the run
   maps it, where the lazy areas lie. A fork attaches the segments of the parent in the child too. shmdt, munmap, execve and exit detach;
   shm_nattch counts the mappings, and a segment removed with IPC_RMID goes with the last of them. SHM_RDONLY keeps stores out as for a memory
   file. A low shmat address switches the process to paged. SHM_REMAP and SHM_EXEC stop the run by name.

   Host calls. With armu_linux_config.hostcall_region_size set, every process of the run has a hostcall region (cpu.h) and a thread that enters
   it ends the step with ARMU_LINUX_HOSTCALL: see "Host calls" below.

   Terminals. Where the host has no such entry, opening /dev/ptmx or /dev/pts/ptmx creates a pseudoterminal master. Its number N names the slave
   at /dev/pts/N until the master closes. While any pair remains open, the layer serves all of /dev/pts in place of the host's directory.
   The layer handles the line discipline, window size, foreground process group and job control for these pairs.
   With host_devices 1, a character device the host serves at /dev/tty keeps the initial session from acquiring a pseudoterminal. A new session
   can acquire one. A process with a controlling pseudoterminal sees it at /dev/tty even when the host has that name. Otherwise the host's entry
   takes precedence. With neither, opening /dev/tty fails with ENXIO.

   Devices of the host. With armu_linux_config.host_devices 1, a standard stream and a character device that the host opened by path, whose major
   number is not 1, are devices of the host. The layer forwards their ioctl requests to armu_host.ioctl, except FIOCLEX,
   FIONCLEX and FIONBIO, which the layer keeps. The host reads and writes the guest memory of the call with armu_linux_ioctl_read and
   armu_linux_ioctl_write, from inside that function. The layer translates no structure: the call says the ELF class of the caller (armu_host_ioctl_call.bits),
   and the host knows the layouts of its device. With the flag 0 the requests are answered as they are for any other file.
   Waiting. A read or a write of such a device waits for the host when it answers ARMU_ERRNO_EAGAIN, unless the descriptor has O_NONBLOCK; ppoll,
   pselect6 and epoll ask armu_host.poll what the device is ready for; ioctl waits when the host answers ARMU_HOST_NOT_NOW. All of these are the wait
   of a standard stream (host.h, "Not now"): no new outcome, and the host tells by armu_linux_notify or by calling armu_linux_step again. A character
   device with major number 1 never waits.
   Pages not at hand. Under a page source an ioctl whose host answered ARMU_HOST_FETCH_FIRST from an accessor is made again after the round, with the
   pages it needs on the list; the host is asked again with the same arguments. A host that answers it with no page missing stops the run with
   ARMU_STOP_HOST.
   mmap. MAP_SHARED of such a device that was opened by path asks armu_host.mappable (NULL: ENODEV). On 0 the mapping is zeroed pages of the process,
   which the guest owns and writes as it writes any memory, and the layer records the device on it: armu_linux_device_mappings lists them. The embedder
   reads the pages with armu_linux_mem_read and changes them with armu_linux_mem_write, between two steps; a write is seen at the next instruction of the
   guest. munmap, an in-place shrink with mremap, mprotect and execve keep the list true, and a snapshot holds it. MAP_PRIVATE of such a device,
   an mremap that moves or grows its mapping and a fork of a process that holds one that can be written stop the run by name. After a fork each process holds its
   own copy of a mapping that cannot be written, listed under its own pid. PROT_WRITE by mprotect over a mapping of a descriptor that is not open for
   writing answers EACCES, and over one that the host granted without PROT_WRITE stops the run by name.

   Host threads. The state of a run is touched by the thread in armu_linux_step alone: every system call, fault, signal and decision of the scheduler
   is made there. Host threads in armu_linux_worker_run only run guest code, a slice of one guest thread at a time, and hand back what ended it
   (see armu_linux_worker_run). Without them the step runs the guest code itself. */
#ifndef ARMUSER_LINUX_H
#define ARMUSER_LINUX_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/cpu.h"   /* armu_cpu_state, the registers of a thread in a host call */
#include "armuser/host.h"
#include "armuser/jit.h"    /* armu_jit_config, armu_aot_entry and armu_jit_counters, for the functions of compiled code */

#ifdef __cplusplus
extern "C" {
#endif

typedef struct armu_linux armu_linux;

/* armu_linux_config.memory_bytes of 0, and its least and greatest value. The greatest leaves the addresses above it, up to 2^47, to the lazy areas. */
#define ARMU_LINUX_MEMORY_BYTES_DEFAULT (UINT64_C(64) << 20)
#define ARMU_LINUX_MEMORY_BYTES_MIN (UINT64_C(1) << 20)
#define ARMU_LINUX_MEMORY_BYTES_MAX (UINT64_C(1) << 40)
/* armu_linux_config.code_chunk_insns of 0. It is not armu_config.code_chunk_insns of 0, which is ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE (cpu.h): in each
   structure 0 is the default of the one who reads it, and the two defaults differ because the guests do. */
#define ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT 32

/* The configuration of a run. Start from ARMU_LINUX_CONFIG_INIT, which sets size, then set host and what the program needs; every member left alone is 0,
   which is its default.
   Sizes. armu_linux_new reads size, the first member, and of the structure only its first size bytes. Unlike the structures of cpu.h, these two may gain a
   member in a later release. They grow at their end and nowhere else: a member keeps its place and its meaning, and a new one has 0 (in the table:
   NULL) for "as before". So a shorter structure is that of a caller built with older headers, and the members it does not have take their
   defaults; a longer one is that of a newer caller, and is taken if every byte this library does not know is 0 (ARMU_ERR_SIZE otherwise: the
   caller asks for what this library cannot do). A configuration whose size is below 4, ends inside a member or is above 65536 is ARMU_ERR_SIZE.
   The layer supplies the size of armu_host_kill_call and armu_host_process_exit. The host supplies the size of armu_host_sock_diag.
   All three grow only at the end (host.h).
   Each structure that one side fills for the other without a size (armu_page_source_totals,
   armu_fetch_request, armu_memory_run, armu_memory_process, armu_memory_mapping, armu_first_touch_totals, armu_first_touch_chain,
   armu_host_stat, armu_host_statfs, armu_host_ioctl_call, armu_device_mapping) keeps its size and its members in every release, as the structures of cpu.h do. */
typedef struct {
  uint32_t size;        /* sizeof(armu_linux_config) as the caller compiled it: the first member in every version */
  uint32_t code_chunk_insns;  /* armu_config.code_chunk_insns of the engine of every process (cpu.h): 32, 64, 128, 256 or 512, or
                           ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE (1024). 0 = ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT (32), this layer's default and not the
                           core's: a program under the layer brings an interpreter and libraries of which little runs, and whole pages hold about
                           twice the memory for them. An embedder whose guest spends its time in calls between functions of the same pages passes
                           ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE. Any other number is ARMU_ERR_ARG.
                           This field does not select the form of decoded pages on AArch32. */
  const armu_host *host;  /* armu_linux_new copies the table (host.h says how far it reads it): it need not stay valid, only what its user points to. NULL is ARMU_ERR_ARG. */
  uint64_t memory_bytes;    /* bytes of guest memory each process may hold: a multiple of 65536 from ARMU_LINUX_MEMORY_BYTES_MIN to ARMU_LINUX_MEMORY_BYTES_MAX that
                           fits the size_t of the build, or 0 for ARMU_LINUX_MEMORY_BYTES_DEFAULT. Any other value is ARMU_ERR_ARG; one the allocator cannot
                           give is ARMU_ERR_NOMEM. See "Memory" above. */
  uint32_t uid, gid;    /* reported by getuid, getgid, the auxiliary vector and stat */
  uint32_t first_touch_frames;  /* 0 = off, the default and the fast path. Otherwise the run records its first touches (see diagnostics.h, "First touch") with call chains
                           of at most this many frames, the program counter included: 1 to 128 (ARMU_ERR_ARG above). The run is slower. */
  uint32_t exact_budget;  /* 0 = off, the default: the cost of nothing. 1 = the schedule of the threads is a function of the instructions executed alone,
                           independent of the budgets the embedder passes to armu_linux_step (see "The turns" there for the guarantee and the cost). The
                           setting is state of the run: a snapshot restores it with the run. Any other value is ARMU_ERR_ARG. */
  uint64_t hostcall_region_size;  /* 0 = none, the default. Otherwise the bytes of the hostcall region of every process of the run, which begins at
                           ARMU_LINUX_HOSTCALL_REGION_LO for ELF64 (at most 2^47) or ARMU_LINUX_HOSTCALL_REGION_LO32 for ELF32 (at most 0xf000 at exec).
                           A larger region gives ARMU_ERR_ARG. See "Host calls" below. */
  uint32_t processors;  /* the processors the guest is told of: sched_getaffinity answers a mask of this many, and /sys/devices/system/cpu/online, possible
                           and present the range 0 to processors - 1. 0 = 1, the default; above 64 is ARMU_ERR_ARG. It is not the number of host threads that run the
                           guest: see armu_linux_worker_run. */
  uint32_t reserved;    /* 0; anything else is ARMU_ERR_ARG */
  uint64_t profile_period;  /* 0 = off, the default: the cost of nothing. Otherwise the run takes a profile (see diagnostics.h, "Profile"): each thread is sampled
                           each time it has run this many instructions, and every system call once. At most INT64_MAX (ARMU_ERR_ARG above); ARMU_ERR_NOMEM
                           when the allocator has no memory for the profile. Workers run with it. */
  uint64_t profile_limit;   /* With profile_period: the most bytes of tables the profile holds (profile.h, "Memory"); 0 = 64 MiB, the default. Above
                           SIZE_MAX or, with profiling enabled, 1 through 863 bytes is ARMU_ERR_ARG. The sample types require 864 bytes. */
  uint64_t direct_mmap;   /* 0 = off (default), 1 = try the direct region for eligible mmap calls as described at
                           armu_linux_set_direct_mmap. Any other value is ARMU_ERR_ARG. */
  uint32_t host_devices;  /* 0 (the default): ioctl, waiting and mmap treat these files as any other file. 1 = the devices of the host: see "Devices of the host" above.
                           1 with armu_host.ioctl NULL, and any other value, is ARMU_ERR_ARG. */
  uint32_t reserved2;     /* 0; anything else is ARMU_ERR_ARG */
  const char *cwd;      /* the working directory the program starts in: an absolute path of at most 4095 bytes, or NULL (the default) for "/".
                           armu_linux_new copies it, and armu_linux_exec, armu_linux_exec_read and armu_linux_exec_path enter it as chdir does: ARMU_ERR_HOST
                           when it cannot be entered. A relative or a longer path is ARMU_ERR_ARG. */
  const uint32_t *groups;  /* the supplementary groups of the initial process, groups_len of them; armu_linux_new copies them. 4294967295, the
                           id that stands for no change, among them is ARMU_ERR_ARG */
  uint32_t groups_len;  /* 0 (the default) to 65536; more, or a length other than 0 with groups NULL, is ARMU_ERR_ARG */
  uint32_t reserved3;   /* 0; anything else is ARMU_ERR_ARG */
  uint64_t reported_memory_bytes;  /* total RAM in bytes for sysinfo and /proc/meminfo only. Free and available RAM are the total less the
                                     bytes held by the calling process, down to zero. 0 (default) reports the size of its guest memory
                                     and the bytes free in it. This setting changes no allocation or limit. */
  uint64_t monotonic_passthrough;  /* 0 (default) counts from the start and resumes the saved clock after restore. 1 gives CLOCK_MONOTONIC
                                     and CLOCK_BOOTTIME the host monotonic reading unchanged, including after restoring a snapshot or
                                     starting from a core file. Uptime, /proc/stat btime and absolute monotonic deadlines use that origin.
                                     Changing this setting at core restart preserves the remaining time of interval timers. With 1 at
                                     both save and restart, ITIMER_REAL keeps its absolute deadline on the host monotonic clock, so use
                                     the same host time base. CLOCK_REALTIME is unchanged. Other values give ARMU_ERR_ARG. */
} armu_linux_config;
/* The layout is checked where the language can, as in cpu.h. */
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_linux_config) == offsetof(armu_linux_config, monotonic_passthrough) + 8 && offsetof(armu_linux_config, monotonic_passthrough) == 104 + 2 * sizeof(void *) && offsetof(armu_linux_config, reported_memory_bytes) == 96 + 2 * sizeof(void *) && offsetof(armu_linux_config, cwd) == 88 && offsetof(armu_linux_config, reserved) == 52 && offsetof(armu_linux_config, profile_limit) == 64 && offsetof(armu_linux_config, direct_mmap) == 72 && offsetof(armu_linux_config, host_devices) == 80, "armu_linux_config has no padding at its end");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_linux_config) == offsetof(armu_linux_config, monotonic_passthrough) + 8 && offsetof(armu_linux_config, monotonic_passthrough) == 104 + 2 * sizeof(void *) && offsetof(armu_linux_config, reported_memory_bytes) == 96 + 2 * sizeof(void *) && offsetof(armu_linux_config, cwd) == 88 && offsetof(armu_linux_config, reserved) == 52 && offsetof(armu_linux_config, profile_limit) == 64 && offsetof(armu_linux_config, direct_mmap) == 72 && offsetof(armu_linux_config, host_devices) == 80, "armu_linux_config has no padding at its end");
#endif
#ifdef __cplusplus
/* C++ has no designated members before C++20, and the braces `{ sizeof(armu_linux_config) }` draw -Wmissing-field-initializers. */
static inline armu_linux_config armu_linux_config_init_(void) { armu_linux_config c = {}; c.size = sizeof c; return c; }
#define ARMU_LINUX_CONFIG_INIT armu_linux_config_init_()
#else
#define ARMU_LINUX_CONFIG_INIT { .size = sizeof(armu_linux_config) }
#endif

/* What a step ended with: armu_linux_outcome.kind. The kinds are an open set: a later release adds members, and a program handles the kind it does not know
   (a new kind comes only to a caller that asked for it, as ARMU_LINUX_HOSTCALL does, and ARMU_LINUX_ENDED tells an ended run whatever the kind). */
enum {
  ARMU_LINUX_EXIT = 1,   /* the initial process called exit or exit_group. code is its status, 0 to 255. */
  ARMU_LINUX_SIGNAL = 2, /* a signal ended the initial process, as wait(2) reports a child killed by one. signal is its number, pid the process; flags has
                           ARMU_LINUX_CORE_DUMPED when the bit of wait(2) is set (the layer dumps no core, so it is not). armu_linux_message tells where a
                           fault happened, when a fault was the cause. */
  ARMU_LINUX_STOP = 3,   /* the run cannot continue. reason is one of ARMU_STOP_*, pid the process that was running, and armu_linux_message names what
                           stopped it. */
  ARMU_LINUX_YIELD = 4,  /* the budget ran out, or the turn of a thread ended, or a write to swap failed with the run above its resident limit
                            (paging.h, "Swap"). Step again to continue. */
  ARMU_LINUX_WAIT = 5,   /* every thread waits, for the host or for a deadline that the host did not sleep for. timeout_ns says for how long; step again
                           when that time has passed or the host has something new. */
  ARMU_LINUX_FETCH = 6,  /* the run needs contents the embedder holds elsewhere: the page source or the host answered ARMU_HOST_FETCH_FIRST (host.h).
                           armu_linux_fetch_requests lists the requests, fetches counts them, and pid is the process that asked; step again once they are at
                           hand. See "Fetch" below. It is not ARMU_LINUX_WAIT: no guest thread waits, no time of the guest passes, and nothing but the
                           contents lets the run go on. */
  ARMU_LINUX_HOSTCALL = 7 /* a thread entered the hostcall region; only a run whose armu_linux_config.hostcall_region_size is not 0 ever returns it. pid is the
                           process; armu_linux_hostcall tells the thread and the address, and the next step returns the thread to the guest. See "Host calls"
                           below. */
};
/* armu_linux_outcome.reason of ARMU_LINUX_STOP, an open set. The run is stopped by name. A program meets a reason it
   does not know as a stop still. */
enum {
  ARMU_STOP_UNIMPLEMENTED = 1, /* the guest used a system call, a flag or a signal action that the layer does not implement, or an instruction in a gap of the core */
  ARMU_STOP_DEADLOCK = 2,      /* every thread waits for what nothing in the run can end */
  ARMU_STOP_HOST = 3,          /* a function of the host table or the page source answered what the layer cannot go on with */
  ARMU_STOP_MEMORY = 4,        /* the memory of the module ran out where the layer has no errno to answer with */
  ARMU_STOP_INTERNAL = 5       /* the core or the layer met a state that its own rules rule out: never the embedder's misuse */
};
/* armu_linux_outcome.flags */
#define ARMU_LINUX_CORE_DUMPED 1   /* ARMU_LINUX_SIGNAL: the bit of wait(2) */
#define ARMU_LINUX_ENDED 2         /* ARMU_LINUX_EXIT, _SIGNAL and _STOP: the run has ended, and every later step fills the same outcome */
/* What armu_linux_step fills. The size is fixed at 64 bytes for good: a member that a later version adds takes the place of reserved, which the library writes
   as 0. A member that does not belong to kind is 0, except timeout_ns of ARMU_LINUX_WAIT, which is -1 when no wait has a deadline. */
typedef struct {
  uint32_t kind;       /* ARMU_LINUX_EXIT, _SIGNAL, _STOP, _YIELD, _WAIT, _FETCH or _HOSTCALL */
  uint32_t reason;     /* ARMU_LINUX_STOP: ARMU_STOP_* */
  int32_t code;        /* ARMU_LINUX_EXIT: the exit status */
  int32_t signal;      /* ARMU_LINUX_SIGNAL: the number of the signal, as Linux numbers it for AArch64 */
  int64_t timeout_ns;  /* ARMU_LINUX_WAIT: the nanoseconds until the earliest deadline of a waiting thread, as the host's monotonic clock read when the step returned,
                          or -1 when no wait has a deadline and only the host can end one (a deadline further away than the clock can count, a sleep of 2^63 ns, is
                          none). The deadline is judged by the host's clock at the next step. */
  int64_t pid;         /* ARMU_LINUX_SIGNAL, _STOP, _FETCH and _HOSTCALL: the process they concern */
  uint32_t fetches;    /* ARMU_LINUX_FETCH: the number of requests armu_linux_fetch_requests lists */
  uint32_t flags;      /* ARMU_LINUX_CORE_DUMPED and ARMU_LINUX_ENDED */
  uint64_t reserved[3];
} armu_linux_outcome;
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_linux_outcome) == 64, "armu_linux_outcome is 64 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_linux_outcome) == 64, "armu_linux_outcome is 64 bytes for good");
#endif
/* What a step with a budget is charged, beside instructions, for each system call, fault, signal acted on and turn of a waiting thread. */
#define ARMU_LINUX_CALL_COST 1024

/* Return values. The int32_t functions below return ARMU_OK or a negative ARMU_ERR_* code of armuser/cpu.h, and give a count through an out
   parameter. The exception is the functions of "Connections from outside", which return a count or a negated ARMU_ERRNO_E* number and never an
   ARMU_ERR_* code. A NULL handle or out pointer is ARMU_ERR_ARG where the function returns such codes. */
/* Makes a run with no program yet. ARMU_ERR_SIZE and ARMU_ERR_ARG as armu_linux_config says, ARMU_ERR_ARG also for a host table that lacks a
   required function (host.h), ARMU_ERR_NOMEM when the memory of the first process cannot be had. *out is NULL after an error. */
int32_t armu_linux_new(const armu_linux_config *cfg, armu_linux **out);
/* A call from a function of the host table, on the run that called it, is ignored, and so is one from the close that armu_linux_free itself calls
   for each open file: the run is not freed twice, and the other entry points answer as from inside armu_linux_step. A call while
   armu_linux_workers_attached is not 0 is ignored too, and the run stays as it was: stop the workers and call it again once they have left. */
void armu_linux_free(armu_linux *p);
/* Load the ELF file of n bytes, and its interpreter if it names one (read through the host), and build the initial stack: argc, argv, envp and the auxiliary vector. argv and envp are NULL-terminated arrays.
   ELF32 selects little-endian ARM EABI, version 1 or later (hard-float or soft-float). EABI version 0 gives ARMU_ERR_FORMAT.
   ARM EABI does not support attached workers, profiling, first-touch frames, core export or exec across ELF classes.
   argv[0] is also AT_EXECFN. Call it once, before armu_linux_step. On an error armu_linux_message names the reason. The codes: ARMU_ERR_FORMAT for a
   malformed ELF file (or interpreter), ARMU_ERR_UNIMPL for a well-formed one of a machine, class, byte order or type this build does not run,
   ARMU_ERR_NOMEM when the image, the arguments or the environment have no room, ARMU_ERR_HOST when the host failed or has not the interpreter (the message
   names the file and the errno), ARMU_ERR_STATE for a second exec and for one after the run has ended (ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or
   ARMU_LINUX_STOP), ARMU_ERR_ARG for a NULL file or handle, and ARMU_ERR_BUSY from a function of the host table, as for armu_linux_after_restore and
   armu_linux_drop_code_cache. */
int32_t armu_linux_exec(armu_linux *p, const void *elf, size_t n, const char *const *argv, const char *const *envp);
/* The program of armu_linux_exec_read: writes the n bytes at offset of the file to dst and returns ARMU_OK, or returns an ARMU_ERR_* code. It is
   asked only for ranges inside the size that was given, in any order, a byte more than once. */
typedef int32_t (*armu_linux_program_fn)(void *user, uint64_t offset, void *dst, size_t n);
/* armu_linux_exec of a program of size bytes that is read through read, with user as its first argument: the layer keeps no copy of the file and asks
   for at most 65536 bytes at a time, so that a program that is not in memory as one piece costs none. read is called only during the call, as a
   function of the host table is, and may not call a function of the run. The codes are those of armu_linux_exec, with ARMU_ERR_ARG for a NULL read
   and ARMU_ERR_HOST when read failed. */
int32_t armu_linux_exec_read(armu_linux *p, uint64_t size, armu_linux_program_fn read, void *user, const char *const *argv, const char *const *envp);
/* armu_linux_exec of the file at path, which is looked up through the host as execve looks it up: from the working directory, following links, with the
   execute permission a kernel asks of the user of the run, and through the interpreter a #! line names. argv is what the program gets (a script gets the
   arguments execve gives it) and path is AT_EXECFN. A file that is not at hand is asked for, unlike with the other two: ARMU_LINUX_FETCH (positive),
   with armu_linux_fetch_requests listing what is wanted; bring it and call again. The codes are otherwise those of armu_linux_exec, with ARMU_ERR_ARG
   for a NULL path, ARMU_ERR_HOST for a file that cannot be run (the message names it and the errno) and ARMU_ERR_UNIMPL for a set-user-id or
   set-group-id file that would give ids the process does not have. */
int32_t armu_linux_exec_path(armu_linux *p, const char *path, const char *const *argv, const char *const *envp);
/* Step the guest, all processes together, and fill *out with what ended the step (armu_linux_outcome): ARMU_OK, or ARMU_ERR_ARG for a NULL handle or out,
   ARMU_ERR_BUSY for a call from a function of the host table on the run that called it, and ARMU_ERR_STATE for a run that has no program yet (call
   armu_linux_exec first), with *out untouched. After an outcome of kind ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP every later call fills the
   same outcome.
   The turns. A thread runs for a stretch of instructions, then the next thread does. By default the core stops a stretch at the first check point
   past its budget (armu_cpu_run), so where a turn ends can depend on how the embedder splits a budget into steps: a guest run in steps of different
   sizes makes the same system calls in the same results, but threads and processes may interleave differently, and so may what they write.
   With armu_linux_config.exact_budget every stretch ends after exactly the instructions it was given, and a stretch that a step cut short goes on
   in the next step, so the schedule is a function of the instructions the guest ran alone: the same system calls in the same order whatever the
   steps are. It costs CPU time: the core runs with ARMU_RUN_EXACT, which counts every instruction and looks for a stop request at each. Measured on
   the plain WebAssembly module under Node: +10 to +13 percent for a shell fork and exec loop and for SQLite inserts, +34 for dd of 1-byte blocks, +40 for
   the boot of a Rails server, +46 for a pipe ping-pong between two processes and +51 for a compute loop of Ruby. Without it nothing is paid. What depends on the steps either way is the clock: the layer reads the host's monotonic
   clock around each piece of a thread that runs (for the CPU-time clocks and timers), so a host whose clock moves at each reading (the memory host of @armuser/linux)
   shows a different time for another split, and so does a timer that fires by that clock.
   The budget. With budget > 0 the call returns ARMU_LINUX_YIELD, if nothing ends it sooner, once its charges reach budget, whatever the guest does:
   a guest that makes a system call in every turn of a loop, one whose threads all sleep and one that computes are bounded alike. The charges are
   the instructions each thread was given to run, and ARMU_LINUX_CALL_COST for each system call, fault, signal acted on and turn of a waiting
   thread. The core does not count the instructions before an event, so a thread is charged what it was given: 128 instructions after a system
   call, then twice as many each time it used them up; that is at most twice what it ran, plus 128. So one call runs at most budget instructions
   (and up to 1024 on AArch64 or 2048 on AArch32 more for each entry into the core, unless exact_budget is set) and handles at most budget / ARMU_LINUX_CALL_COST + 1
   system calls. It
   returns as soon as the host functions it calls return: armu_host.sleep is the one that may take long, and a host that wants the call back
   answers it with ARMU_ERRNO_EAGAIN. budget = 0 is no limit: the call returns when the run ends, waits (ARMU_LINUX_WAIT) or needs contents (ARMU_LINUX_FETCH). */
int32_t armu_linux_step(armu_linux *p, uint64_t budget, armu_linux_outcome *out);
/* Selects placement for future mmap calls in every process of the run. 0 restores the default. With 1, a nonfixed, private
   anonymous mmap with address 0, exactly PROT_READ | PROT_WRITE, no MAP_NORESERVE and a page-rounded length of at least 1 MiB
   tries the direct region first while the process is flat. When the gap and free pages suffice, mmap returns a lower address and takes all its zeroed
   pages immediately. This can reduce room for brk and increase residency and peak memory. While flat, after munmap a guest load or store
   can still reach those addresses inside the block without faulting. Guest stores there leave decoded instructions cached:
   after modifying code the guest uses IC IVAU or the embedder calls armu_code_invalidate (mem.h).
   A request that cannot fit falls back to lazy placement. First-touch recording and page-source runs use the default policy.
   The usual mmap argument checks and resource limits apply. Returns ARMU_OK on success, ARMU_ERR_ARG for NULL or enabled > 1,
   or ARMU_ERR_BUSY while the run is executing. Existing mappings keep their placement. */
int32_t armu_linux_set_direct_mmap(armu_linux *p, uint32_t enabled);

/* What the last armu_linux_step was charged, as its budget counts (above), with ARMU_LINUX_CALL_COST for the host call that ended it
   (ARMU_LINUX_HOSTCALL). A step that returns before its budget (ARMU_LINUX_HOSTCALL, ARMU_LINUX_WAIT, ARMU_LINUX_FETCH) may have run the guest for
   most of it: an embedder that limits what a guest uses over many steps adds this. 0 before the first call, for NULL and while the run is in
   progress (from a host function). */
uint64_t armu_linux_charged(const armu_linux *p);
/* The host has something new for a thread that waits for it: bytes or the end of a stream it answered ARMU_ERRNO_EAGAIN for, room for a write, an event
   of armu_host.poll. Every waiting thread asks the host again before armu_linux_step returns ARMU_LINUX_WAIT. Call it from a host function, or from
   whatever runs between two host functions of one armu_linux_step; not from another thread. Between two calls of armu_linux_step it is not needed:
   a call that follows ARMU_LINUX_WAIT asks again by itself. It names no descriptor: a thread asks again for what it waits for. It is the one
   function of this header that may be called while armu_linux_step is in progress: it leaves a mark and touches nothing else of the run. */
void armu_linux_notify(armu_linux *p);
/* Lends the calling host thread to the run as a worker, and returns when armu_linux_workers_stop is called: ARMU_OK then, ARMU_ERR_ARG for NULL,
   ARMU_ERR_BUSY when 64 workers are attached, ARMU_ERR_STATE while a stop waits for the workers it asked to leave (see armu_linux_workers_stop)
   and ARMU_ERR_UNIMPL in a WebAssembly build without shared memory. The calls that return other than ARMU_OK never attach. A worker waits
   until armu_linux_step gives it a guest thread, runs that thread's cpu for a slice (armu_cpu_run), hands back the event that ended the slice and
   waits again; it calls no function of the host table and touches nothing of the run but the board they share. armu_linux_step meanwhile gives each
   runnable thread to a free worker instead of running it, handles the events the workers hand back as it handles the end of a slice it ran itself,
   and blocks while every thread runs or waits. Before it handles a fault of a thread back from a worker, or a system call of one that changes the
   process or reads a word that guest code may change at the same time (anything but sched_yield, gettid, getpid, write, clock_gettime, nanosleep,
   clock_nanosleep, FUTEX_WAKE, FUTEX_REQUEUE and FUTEX_WAKE_BITSET of a private futex, and FUTEX_WAIT and FUTEX_WAIT_BITSET of a private futex
   whose word the call reads with an atomic load), and before the end of a process, it stops every worker (armu_cpu_request_stop) and waits for
   them. A thread inside a call that runs again until it can finish (a read that waits, ppoll) is not given to a worker: armu_linux_step makes the
   call again itself while the workers run, whatever the call. Such a call writes to guest memory only what a kernel writes for it (the bytes a
   read moved, the revents of ppoll), so what the threads on workers store meanwhile to the rest of its buffers stays. No guest code runs between two
   steps: a step that ends at its budget waits for the slices it handed out, and any other end stops them. The budget holds as without workers: a
   slice is given at most what is left of the budget, held against it until it ends and then charged what it ran (armu_event.ran), past what it
   was given too: one call runs at most budget instructions on all its threads together, plus the core's slack (armu_cpu_run) on each worker,
   and armu_linux_charged counts them. The CPU-time clocks count a slice on a worker by the host's monotonic clock, read by the stepping thread when it hands the slice out and when it takes its end back. A step with no worker
   attached runs as it would without this function. Runs that stay on the stepping thread whatever is attached: more than one process,
   exact_budget, first_touch_frames, a mapping that can write a file, a hostcall region, a page source, a resident limit (armu_linux_set_resident_limit). Workers come and go
   between steps or during one: a step hands threads to the workers attached at that moment, and with none it runs them itself. A worker that does
   not return from this call (its host thread trapped or was terminated) blocks forever the next armu_linux_step that stops the workers, and
   armu_linux_workers_attached never reaches 0: the embedder keeps each worker's thread alive until its call has returned. */
int32_t armu_linux_worker_run(armu_linux *p);
/* Makes every armu_linux_worker_run attached to the run return once the slice it runs is handed back; a step goes on with the workers that are
   left, or alone. Until the last of them has returned, a new armu_linux_worker_run returns ARMU_ERR_STATE at once; from then on the run takes
   workers again. It asks only the workers attached when it is called: with none it does nothing, and a call of armu_linux_worker_run that
   attaches after it is not asked. It does not wait: armu_linux_workers_attached tells when they have left. Any thread, at any time before
   armu_linux_free; NULL is ignored. */
void armu_linux_workers_stop(armu_linux *p);
/* The workers attached to the run: the calls of armu_linux_worker_run that have attached and not yet returned. Once it reads 0 after a stop, no
   worker that was attached touches the run again: armu_linux_free ignores a call before then, and a snapshot needs 0. It counts only calls already
   inside armu_linux_worker_run: a host thread the embedder started for the run that has not called it yet is not counted, and attaches after a
   stop that found 0. Before armu_linux_free the embedder makes sure that no such thread calls it later: it joins its threads, or calls
   armu_linux_workers_stop again until every thread it started for the run has returned from armu_linux_worker_run. It is a count to poll and does
   not block, so the embedder decides how long to wait for a worker. 0 for NULL and in a build without workers. Any thread, at any time before
   armu_linux_free. */
uint32_t armu_linux_workers_attached(const armu_linux *p);
/* The text of the last ARMU_LINUX_STOP or ARMU_LINUX_SIGNAL outcome or failed armu_linux_exec, else "": a NUL-terminated string, never NULL (also from a function
   of the host table, while the run is in progress), valid until the next call on the handle or its free. It is for people and may change in any release: a
   program decides by the codes, the kind and the reason. */
const char *armu_linux_message(const armu_linux *p);

/* Snapshot and restore.
   (A snapshot that leaves the guest pages out, for a restore that brings in only the pages the run touches, is paging.h, "Compact snapshot and the page source".)
   A snapshot may be taken whenever armu_linux_step has returned, whatever it returned, and armu_linux_workers_attached is 0: between two calls
   nothing of the run is on the stack of the embedder or in a host call, and with no worker attached nothing is on the stack of a worker or
   marked attached on the board the workers share, which is in that memory. It is the copy of every byte of memory the layer allocates from, and nothing else: the layer holds no state outside
   that memory, and the host table, the guest memories, the engines, the pipes and the queues of waiting threads are all inside it. A build in which the
   embedder can copy that memory has the property: the plain WebAssembly module of crates/wasm, whose snapshot is its linear memory, the handle
   armu_wasm_linux_new returned, and the values of its exported mutable globals. The module exports none: its one mutable global is the stack pointer of the
   code, which is not exported and stands at its initial value whenever a call has returned, and its function table is filled when it is instantiated and
   never written. A snapshot may leave out the 4096-byte pages that are all zero if the restore zeroes the memory first. A native build cannot copy its address space, and its host table holds pointers: it has no snapshot.
   The restore is into an instance of the same module build: the memory is written back at the same addresses, and armu_linux_after_restore is the
   first call that follows, before armu_linux_step. The module cannot tell builds apart, so the embedder records the build with the snapshot: the JavaScript
   loader of @armuser/linux stores the SHA-256 of the module bytes in it and refuses, by name, a restore into a module with another one. Two builds of
   one source differ in code and layout, so the fingerprint is of bytes, not of a version.
   What the snapshot does not hold is what the host holds. The layer keeps, for every open file that is not an inherited stream, its absolute path (the
   one it has after the renames of the run), its
   open flags without O_CREAT, O_EXCL and O_TRUNC, and its position (for a directory, the number of host entries returned): the host handle is a cache.
   The restored host supplies the inherited streams still open, including those of armu_linux_install_fd. The layer opens
   each other host file again at the first use of it, at the position it kept. The layer does not close a handle of the run that was snapshotted, so a host that outlives it drops them itself. If the saved path cannot be
   reopened or fstat reports a different inode, its first use stops the run by name (host.h, "File descriptors"). For a regular file or directory both hosts must
   also report the same nonzero file_identity on its open handle (host.h, armu_host_stat). An unknown identity stops the first operation that requires the host file, before the guest
   reads or writes it or uses a restored directory as the base for a relative path. Hosts returning the same inode and identity for different files make them indistinguishable. Standard streams
   use the new host's handles. A directory that was removed while a descriptor held it cannot be reopened: the first call that needs its handle
   stops the run by name. Reads and writes use the reopened handle. For a host operation by path, such as a lookup relative to a restored
   directory descriptor, the layer checks the saved name before using it. The embedder must prevent a concurrent change of that name between
   the check and the path operation. The contents of a file are the host's: a directory
   listed again may repeat or skip an entry as a real one does. Unless monotonic_passthrough is set in the snapshot, the monotonic clock goes on from where the last
   armu_linux_step left it, whatever the clock of the new host reads, so the time the snapshot spent stored is not counted and no timeout fires early.
   The realtime clock is the host's, which to the guest is a set of that clock: a timerfd, a timer, a sleep or a futex wait for an absolute time of real time ends at that time on the new clock (an hour later if the snapshot was stored for an hour), and a timerfd set with TFD_TIMER_CANCEL_ON_SET fails its next read with ECANCELED. A thread that waits for the host waits inside the snapshot, at its system call: the restored run asks the
   new host again (host.h, "Not now").
   A run keeps its armu_linux_config.exact_budget across a snapshot: the setting and the part of a stretch that a step cut short are in the memory, so a
   restored run schedules as the snapshotted one did, whatever the instance was made with. The turns are a function of the instructions only with
   exact_budget; without it a restored run may interleave differently from the run that went on without a snapshot, as one run does under other steps.
   Randomness is in the snapshot too: what the guest already drew from the host (AT_RANDOM, a hash seed or a stack canary a program made at start-up) is
   in its memory, so every restore of one snapshot has the same values there, and a program that must not share them across restores has to draw new ones
   after the restore (getrandom reads the host's random, which the restored run asks again). */
/* Returns ARMU_OK, ARMU_ERR_FORMAT for more than 1536 tasks, invalid task ids (including thread id 1), invalid parent links or
   unterminated task names, ARMU_ERR_ARG for NULL or a host that has no monotonic clock,
   or ARMU_ERR_BUSY from a host function. The memory must still be a trusted snapshot of this build. */
int32_t armu_linux_after_restore(armu_linux *p);
/* Drops the decoded code of every process of the run (armu_code_invalidate of mem.h over its guest memory), for an embedder that takes a snapshot of a
   run that has decoded much and wants it smaller: the core decodes a page again when it runs it, so the run goes on to the same results, and its first
   steps after the call cost the decoding. Call it between two calls of armu_linux_step, as for a snapshot. The memory of the code is given back to the
   allocator of the layer; whether a snapshot is smaller for it depends on the embedder's allocator zeroing what it frees (the plain module of crates/wasm
   does, during armu_wasm_linux_drop_code_cache). ARMU_OK, ARMU_ERR_ARG for NULL, or ARMU_ERR_BUSY from a host function. */
int32_t armu_linux_drop_code_cache(armu_linux *p);

/* Fetch.
   Nothing of this section is active unless a function of the embedder answers ARMU_HOST_FETCH_FIRST (host.h): the page source, or read, write or
   ftruncate of the host table for a file. A run whose embedder never does never returns ARMU_LINUX_FETCH.
   A run that has a page source pays for the naming below: before a system call that has pages in the source, the layer brings in the pages
   the call names at its arguments (at most what the call itself touches), whether or not the source ever answers ARMU_HOST_FETCH_FIRST.
   It is for an embedder whose contents, the pages of a compact snapshot and the bytes of files, lie where only an operation that cannot finish
   inside a call reaches them (the static assets of a worker, a network store), while a page is needed in the middle of a step. The layer
   fetches nothing and keeps no store: it says what is wanted, and runs the step again when the embedder has it.
   One mechanism serves pages and files, with one result and one list, because the embedder's part is the same for both (end the step, fetch,
   step again) and one step can want both (a read of a file that is not at hand into pages that are not).
   The round. A function of the embedder answers ARMU_HOST_FETCH_FIRST; the layer undoes or has not begun the step that needed the contents (the
   rules below), and armu_linux_step returns ARMU_LINUX_FETCH at once: no other thread runs in between, so the turns of the threads are those of
   the run whose source answered at once. armu_linux_fetch_requests then lists what is wanted. The embedder brings it to where its functions
   find it (the store its page source reads, the files of its host) and calls armu_linux_step again: the thread that asked goes first and repeats
   its step, and the layer calls the same functions for the same contents, which now answer. Nothing is handed to the layer: it holds contents
   only as frames and as guest memory, which it fills through the page source and the host as always. Contents the embedder brought stay at
   hand until the call that asked for them has been made again and is over: it may ask more than once for the same bytes, as execve reads its file
   twice, and for one file after another. Then the embedder may let them go.
   A round asks for at most ARMU_FETCH_REQUESTS_MAX ranges, each of at most ARMU_PAGE_SOURCE_COUNT_MAX pages or of one range of one file. A step
   that needs more asks in several rounds: what a round brought stays resident until the step has run (no eviction takes it), so every round
   gets further and a step ends after finitely many. A range of pages names only pages the step needs, joined with the neighbours that the
   step needs too: the layer reads nothing ahead. Reading ahead is the embedder's, which knows its store: it may bring more than was asked
   and answer the later calls of the source at once.
   What cannot be had. A page source that returns any other value for pages that were wanted stops the run by name, as before. A host answers
   an errno for a file it cannot get (host.h). An embedder that calls armu_linux_step again without the contents is asked again, the same list:
   the layer counts no attempts and stops nothing, the loop is the embedder's.
   What is repeated, so that no step runs by halves:
   An instruction. The core reports the page before the instruction has changed a register (cpu.h, ARMU_EV_NO_FRAME), and the instruction runs
   again from its start. An access in two pages that both lack a frame is two rounds at most, or one when the layer sees both.
   A system call. A call is made again from its start, with the registers it was entered with, and must not have had an effect before: no
   byte moved through the host, no state of the run changed, no byte of guest memory written. The layer makes sure of it by having the
   contents before the call begins:
     - buffers named by the arguments (an address with a length that is an argument, a constant or the size of a structure; a futex word; the
       words clone and set_tid_address name): the row of the call (crates/linux/src/calls) says which arguments they are, and the layer brings
       their pages in before it runs the handler;
     - buffers found only by reading guest memory (the buffers a vector of iovec points at, for readv, writev, preadv, pwritev, sendmsg and
       recvmsg with their msghdr; a string of unknown length, which is brought page by page up to its NUL or the limit of the call; the
       pointer arrays and strings of execve; a structure of ioctl or fcntl that holds a pointer): the handler reads what tells it where they
       are and names them to the layer before its first effect; reading is no effect, so the call is made again, in as many rounds as the
       levels it has to read through;
     - bytes of a file (read, pread64, readv, sendfile, copy_file_range, mmap of a file, execve and the interpreter it names; truncate, ftruncate and
       fallocate, which move none): a call that has
       moved no byte is made again; a read that has moved some answers the guest with those, a short count, as a kernel may, and so does a write (write, pwrite64, writev). A call that
       must have the whole of a range (mmap, execve) asks for the whole range in its request and leaves nothing behind when it is made again:
       no mapping, no change of the position of the file, the old program still in place;
     - a page that a handler touches after its first effect without having named it, where the page source answers ARMU_HOST_FETCH_FIRST, stops
       the run by name (the call, the block and the page): the layer does not repeat a call that has had an effect and does not make up the
       page. A source that answers such a page at once lets the call go on, as in a run that never fetches.
   A call that waits (a futex wait, a read of a pipe) has its pages before it begins to wait; when it is resumed and writes its result, the
   pages are those it named then, which stay resident while it waits.
   What the layer does outside a system call is a step of the same kind, whose pages follow from the state of the thread:
     - the delivery of a signal needs the pages of the signal frame on the stack it will use (the thread's, or the alternate one); the
       signal stays pending until they are resident, and nothing of the delivery is done before;
     - the exit of a thread that is not the last of its process needs the word of set_tid_address and what the walk of its robust list
       reads and writes; the walk is read first (reading is no effect), and the exit begins when all of it is resident. The end of a whole
       process (exit of its last thread, exit_group, a signal) and execve need the pages of the robust lists where they are walked ("Threads")
       and clear no word of set_tid_address. Where the layer ends a process otherwise (lack of memory, a signal to a thread that waits in a vfork or
       a host call) and those pages are not resident, the run stops by name;
     - a write the layer makes for another thread or process (the status of a wait4 that waited, the word of CLONE_PARENT_SETTID or
       CLONE_CHILD_SETTID) goes to pages that the waiting call or clone named before it began.
   fork touches no page of the source: the child reads the block of its parent. execve needs its strings and its files as above, and gives
   the pages of the old program back without reading them.
   armu_linux_exec, which is no step of a run, does not fetch: a host that answers ARMU_HOST_FETCH_FIRST while it reads the interpreter of the
   program fails the call, and armu_linux_message names the file. The embedder has the program it passes, and has its interpreter too.
   Eviction. With a resident limit, a return of ARMU_LINUX_FETCH evicts too, and keeps the pages of the source that the step that asks has
   named or touched so far and those brought in during that call, so that the step gets further at every round. An eviction asks the
   embedder for nothing. An evicted page is in the source again and is asked for when it is next touched, like any other.
   Snapshot. Between a return of ARMU_LINUX_FETCH and the next armu_linux_step the run is at rest like after any return: a snapshot may be
   taken, and its restore asks again, the embedder that serves it.
   Connections from outside and armu_linux_notify are as after ARMU_LINUX_YIELD. */
#define ARMU_FETCH_REQUESTS_MAX 16
enum { ARMU_FETCH_PAGES = 1, ARMU_FETCH_FILE = 2 };  /* armu_fetch_request.kind */
/* One thing wanted (48 bytes, the same layout in every build). */
typedef struct {
  uint32_t kind;        /* ARMU_FETCH_PAGES: the pages [page, page + count) of block, as the page source is asked for them.
                           ARMU_FETCH_FILE: size_bytes bytes at offset of the file of the host fd. */
  uint32_t block;       /* pages: the block (see "Blocks and pages"); 0 for a file */
  uint32_t page, count; /* pages: the first page and the number of pages, 1 to ARMU_PAGE_SOURCE_COUNT_MAX; 0 for a file */
  int32_t fd;           /* file: the host fd whose function answered ARMU_HOST_FETCH_FIRST; -1 for pages */
  uint32_t path_bytes;  /* file: the length of the path the layer opened it by, which armu_linux_fetch_path copies; 0 for pages */
  uint64_t offset;      /* file: where in the file the first byte wanted is; 0 for pages */
  uint64_t size_bytes;  /* file: how many bytes from there the call needs before it can run, at least 1: what one read asked for, or the
                           whole range for a call that needs it whole (mmap, execve). It may reach past the end of the file. 0 for pages */
  int64_t pid;          /* the process whose step wants it (a process of the memory report), for a log */
} armu_fetch_request;
/* After ARMU_LINUX_FETCH: fills out[0 .. n) with the requests from the index `first` on, n being the smaller of cap and what is left, and stores
   the number of requests in *total (1 to ARMU_FETCH_REQUESTS_MAX), so that a caller that passes cap = 0 learns how many there are. Never writes
   past out[cap - 1]. The list is that of the last return of armu_linux_step or armu_linux_exec_path and stays until the next call of either; after any other result
   *total is 0. Call it between two calls of armu_linux_step. ARMU_OK; ARMU_ERR_ARG for a NULL handle or total, and for a NULL out with cap > 0;
   ARMU_ERR_BUSY from a function of the host table or of the page source. */
int32_t armu_linux_fetch_requests(const armu_linux *p, size_t first, armu_fetch_request *out, size_t cap, size_t *total);
/* Copies at most n bytes of the path of request `index`, a request of ARMU_FETCH_FILE, to buf, without a NUL, and stores the length of the path in *len,
   which may be larger than n (the answer of readlink): the absolute path the layer handed to armu_host.open for the fd. ARMU_OK; ARMU_ERR_ARG
   for a NULL len, for no such request and for a request of pages, and the other codes of armu_linux_fetch_requests; *len is written on ARMU_OK only. */
int32_t armu_linux_fetch_path(const armu_linux *p, size_t index, void *buf, size_t n, size_t *len);

/* Host calls.
   The core lets an embedder that uses no Linux layer answer calls of its guest itself: a hostcall region (cpu.h, armu_engine_set_hostcall_region) is a
   range of addresses where no code is, and a thread whose pc enters it ends armu_cpu_run with ARMU_EV_HOSTCALL. This is the same thing for a process of
   the Linux layer, with the same words: the guest calls a function of the embedder as it calls any function, and the embedder calls a function of
   the guest. With it a program of the guest reaches what the embedder has and the host table does not name, a library of the guest is called
   from outside, and the two call each other to any depth.
   ARM EABI. An ELF32 process uses the same functions and events. The region starts at ARMU_LINUX_HOSTCALL_REGION_LO32,
   just past the kuser page. Its size is checked when loading the image. The event address is the fetch address with bit zero clear.
   The core has already returned through LR, including the change of instruction set. The parked register view described below replaces the
   AArch64 register conventions for this process.
   The AArch64 region. With armu_linux_config.hostcall_region_size = N, [ARMU_LINUX_HOSTCALL_REGION_LO, + N) is the hostcall region of every process of
   the run: the initial process, the child of a fork and the program of an execve alike, since it belongs to the run and not to a program. It begins
   at 2^47, where the lazy areas end (see "Memory"): no mapping of a process can lie there, whatever its mmap asks, and the guest loads the
   address with two instructions. The embedder gives the addresses of the region their meaning (a function per address, 4 or 16 bytes apart, is the
   usual one); the layer reads nothing there. Without a region (N = 0) a branch to these addresses is the fault it always was (SIGSEGV).
   The event. A thread that branches into the region ends the step: armu_linux_step returns ARMU_LINUX_HOSTCALL, and armu_linux_hostcall tells the
   process, the thread and the address entered. The thread is then parked in the host call: it does not run, and its registers are the embedder's to
   read and write, in place, through armu_linux_hostcall_state_ptr (the armu_cpu_state of cpu.h: nothing is copied). The core has already put the
   return address there (pc = x30, as cpu.h says), so for a call made with bl or blr, or by a tail call of a function that was so called, the
   registers are those of AAPCS64 at the entry of a function: the arguments are in x0 to x7 and v0 to v7 and on the stack at sp, and the result goes
   to x0 (or v0).
   The answer. The next armu_linux_step returns the thread to the guest: it runs on from its registers as they then are. That is the whole answer of
   an embedder that writes x0 and runs again. Other threads and other processes take their turns in the same steps, as always, so the next
   ARMU_LINUX_HOSTCALL may be of another thread: an embedder with several threads tells the events apart by armu_linux_hostcall_event.tid. One
   event is reported per step and none is lost: a step returns at the entry, so no second thread enters the region before the first entry was reported.
   Calling the guest. Instead of returning at once, the embedder may first run a function of the guest on the parked thread: it keeps pc and x30,
   writes the arguments to x0 to x7, the address of the function to pc and an address of the region to x30, and runs. When the function returns,
   the thread enters the region at that address, which is an event like any other: the result is in x0, and the embedder puts pc and x30 back
   before it goes on. Inside the function the guest may call the host again, and the embedder may call the guest again from there, to any depth:
   the frames of the guest are on the stack of the thread, and what the embedder kept for each call that is not finished is the embedder's own
   stack. The stack needs no preparation: at a call sp is a multiple of 16 and AArch64 Linux has no red zone, so nothing below sp is live; an
   embedder that needs memory of the guest for arguments takes it below sp and moves sp down by a multiple of 16 for the call. The function keeps
   x19 to x29, sp and the low halves of v8 to v15, as AAPCS64 has every function do, so beside pc and x30 the embedder saves only what it wants of
   the caller-saved registers: the arguments of the host call it is answering, if it reads them after the function returned.
   Holding. An answer that is not ready (the embedder waits for something outside) need not stop the other threads: armu_linux_hostcall_hold
   keeps the thread parked over the steps that follow. armu_linux_hostcall_resume releases the hold. A stopped process still needs SIGCONT
   before the thread can take its next turn. When all threads wait, a held thread in a process that can run counts as waiting for the host.
   armu_linux_step then returns ARMU_LINUX_WAIT with the earliest deadline the host did not sleep for, or -1 if there is none. If every
   process is stopped and no timer can continue or kill one, the run returns ARMU_LINUX_WAIT with timeout_ns -1 if
   armu_linux_set_wait_for_signal is enabled or a master close can continue a foreground group. Otherwise it stops with ARMU_STOP_DEADLOCK.
   Signals. A held thread takes default stops and fatal signals. While its process is stopped, only SIGKILL can end it before SIGCONT.
   A handler waits until the thread goes on, after the answer is in its registers and before its next instruction. Another thread may take
   a signal sent to the process. If the caller has started a function of the guest, the handler runs first and returns into it.
   A handler may itself call the host, producing another event of its thread.
   Exit. A parked thread goes away with its process: exit_group or execve of another thread, or a signal that ends the process. Nothing is
   reported for it; from then on armu_linux_hostcall_state_ptr answers NULL for its tid and the two functions that take the tid answer
   ARMU_ERR_ARG, and the embedder drops what it kept for the call. A tid can be reused after the sequence wraps. When a thread other than the first
   calls execve, the program that follows runs under the pid, the tid of the first thread. A new host call event for a tid supersedes
   any answer still held for its previous call.
   Fork. The child of a fork has the one thread that forked, so no parked thread is copied. A fork made inside a function that the embedder
   started returns in the child as well: its return to the region is an event with the pid of the child.
   Budget. A step ends at a host call, so a step with a budget is bounded as before: it handles one host call at most, and armu_linux_charged
   counts ARMU_LINUX_CALL_COST for it, as the layer charges a system call. The turn of a held thread is charged
   ARMU_LINUX_CALL_COST like that of any waiting thread, so a step with held threads returns within its budget too. A thread that calls the host
   in a loop loses its turn to the other threads after as many calls as one that makes system calls. A host call ends the stretch of its thread as a
   system call does, so with exact_budget the schedule is a function of the instructions and of the answers of the embedder.
   The end of the run. Once the run has ended (ARMU_LINUX_EXIT, ARMU_LINUX_STOP) no thread is parked.
   Snapshot. A snapshot may be taken while threads are parked, as at any time between two steps: which threads are parked, held or not, their
   registers and the last event are state of the layer and are restored exactly. What the embedder knows of the calls in progress (what an address
   means, the registers it kept for each unfinished call of the guest) is its own to keep with the snapshot. The change to a page source
   (armu_linux_set_page_source) keeps them too: the new engines have the region, a parked thread keeps its registers and stays parked (it loses its
   exclusive monitor, as every thread does there), and a compact snapshot restores it so.
   The other parts of the run. A host call needs no page of guest memory: it is reported and answered between two steps, so no round of "Fetch"
   is made for it, and a step that returns ARMU_LINUX_FETCH reports none. The registers of a parked thread are no guest memory, so an eviction or
   a write to swap takes nothing of a host call; the pages the copies below bring in are resident like those a step brings in, and go at the next
   eviction (the end of the next armu_linux_step, or armu_linux_set_resident_limit), and a page the embedder wrote to stays resident, or is written
   out with swap, as one the guest stored to.
   Call the functions below between two calls of armu_linux_step, as for a snapshot: from a function of the host table or of the page source they
   answer ARMU_ERR_BUSY (NULL for armu_linux_hostcall_state_ptr). */
#define ARMU_LINUX_HOSTCALL_REGION_LO32 0xffff1000ull
#define ARMU_LINUX_HOSTCALL_REGION_LO 0x800000000000ull   /* 2^47 */
typedef struct {
  int64_t pid, tid;   /* the process and the thread that entered the region */
  uint64_t addr;      /* the address entered (armu_event.addr of ARMU_EV_HOSTCALL) */
} armu_linux_hostcall_event;
/* The event of the last ARMU_LINUX_HOSTCALL. ARMU_OK, or ARMU_ERR_ARG for NULL and for a run that has not returned one. */
int32_t armu_linux_hostcall(const armu_linux *p, armu_linux_hostcall_event *out);
/* The registers of the thread tid, which is parked in a host call, or NULL for any other tid. The pointer is valid until the next call of
   armu_linux_step, armu_linux_hostcall_resume for the thread or armu_linux_set_page_source: ask again after each.
   For ARM EABI this is a view. The low 32 bits of x[0..12], sp and x[14] hold r0-r12, r13 and LR. v[0..15] hold Q0-Q15.
   These fields are copied back at the next unheld turn, after SIGCONT if stopped. All other fields are read-only, including pc, pstate (CPSR),
   fpsr (FPSCR) and tpidrro_el0. Read integer arguments in r0-r3 and on the stack at sp with armu_linux_mem_read.
   Write an integer result in x[0] before resuming. */
armu_cpu_state *armu_linux_hostcall_state_ptr(armu_linux *p, int64_t tid);
/* Keeps the thread tid parked until armu_linux_hostcall_resume. ARMU_OK, also for a thread that is held already, or ARMU_ERR_ARG for a thread that is
   not parked in a host call. */
int32_t armu_linux_hostcall_hold(armu_linux *p, int64_t tid);
/* Returns the thread tid to the guest: it runs at its next turn, from its registers as they are now. ARMU_OK, or ARMU_ERR_ARG for a thread that is not
   parked in a host call. For the thread of the last event that was not held it is what the next armu_linux_step does anyway. */
int32_t armu_linux_hostcall_resume(armu_linux *p, int64_t tid);

/* Guest memory of a process, by address. The memory of a process is no one range of the embedder's (the pages of a lazy area lie where the block
   had room, and with a page source each page is a frame of its own), so no pointer is handed out: the bytes are copied, through the checked accessor
   that the system calls use. pid is a live process (the initial process stays readable after the run has ended); the calls are for any process, not
   only one with a parked thread. Call them between two calls of armu_linux_step.
   Both return ARMU_OK and store the number of bytes copied in *len, or ARMU_ERR_ARG for NULL (also len) and for a pid that names no live process;
   *len is written on ARMU_OK only. A count smaller than n means that the
   address addr + count is not memory of the process, by the rule of a system call (see "Memory"): in the direct region a page that no mapping
   holds, or a reservation that mprotect has not opened, and any address outside the direct region and every lazy area. The bytes before it were
   copied. A page of a lazy area that was never touched reads as zeros and stays untouched. A write gives such a page memory, as a store of the
   guest does, and it too stops short at a page that needs memory when the process already holds all it may: nothing is killed for the embedder's
   write. A write drops the decoded code under the bytes, so the embedder may write code; with first_touch_frames the pages it touches first
   count as those of the loader (ARMU_FIRST_TOUCH_CALL with an empty chain).
   The protection of the guest's mappings does not apply to these two calls.
   With a page source (armu_linux_set_page_source) a page in the source is brought in as a system call brings it, and the copy waits for the
   source. A source that does not give it at once refuses the copy whole: ARMU_ERR_UNIMPL (with *len as it was), and a write has written nothing (it brings in the
   pages it reaches before it writes a byte). A count would say that the page is no memory of the process, and a copy makes no round of
   "Fetch": an embedder whose source answers ARMU_HOST_FETCH_FIRST brings the pages in through the steps of the guest or has them at hand. When the
   source failed (any value but ARMU_OK and ARMU_HOST_FETCH_FIRST) the run stops at its next step as for any failure of the source. */
int32_t armu_linux_mem_read(armu_linux *p, int64_t pid, uint64_t addr, void *buf, size_t n, size_t *len);
int32_t armu_linux_mem_write(armu_linux *p, int64_t pid, uint64_t addr, const void *buf, size_t n, size_t *len);

/* Guest memory of the call that armu_host.ioctl is serving: copies n bytes at addr of the calling process, to buf or from it. Only from inside armu_host.ioctl,
   on the run that called it, and not from a function the layer calls meanwhile (a page source): there it is ARMU_ERRNO_EIO. Return 0, or a negated
   ARMU_ERRNO_*: EFAULT if the n bytes are not all memory of the process (a write may have written the bytes before them), EIO anywhere else, for a NULL run, and for a
   NULL buf with n above 0. With a page source, ARMU_HOST_FETCH_FIRST for a page that the source does not give at once: the copy has changed nothing. */
int32_t armu_linux_ioctl_read(armu_linux *p, uint64_t addr, void *buf, size_t n);
int32_t armu_linux_ioctl_write(armu_linux *p, uint64_t addr, const void *buf, size_t n);

/* A mapping of a device of the host, which the layer made as armu_host.mappable granted ("Devices of the host"): [addr, addr + len) of the process pid, 4096-byte
   pages, maps the device (rdev, ino as armu_host_stat gave them) from offset. prot is the PROT_* of the mapping now. A mapping that mprotect or munmap cut is
   one per part, and neighbours of one device at consecutive offsets with one protection are one. reserved and reserved2 are 0. */
typedef struct {
  int64_t pid;
  uint64_t addr, len, offset, rdev, ino;
  uint32_t prot, reserved;
  uint64_t reserved2;
} armu_device_mapping;   /* 64 bytes, fixed */
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_device_mapping) == 64, "armu_device_mapping is 64 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_device_mapping) == 64, "armu_device_mapping is 64 bytes for good");
#endif
/* Fills out[0 .. n) with the mappings of every process from the index `first` on, in the order of the process list and by address within a process, n being the smaller of cap and what
   is left, and stores the number of all of them in *total, so that a caller that passes cap = 0 learns how many there are. Never writes past out[cap - 1].
   Call it between two calls of armu_linux_step. ARMU_OK; ARMU_ERR_ARG for a NULL handle or total, and for a NULL out with cap > 0; ARMU_ERR_BUSY from a
   function of the host table or of the page source. */
int32_t armu_linux_device_mappings(const armu_linux *p, size_t first, armu_device_mapping *out, size_t cap, size_t *total);

/* Connections from outside.
   A server of the guest binds and listens as it does for the processes of the run, and the embedder hands it a connection: armu_linux_conn_open
   is the connect of a client on the same machine, and the int32_t it returns names the client's connection, which the embedder reads and writes with
   the functions below. They are the stream functions of host.h with the roles exchanged, and answer as a host answers them: a value >= 0 (the
   connection, the bytes moved, 0 from a read at the end of the stream, the events) or a negated ARMU_ERRNO_E* number, by the rule at the top of
   host.h: where a description below names ARMU_ERRNO_EAGAIN, the function returns -ARMU_ERRNO_EAGAIN, so no errno is ever taken for a count. ARMU_ERRNO_EAGAIN is
   "not now"; the errno of a connection that failed is the same at every call until the close; ARMU_ERRNO_EINVAL is a NULL handle, a NULL buffer
   with n > 0, or a `how` that is none of ARMU_HOST_SHUT_*; ARMU_ERRNO_EBADF is a connection that is not open; ARMU_ERRNO_EIO is a call
   from a function of the host table, which the rule below forbids. No function of the host table is called: an embedder whose requests arrive as events pushes each one when it arrives, the layer
   knows nothing of where it came from, and the bytes in flight are in the layer, as those of a connection of the run are.
   Which sockets. The connect is one to the loopback address at the port, 127.0.0.1 first and then ::1: it reaches a socket that listens at the
   wildcard address or at a loopback address, of either internet family, as the connect of a process of the run does. A server that binds
   to 127.0.0.1 because it trusts only its own machine is reached too: the embedder is the proxy in front of it, on that machine, and decides
   itself which requests it passes.
   What the guest sees is a connection from its own machine: accept returns it, getpeername names the loopback address of the family and a port
   the layer chooses (the next free one from 32768, the same in every run), getsockname the loopback address and the port of the listener. The
   embedder gives no address: where a request came from is for the embedder to say in the request, as a proxy does (X-Forwarded-For). The
   queue of the listener, poll and epoll, the half-close of either side, a reset by either side (ARMU_HOST_SHUT_RESET here; a close that lingers
   for 0 seconds or leaves bytes unread there) and a listener that closes with the connection still in its queue (a reset) are those of a
   connection of the run, which tests/e2e/linux/inbound.c compares with a kernel. Each direction holds 65536 bytes or the TCP receive threshold if larger, charged to the
   memory budget of the run.
   Waiting. A thread that waits in accept, or for events, on a listening socket of an internet family, or for bytes or room of a connection
   from outside, waits for the embedder: when nothing else can run, armu_linux_step returns ARMU_LINUX_WAIT, not a deadlock.
   Once the run has ended (ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL, ARMU_LINUX_STOP) the guest is gone: a connection reads what was written to it and then the end of the
   stream, and a connect is refused.
   Call these functions between two calls of armu_linux_step, as for a snapshot, and not from a function of the host table; then call
   armu_linux_step again, which asks every waiting thread again.
   Snapshot. A listener is in the snapshot. A connection from outside is not the restored run's to keep, since the client that holds its other
   end is not restored with it: armu_linux_after_restore resets every one (the guest reads ECONNRESET once, then the end, as for a connection
   to the outside) and no connection is open afterwards. The run that was snapshotted keeps its own.

   Connect to the socket that listens at the port. Returns the connection, 0 to 1023, or ARMU_ERRNO_ECONNREFUSED when no socket listens there, ARMU_ERRNO_EAGAIN
   when the queue of the listener is full (a kernel lets the client try again: call again after the guest has run), ARMU_ERRNO_EMFILE when 1024
   connections are open, ARMU_ERRNO_ENOMEM when the memory budget of the run has no room. */
int32_t armu_linux_conn_open(armu_linux *p, uint16_t port);
/* Read at most n bytes the guest wrote: the bytes moved, 0 once the guest ended its writing (shutdown, or a close) and every byte was read,
   ARMU_ERRNO_EAGAIN when there is none yet, ARMU_ERRNO_ECONNRESET for a connection the guest reset. */
int32_t armu_linux_conn_read(armu_linux *p, int32_t conn, void *buf, size_t n);
/* Write at most n bytes for the guest to read: the bytes taken, ARMU_ERRNO_EAGAIN when the guest has 65536 unread, ARMU_ERRNO_EPIPE after
   ARMU_HOST_SHUT_WR or once the guest closed, ARMU_ERRNO_ECONNRESET for a connection the guest reset, ARMU_ERRNO_ENOMEM when the memory budget of the
   run has no room. Bytes for a guest that shut its reading down are taken and dropped. */
int32_t armu_linux_conn_write(armu_linux *p, int32_t conn, const void *buf, size_t n);
/* What the connection is ready for, in the bits and the meaning of armu_host.poll: it moves no bytes. */
int32_t armu_linux_conn_poll(armu_linux *p, int32_t conn, uint32_t events);
/* End a direction, as armu_host.shutdown does (ARMU_HOST_SHUT_*): after ARMU_HOST_SHUT_WR the guest reads the end after the bytes written so
   far, and ARMU_HOST_SHUT_RESET resets the connection: the guest reads ECONNRESET, and the connection answers ARMU_ERRNO_ECONNRESET until it is closed. */
int32_t armu_linux_conn_shutdown(armu_linux *p, int32_t conn, uint32_t how);
/* Close the connection: the guest reads what was written and then the end of the stream, or, when bytes it wrote were not read here, a reset, as
   after the close of a socket. ARMU_ERRNO_EBADF, as from the four functions above, for a connection that is not open. */
int32_t armu_linux_conn_close(armu_linux *p, int32_t conn);

/* Signals from outside.
   Sends the signal sig to a process of the run, as a process outside the pid namespace of the guest does: the handler sees si_pid 0 and
   si_uid 0 (pid_namespaces(7)). pid names a process of the run, 0 the initial one; a pid below -1 names the process group -pid, and the signal goes to every process of the
   group, as kill(2) does (pid -1, which kill(2) takes for every process, is refused, as is INT64_MIN; tid must be 0). tid 0 sends to the process, as kill(2) (si_code SI_USER; the
   first of its threads that does not block the signal takes it); otherwise tid is a thread of that process and the signal is for it alone, as
   tgkill(2) (si_code SI_TKILL).
   Sending SIGCONT resumes a stopped process immediately and clears pending stop signals, even if SIGCONT is blocked or ignored.
   Sending a stop signal clears pending SIGCONT. SIGKILL takes precedence over a later SIGCONT. The layer delivers signals and calls
   job_change and process_exit inside armu_linux_step. SIGSTOP stops every thread of the target at delivery. A caught signal can interrupt a waiting
   system call (EINTR, or a restart with SA_RESTART). After ARMU_LINUX_FETCH the thread that asked repeats its step first.
   The call does not interrupt a host sleep or supply an answer to a held host call (see "Host calls").
   sig 0 sends nothing and tells whether the target exists. A process that has exited and was not waited for takes any signal without effect,
   as it does from kill(2). A signal below SIGRTMIN that is already pending is not sent again; a real-time signal that finds the queue full
   is dropped, as kill drops it. No permission is checked. Call it between two calls of armu_linux_step.
   Returns ARMU_OK; ARMU_ERR_ARG for NULL, sig above 64, a negative tid, a pid of -1 or INT64_MIN, a pid that names no process or group of the
   run (a group whose processes have all exited and were not waited for exists, and takes the signal without effect) or a tid that is no thread of
   it, or a tid other than 0 with a group; ARMU_ERR_STATE for a run without a program or one that has ended; ARMU_ERR_BUSY from a function of the host table. */
int32_t armu_linux_send_signal(armu_linux *p, int64_t pid, int64_t tid, uint32_t sig);

/* enabled 1: a run in which every thread waits for what nothing in the run and no host event can end waits for a signal of the embedder:
   armu_linux_step returns ARMU_LINUX_WAIT with timeout_ns -1 where it would stop as ARMU_STOP_DEADLOCK (a guest in pause(), and a guest that
   is deadlocked, which is then no longer named). 0, the default: as before. Sending needs no setting; this one only changes that outcome.
   The setting is state of the run (a snapshot restores it) and may be changed between two steps.
   Returns ARMU_OK, ARMU_ERR_ARG for NULL or enabled > 1, ARMU_ERR_BUSY from a function of the host table. */
int32_t armu_linux_set_wait_for_signal(armu_linux *p, uint32_t enabled);

/* Compiled code (jit.h), for a build of the layer over a core with the feature jit or aot; a build without them has none of these functions.
   The settings belong to the run: each function below acts on the engine of every live process and the run keeps the settings for the engine of
   every process it makes later, by fork, exec or a compact snapshot. Two runs of one module instance have their own settings and counters.
   A snapshot holds no settings that a restore keeps: armu_linux_after_restore turns compiled code off for the run and every engine and forgets the
   range of slots of the instance that wrote it, and the embedder gives the range of the restored instance (jit.h, armu_jit_slots) and the settings
   again, by these functions, before the next armu_linux_step. Each is for between two calls of armu_linux_step: ARMU_ERR_ARG for a
   NULL run, ARMU_ERR_BUSY from a function of the host table. A refusal of the core's function leaves the run's settings as they were; an engine that
   took them before another refused keeps them. The declarations are there whatever the library has, as in jit.h. */
/* armu_aot_install for the engine of every process: the n entries, as jit.h says, which the run copies (ARMU_ERR_NOMEM). n = 0 is armu_linux_aot_clear. */
int32_t armu_linux_aot_install(armu_linux *p, const armu_aot_entry *entries, uint32_t n);
int32_t armu_linux_aot_clear(armu_linux *p);
/* armu_aot_header of the engines of the run, which every process shares, into out: the header modules made ahead of time for the run must have.
   ARMU_ERR_ARG for NULL, or for a run with no process; ARMU_ERR_BUSY from a function of the host table. */
int32_t armu_linux_aot_header(const armu_linux *p, armu_aot_build *out);
/* The counters of armu_jit_stats summed over the engines of the run: those of the live processes and those of every process that has gone. out is
   read and written as armu_jit_stats reads and writes it (ARMU_ERR_SIZE). live_pages and code_bytes are those of the live engines.
   last_failure and failure_serial describe the latest failure across all engines. A restore keeps the counters of
   the processes that had gone before it, as an engine keeps its own from its creation. The module-wide worker_key_failures is reported once. */
int32_t armu_linux_jit_stats(const armu_linux *p, armu_jit_counters *out);
/* armu_jit_enable for the engine of every process, including armu_jit_group_config. ARMU_JIT_CONFIG_INIT uses the default of 30000 page entries.
   The same size and flag checks apply (ARMU_ERR_ARG for NULL, ARMU_ERR_SIZE).
   armu_jit_disable likewise disables every engine.
   Grouped compilation is unsupported for ARM EABI (ARMU_ERR_UNIMPL), including on exec with those settings.
   With shared memory, ARMUSER_JIT_WORKERS limits JIT and AOT code to 8 host workers per module by default.
   The limit is independent of the guest thread count. Other workers interpret guest code until a worker number becomes available.
   armu_linux_jit_stats reports refused requests for a worker number in worker_refusals. */
int32_t armu_linux_jit_enable(armu_linux *p, const armu_jit_config *cfg);
int32_t armu_linux_jit_disable(armu_linux *p);
/* armu_jit_record for the engine of every process: on = 1 hands the program each page they compile (armu_jit_recorded), 0 stops; another value is ARMU_ERR_ARG. */
int32_t armu_linux_jit_record(armu_linux *p, uint32_t on);

/* After a successful exec, exec_read or exec_path and before the first step, install host_fd at
   guest descriptor fd without FD_CLOEXEC. Returns 0 or a negated ARMU_ERRNO_* value. A new host_fd
   supplies a read/write stream through the standard stream callbacks. Success transfers ownership
   to the run. An already bound host_fd shares its open file description, including access mode.
   Fork and dup share that description too. The host receives close once at the last reference.
   On snapshot restore supply the same host numbers for inherited streams still open.
   NULL p gives EINVAL, reentry EIO, outside startup EPERM, a negative host_fd or an fd outside
   the range 0 through 1023 EBADF, and an occupied fd EEXIST. Failure leaves ownership unchanged. */
int32_t armu_linux_install_fd(armu_linux *p, int32_t fd, int32_t host_fd);

/* Guest Linux termios2, including the input and output speeds in bits per second. */
typedef struct armu_linux_termios2 {
  uint32_t c_iflag, c_oflag, c_cflag, c_lflag;
  uint8_t c_line, c_cc[19];
  uint32_t c_ispeed, c_ospeed;
} armu_linux_termios2;
#ifdef __cplusplus
static_assert(sizeof(armu_linux_termios2) == 44, "armu_linux_termios2 is 44 bytes");
#else
_Static_assert(sizeof(armu_linux_termios2) == 44, "armu_linux_termios2 is 44 bytes");
#endif

/* Pseudoterminal master. These nonblocking calls run between steps, outside callbacks, serialized with other calls on p.
   They return a nonnegative result or a negated ARMU_ERRNO_* value. NULL p gives EINVAL and reentry gives EIO.
   Every call taking a master checks it first and gives EBADF for an unknown or closed handle. The handle belongs to this
   run until close or armu_linux_free. It is independent of guest descriptors and connection handles. Step again after input,
   draining output, a size change or close. No notify is needed. A terminal wait in a running process or a foreground
   group the master can wake allows ARMU_LINUX_WAIT even without a deadline. Only close can resume a stopped group,
   and only while the group belongs to the attached session.

   open_stdio returns master 0. After a successful exec, exec_read or exec_path and before the first step, it replaces
   descriptors 0, 1 and 2 together with references to one read/write slave, releases the old stream references and makes the
   slave (/dev/pts/N) the initial session's controlling terminal (/dev/tty), with the initial group in front. It starts
   with default terminal settings, the given size and zero pixel dimensions, without SIGWINCH. Rows and columns must each
   be 1 through 65535 (EINVAL). Outside this startup interval, including a core start, it gives EPERM. A repeat during
   startup gives EEXIST even after close. With host_devices enabled a host character device at /dev/tty gives EINVAL
   (armu_linux_message names the conflict), and a failed lookup other than ENOENT gives EIO. No free index gives ENOSPC
   and insufficient memory_bytes for the queues gives ENOMEM. Failure leaves the streams and session unchanged. */
int32_t armu_linux_pty_master_open_stdio(armu_linux *p, uint32_t rows, uint32_t columns);
/* write and read check p, reentry and the master before using buf. They transfer at most min(n, 4096) bytes and return
   the count, possibly short. For both, n = 0 returns 0 after those checks.
   Otherwise buf must cover that many bytes for the call, disjoint from the run, readable for write and writable for read
   (NULL gives EINVAL). A run ends at ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP.
   write accepts a prefix, including bytes queued behind a stalled line discipline. Retry only the suffix. Editing, signals,
   flow control and echo apply in order as bytes reach the discipline, under the settings then in effect. Echo can be read
   before a step. The guest sees committed lines or raw bytes subject to VMIN and VTIME when stepped. Excess characters of
   an overlong canonical line can be lost. No room or suspended input gives EAGAIN if none fit. Writes remain possible
   with no slave open. After run end a nonempty write gives EIO. */
int32_t armu_linux_pty_master_write(armu_linux *p, int32_t master, const void *buf, size_t n);
/* read drains visible echo and guest output in order without packet headers. It gives EAGAIN when empty with a live
   slave. With no slave open it gives EIO when empty. A new write can still produce readable echo before a slave
   reopens. After run end it drains only the output already visible, without processing pending input, and then gives EIO. */
int32_t armu_linux_pty_master_read(armu_linux *p, int32_t master, void *buf, size_t n);
/* poll moves nothing. It returns the requested ARMU_HOST_POLL_IN for visible output and ARMU_HOST_POLL_OUT for input
   capacity while the run lives. It ignores other requests and adds ARMU_HOST_POLL_HUP regardless of events when the
   last slave closes (until reopen) or the run ends. HUP can accompany IN and, before run end, OUT. */
int32_t armu_linux_pty_master_poll(armu_linux *p, int32_t master, uint32_t events);
/* resize returns 0, preserves pixel dimensions and posts SIGWINCH to the foreground group only on change.
   Rows and columns must each be 1 through 65535 (EINVAL). Run end gives EIO. */
int32_t armu_linux_pty_master_resize(armu_linux *p, int32_t master, uint32_t rows, uint32_t columns);
/* getattr returns 0 and writes the current slave settings (TCGETS2), available from open.
   out must be writable and disjoint from the run. NULL gives EINVAL. Run end gives EIO. */
int32_t armu_linux_pty_master_getattr(armu_linux *p, int32_t master, armu_linux_termios2 *out);
/* setattr returns 0 and applies the settings immediately (TCSETS2), without flushing pending input.
   in must be readable and disjoint from the run. NULL gives EINVAL. Run end gives EIO. Step again after a change. */
int32_t armu_linux_pty_master_setattr(armu_linux *p, int32_t master, const armu_linux_termios2 *in);
/* close returns 0 even after run end. It invalidates the handle, removes the slave name, discards queued bytes,
   wakes waiters and detaches the terminal. While the run is live it posts SIGHUP then SIGCONT to the foreground group
   only if the group still belongs to the session attached to the terminal at close. A waiting slave read can give EIO,
   a new read returns EOF and writes give EIO. There is no half-close. */
int32_t armu_linux_pty_master_close(armu_linux *p, int32_t master);

#ifdef __cplusplus
}
#endif
#endif

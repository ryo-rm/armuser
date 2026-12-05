// The calls of the group handles (pidfds, files in memory and locks on open files), as the kernel answers them. This program holds the cases of crates/linux/src/calls/processes.rs
// that are in handles_state.rs.
#include "sys.h"

enum {
  NR_ftruncate = 46, NR_pidfd_send_signal = 424, NR_pidfd_open = 434, NR_pidfd_getfd = 438, NR_memfd_create = 279,
  LOCK_SH = 1, LOCK_EX = 2, LOCK_NB = 4, LOCK_UN = 8,
  POLLIN = 1, PIDFD_NONBLOCK = O_NONBLOCK, MFD_CLOEXEC = 1, MFD_EXEC = 0x10, MFD_NOEXEC_SEAL = 8,
  PROT_READ = 1, PROT_WRITE = 2, MAP_PRIVATE = 2,
  BAD = 8, NOPID = 99999,
};
struct pollfd {
  int fd;
  short events, revents;
};

static long handled;
static void on_signal(int sig) { handled = sig; }

static long poll_ms(int fd, long ms, short *revents) {
  struct pollfd p = { fd, POLLIN, 0 };
  struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
  long r = sys(NR_ppoll, &p, 1, &t, 0, 8);
  *revents = p.revents;
  return r;
}
static long pidfd_open(long pid, u64 flags) { return sys(NR_pidfd_open, pid, flags); }
static long wait_status(long pid) {
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  return status;
}

static void open_and_poll(void) {
  long me = sys(NR_getpid);
  long fd = pidfd_open(me, 0);
  yes("pidfd_open of this process gives a descriptor", fd > 2);
  show("F_GETFD of a pidfd", sys(NR_fcntl, fd, F_GETFD));
  show("F_GETFL of a pidfd", sys(NR_fcntl, fd, F_GETFL));
  show("pidfd_open with a flag that is not defined", pidfd_open(me, 1));
  show("pidfd_open with a flag that is not defined, high", pidfd_open(me, 1ul << 40));
  show("pidfd_open of pid 0", pidfd_open(0, 0));
  show("pidfd_open of pid -1", pidfd_open(-1, 0));
  show("pidfd_open of a pid that no process has", pidfd_open(NOPID, 0));
  long nb = pidfd_open(me, PIDFD_NONBLOCK);
  yes("pidfd_open with PIDFD_NONBLOCK", nb > 2);
  show("F_GETFL of a nonblocking pidfd", sys(NR_fcntl, nb, F_GETFL) & O_NONBLOCK);
  char b[8];
  show("read of a pidfd", sys(NR_read, fd, b, 8));
  show("write of a pidfd", sys(NR_write, fd, b, 8));
  show("lseek of a pidfd", sys(NR_lseek, fd, 0, 0));
  show("pread64 of a pidfd", sys(NR_pread64, fd, b, 8, 0));
  show("ftruncate of a pidfd", sys(NR_ftruncate, fd, 0));
  struct stat st;
  show("fstat of a pidfd", sys(NR_fstat, fd, &st));
  show_oct("the mode of a pidfd", st.mode);
  show("the size of a pidfd", st.size);
  show("the link count of a pidfd", st.nlink);
  show("the owner of a pidfd", st.uid);
  show("the group of a pidfd", st.gid);
  u64 sf[8] = { 0 };
  show("fstatfs of a pidfd", sys(NR_fstatfs, fd, sf));
  show_hex("the file system type of a pidfd", sf[0]);

  short rev;
  show("ppoll of the pidfd of a process that lives", poll_ms(fd, 0, &rev));
  show_hex("its revents", rev);

  long child = fork();
  if (child == 0) {
    sleep_ms(150);
    quit(7);
  }
  long cfd = pidfd_open(child, 0);
  yes("pidfd_open of a child", cfd > 2);
  show("ppoll of a child that runs", poll_ms(cfd, 0, &rev));
  show("ppoll of a child that runs, with a time to wait that passes", poll_ms(cfd, 20, &rev));
  show("ppoll waits for the child to end", poll_ms(cfd, 5000, &rev));
  show_hex("its revents when the child ended", rev);
  show("the descriptor stays ready until the child is waited for", poll_ms(cfd, 0, &rev));
  long zfd = pidfd_open(child, 0);
  yes("pidfd_open of a child that ended and is not waited for", zfd > 2);
  show("ppoll of that pidfd", poll_ms(zfd, 0, &rev));
  show("pidfd_send_signal 0 to a child that ended", sys(NR_pidfd_send_signal, cfd, 0, 0, 0));
  show_hex("the status of the child", (u64)wait_status(child));
  show("ppoll after the child is waited for", poll_ms(cfd, 0, &rev));
  show_hex("its readiness for reading after the wait", rev & POLLIN);
  show("pidfd_open of a child that was waited for", pidfd_open(child, 0));
  show("pidfd_send_signal 0 to a child that was waited for", sys(NR_pidfd_send_signal, cfd, 0, 0, 0));

  // A wait that begins before the child ends is woken by the end.
  child = fork();
  if (child == 0) {
    sleep_ms(100);
    quit(0);
  }
  cfd = pidfd_open(child, 0);
  struct pollfd p = { (int)cfd, POLLIN, 0 };
  show("ppoll with no time limit is woken by the end", sys(NR_ppoll, &p, 1, 0, 0, 8));
  show_hex("its revents", p.revents);
  wait_status(child);

  // A pidfd that a child inherits names the same process.
  child = fork();
  if (child == 0) {
    short r;
    sleep_ms(100);
    quit((int)poll_ms((int)fd, 0, &r));
  }
  show_hex("the child sees the pidfd of its parent as running", (u64)wait_status(child));
  sys(NR_close, fd);
  sys(NR_close, nb);
}

static u8 thread_stack[16384] __attribute__((aligned(16)));
static volatile u32 thread_tid;
static void thread_body(void *arg) { sleep_ms(100); }
static void threads(void) {
  thread_tid = 1;
  long tid = start_thread(thread_stack + sizeof thread_stack, (u32 *)&thread_tid, thread_body, 0);
  yes("a thread was made", tid > 0);
  show("pidfd_open of a thread that is not the leader", pidfd_open(tid, 0));
  join_thread(&thread_tid);
}

static void send_signal(void) {
  long me = sys(NR_getpid);
  long fd = pidfd_open(me, 0);
  show("pidfd_send_signal with signal 0 to this process", sys(NR_pidfd_send_signal, fd, 0, 0, 0));
  show("pidfd_send_signal with a flag", sys(NR_pidfd_send_signal, fd, 0, 0, 1));
  show("pidfd_send_signal with PIDFD_SIGNAL_THREAD_GROUP", sys(NR_pidfd_send_signal, fd, 0, 0, 2));
  show("pidfd_send_signal with two scopes", sys(NR_pidfd_send_signal, fd, 0, 0, 3));
  show("pidfd_send_signal with two scopes, to a bad descriptor", sys(NR_pidfd_send_signal, 99, 0, 0, 3));
  show("pidfd_send_signal with a flag that is not defined", sys(NR_pidfd_send_signal, fd, 0, 0, 8));
  show("pidfd_send_signal with a flag that is not defined, to a bad descriptor", sys(NR_pidfd_send_signal, 99, 0, 0, 8));
  show("pidfd_send_signal with a flag, high", sys(NR_pidfd_send_signal, fd, 0, 0, 1ul << 40));
  show("pidfd_send_signal to a bad descriptor", sys(NR_pidfd_send_signal, 99, 0, 0, 0));
  show("pidfd_send_signal to a descriptor that is not a pidfd", sys(NR_pidfd_send_signal, 1, 0, 0, 0));
  show("pidfd_send_signal to descriptor -1", sys(NR_pidfd_send_signal, -1, 0, 0, 0));
  show("pidfd_send_signal of signal 65", sys(NR_pidfd_send_signal, fd, 65, 0, 0));
  show("pidfd_send_signal of a signal that is far out", sys(NR_pidfd_send_signal, fd, 1ul << 40, 0, 0));
  show("pidfd_send_signal of a negative signal", sys(NR_pidfd_send_signal, fd, -1, 0, 0));
  show("pidfd_send_signal of signal 65 to a bad descriptor", sys(NR_pidfd_send_signal, 99, 65, 0, 0));
  show("pidfd_send_signal with a flag to a bad descriptor", sys(NR_pidfd_send_signal, 99, 0, 0, 1));
  show("pidfd_send_signal with a bad flag and a bad signal", sys(NR_pidfd_send_signal, fd, 65, 0, 1));
  sigaction(SIGUSR1, on_signal, 0, 0);
  show("pidfd_send_signal of SIGUSR1 to this process", sys(NR_pidfd_send_signal, fd, SIGUSR1, 0, 0));
  yes("the handler ran before the call returned", handled == SIGUSR1);

  // The siginfo the handler sees is as for kill.
  struct { int signo, errno_, code, pad, pid, uid; char rest[104]; } info = { 0 };
  u64 set = bit(SIGUSR2);
  sys(NR_rt_sigprocmask, 0, &set, 0, 8);
  sys(NR_pidfd_send_signal, fd, SIGUSR2, 0, 0);
  u64 pend = 0;
  sys(NR_rt_sigpending, &pend, 8);
  yes("a blocked signal is pending", pend & bit(SIGUSR2));
  struct timespec zero = { 0, 0 };
  show("rt_sigtimedwait takes it", sys(137, &set, &info, &zero, 8));
  show("si_code is SI_USER", info.code);
  yes("si_pid is this process", info.pid == me);

  // A signal that ends the child.
  long child = fork();
  if (child == 0) {
    sleep_ms(2000);
    quit(0);
  }
  long cfd = pidfd_open(child, 0);
  sleep_ms(20);
  show("pidfd_send_signal of SIGTERM to a child", sys(NR_pidfd_send_signal, cfd, SIGTERM, 0, 0));
  show_hex("the status of the child", (u64)wait_status(child));
  sys(NR_close, cfd);

  // A signal for a child that ended and was not waited for has no effect.
  child = fork();
  if (child == 0) quit(3);
  cfd = pidfd_open(child, 0);
  sleep_ms(100);
  show("pidfd_send_signal of SIGKILL to a child that ended", sys(NR_pidfd_send_signal, cfd, SIGKILL, 0, 0));
  show_hex("the status of that child is the one it ended with", (u64)wait_status(child));
  sys(NR_close, cfd);
  sys(NR_close, fd);
}

static void get_fd(void) {
  long me = sys(NR_getpid);
  long fd = pidfd_open(me, 0);
  long copy = sys(NR_pidfd_getfd, fd, 1, 0);
  yes("pidfd_getfd of standard output gives a descriptor", copy > 2);
  show("F_GETFD of the copy", sys(NR_fcntl, copy, F_GETFD));
  show("a write through the copy", sys(NR_write, copy, "copy\n", 5));
  show("pidfd_getfd with a flag", sys(NR_pidfd_getfd, fd, 1, 1));
  show("pidfd_getfd of a descriptor that is not open", sys(NR_pidfd_getfd, fd, 99, 0));
  show("pidfd_getfd of descriptor -1", sys(NR_pidfd_getfd, fd, -1, 0));
  show("pidfd_getfd of a descriptor that is far out", sys(NR_pidfd_getfd, fd, 1ul << 40, 0));
  show("pidfd_getfd through a descriptor that is not a pidfd", sys(NR_pidfd_getfd, 1, 1, 0));
  show("pidfd_getfd through a bad descriptor", sys(NR_pidfd_getfd, 99, 1, 0));
  show("pidfd_getfd with a bad flag and a bad descriptor", sys(NR_pidfd_getfd, fd, 99, 1));
  // The file of the child's pipe: the child writes, the parent takes the child's write end and writes to it itself.
  int p[2];
  sys(NR_pipe2, p, 0);
  long child = fork();
  if (child == 0) {
    sys(NR_close, p[0]);
    sleep_ms(300);
    quit(0);
  }
  long cfd = pidfd_open(child, 0);
  long w = sys(NR_pidfd_getfd, cfd, p[1], 0);
  yes("pidfd_getfd of the write end of a pipe in a child", w > 2);
  show("a write to the pipe through the copy", sys(NR_write, w, "x", 1));
  char b[4];
  show("the read end sees the byte", sys(NR_read, p[0], b, 4));
  show("a descriptor the child did not have", sys(NR_pidfd_getfd, cfd, 77, 0));
  sys(NR_close, w);
  sys(NR_close, p[1]);
  wait_status(child);
  long zc = fork();
  if (zc == 0) quit(0);
  long zfd = pidfd_open(zc, 0);
  sleep_ms(100);
  show("pidfd_getfd from a child that ended and is not waited for", sys(NR_pidfd_getfd, zfd, 1, 0));
  wait_status(zc);
  sys(NR_close, zfd);
  show("pidfd_getfd from a child that was waited for", sys(NR_pidfd_getfd, cfd, 1, 0));
  // The copy keeps the open file alive: it shares the position and the flags.
  long file = sys(NR_openat, AT_FDCWD, "/work/handles.txt", O_RDWR | O_CREAT | O_TRUNC, 0644);
  long fcopy = sys(NR_pidfd_getfd, fd, file, 0);
  sys(NR_write, file, "abc", 3);
  show("the position of the copy is the position of the file", sys(NR_lseek, fcopy, 0, 1));
  sys(NR_close, fcopy);
  sys(NR_close, file);
  sys(NR_close, copy);
  sys(NR_close, cfd);
  sys(NR_close, fd);
}

// A file in memory.
static long memfd(const char *name, u64 flags) { return sys(NR_memfd_create, name, flags); }

static void files(void) {
  long fd = memfd("a", 0);
  yes("memfd_create gives a descriptor", fd > 2);
  show("F_GETFD of a memfd made with no flags", sys(NR_fcntl, fd, F_GETFD));
  long cx = memfd("a", MFD_CLOEXEC);
  show("F_GETFD of a memfd made with MFD_CLOEXEC", sys(NR_fcntl, cx, F_GETFD));
  show("F_GETFL of a memfd", sys(NR_fcntl, fd, F_GETFL));
  long ap = memfd("a", 0);
  char all[8];
  sys(NR_write, ap, "abc", 3);
  sys(NR_lseek, ap, 0, 0);
  show("F_SETFL O_APPEND of a memfd", sys(NR_fcntl, ap, F_SETFL, O_APPEND));
  show("a write to a memfd opened to append, at its position 0", sys(NR_write, ap, "d", 1));
  show_text("the memfd holds", all, sys(NR_pread64, ap, all, 8, 0));
  show("a pwrite to a memfd opened to append", sys(NR_pwrite64, ap, "e", 1, 0));
  show_text("the memfd holds now", all, sys(NR_pread64, ap, all, 8, 0));
  sys(NR_close, ap);
  show("memfd_create with an empty name", memfd("", 0) > 2);
  show("memfd_create with a name that is not defined, bit 8", memfd("a", 0x100));
  show("memfd_create with a flag that is far out", memfd("a", 1ul << 40));
  show("memfd_create with MFD_EXEC and MFD_NOEXEC_SEAL", memfd("a", MFD_EXEC | MFD_NOEXEC_SEAL));
  show("memfd_create with MFD_EXEC", memfd("a", MFD_EXEC) > 2);
  show("memfd_create with a bad name", memfd((const char *)BAD, 0));
  show("memfd_create with no name", memfd(0, 0));
  char name[300];
  for (int i = 0; i < 299; i++) name[i] = 'n';
  name[249] = 0;
  show("memfd_create with a name of 249 bytes", memfd(name, 0) > 2);
  name[249] = 'n';
  name[250] = 0;
  show("memfd_create with a name of 250 bytes", memfd(name, 0));
  name[250] = 'n';
  name[299] = 0;
  show("memfd_create with a name of 299 bytes", memfd(name, 0));
  show("memfd_create with a bad name and a bad flag", memfd((const char *)BAD, 0x100));

  struct stat st;
  show("fstat of a new memfd", sys(NR_fstat, fd, &st));
  show_oct("its mode", st.mode);
  show("its size", st.size);
  show("its link count", st.nlink);
  show("its owner", st.uid);
  show("its group", st.gid);
  show("its block size", st.blksize);
  show("its device number of a device", st.rdev);
  u64 sf[8] = { 0 };
  show("fstatfs of a memfd", sys(NR_fstatfs, fd, sf));
  show_hex("the file system type of a memfd", sf[0]);
  show("a read of the empty file", sys(NR_read, fd, name, 10));
  show("a write", sys(NR_write, fd, "hello", 5));
  show("the size after the write", (sys(NR_fstat, fd, &st), st.size));
  show("the position after the write", sys(NR_lseek, fd, 0, 1));
  show("a read at the end", sys(NR_read, fd, name, 10));
  show("lseek to the start", sys(NR_lseek, fd, 0, 0));
  show_text("the bytes read back", name, sys(NR_read, fd, name, 10));
  show("lseek from the end", sys(NR_lseek, fd, -2, 2));
  show_text("the last two bytes", name, sys(NR_read, fd, name, 10));
  show("lseek to a negative position", sys(NR_lseek, fd, -1, 0));
  show("lseek past the end", sys(NR_lseek, fd, 100, 0));
  show("a read past the end", sys(NR_read, fd, name, 10));
  show("a write past the end", sys(NR_write, fd, "!", 1));
  show("the size after the write past the end", (sys(NR_fstat, fd, &st), st.size));
  show("pread64 in the gap", sys(NR_pread64, fd, name, 3, 50));
  show_text("the gap holds zeros", name, 3);
  show("pread64 at the start", sys(NR_pread64, fd, name, 5, 0));
  show_text("the start", name, 5);
  show("pwrite64 at 2", sys(NR_pwrite64, fd, "LL", 2, 2));
  show("pread64 shows it", sys(NR_pread64, fd, name, 5, 0));
  show_text("the changed bytes", name, 5);
  show("the position was not moved by pread64 and pwrite64", sys(NR_lseek, fd, 0, 1));
  show("pread64 at a negative offset", sys(NR_pread64, fd, name, 5, -1));
  show("pwrite64 at a negative offset", sys(NR_pwrite64, fd, "x", 1, -1));
  show("pread64 of no bytes", sys(NR_pread64, fd, name, 0, 0));
  show("read into a bad buffer", sys(NR_read, fd, BAD, 4));
  show("write from a bad buffer", sys(NR_write, fd, BAD, 4));
  show("read of no bytes", sys(NR_read, fd, name, 0));
  show("write of no bytes", sys(NR_write, fd, name, 0));
  show("ftruncate to 3", sys(NR_ftruncate, fd, 3));
  show("the size after ftruncate", (sys(NR_fstat, fd, &st), st.size));
  show("pread64 at 0", sys(NR_pread64, fd, name, 10, 0));
  show_text("what is left", name, 3);
  show("ftruncate to 8", sys(NR_ftruncate, fd, 8));
  show("pread64 shows zeros after growing", sys(NR_pread64, fd, name, 10, 0));
  show_text("the grown file", name, 8);
  show("ftruncate to -1", sys(NR_ftruncate, fd, -1));
  show("ftruncate of a bad descriptor", sys(NR_ftruncate, 99, 0));
  show("ftruncate to a size that no memory holds", sys(NR_ftruncate, fd, 1l << 62));
  show("the size after the refused ftruncate", (sys(NR_fstat, fd, &st), st.size));
  show("ftruncate to the largest size of a file", sys(NR_ftruncate, fd, 0x7fffffffffffffffl));
  show("pwrite64 of two bytes at the last offset but one", sys(NR_pwrite64, fd, "xy", 2, 0x7ffffffffffffffel));
  show("pwrite64 of a byte at the last offset", sys(NR_pwrite64, fd, "x", 1, 0x7fffffffffffffffl));
  show("the size after them", (sys(NR_fstat, fd, &st), st.size));
  show("ftruncate to 0", sys(NR_ftruncate, fd, 0));
  show("a write at an offset that no file reaches", sys(NR_pwrite64, fd, "x", 1, 0x7ffffffffffffffel));
  show("the size after it", (sys(NR_fstat, fd, &st), st.size));

  long sp = memfd("sparse", 0);
  long whole = memfd("whole", 0);
  sys(NR_ftruncate, sp, 16384);
  show("lseek with a whence that is not defined", sys(NR_lseek, whole, 0, 5));
  show("a read of the first page of an empty file made large", sys(NR_pread64, sp, name, 4, 0));
  show_text("is zeros", name, 4);

  // Positions and sharing: dup shares the open file; separate memfds share nothing.
  sys(NR_ftruncate, fd, 0);
  sys(NR_lseek, fd, 0, 0);
  long d = sys(NR_dup, fd);
  show("write through the original", sys(NR_write, fd, "ab", 2));
  show("the duplicate shares the position", sys(NR_lseek, d, 0, 1));
  show("write through the duplicate", sys(NR_write, d, "cd", 2));
  show("pread64 sees both", sys(NR_pread64, fd, name, 8, 0));
  show_text("the bytes", name, 4);
  long other = memfd("a", 0);
  show("another memfd is empty", sys(NR_read, other, name, 8));
  sys(NR_close, d);
  show("the original lives on after the duplicate closes", sys(NR_pread64, fd, name, 8, 0));

  // A file in memory goes through fork: parent and child share the open file.
  sys(NR_lseek, fd, 0, 0);
  long child = fork();
  if (child == 0) {
    char c[8];
    long n = sys(NR_read, fd, c, 2);
    sys(NR_write, fd, "XY", 2);
    quit((int)n);
  }
  show_hex("the child read the first two bytes", (u64)wait_status(child));
  show("the position is shared with the child", sys(NR_lseek, fd, 0, 1));
  show("pread64 sees the child's write", sys(NR_pread64, fd, name, 8, 0));
  show_text("the bytes", name, 6);

  // Writes beyond the first page and a file that is mapped.
  long big = memfd("big", 0);
  char page[4096];
  for (int i = 0; i < 4096; i++) page[i] = (char)('a' + i % 26);
  sys(NR_write, big, page, 4096);
  sys(NR_write, big, "tail", 4);
  char *m = (char *)sys(NR_mmap, 0, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE, big, 0);
  yes("mmap of a memfd, private", (long)m > 0);
  yes("the mapping holds the first page", m[0] == 'a' && m[25] == 'z' && m[4095] == (char)('a' + 4095 % 26));
  yes("the mapping holds the tail", m[4096] == 't' && m[4099] == 'l' && m[4100] == 0);
  m[0] = 'Z';
  show("pread64 shows the file did not change", sys(NR_pread64, big, name, 1, 0));
  show_text("the first byte", name, 1);
  show("munmap", sys(NR_munmap, m, 8192));
  show("mmap with an offset that is not a page", sys(NR_mmap, 0, 4096, PROT_READ, MAP_PRIVATE, big, 1));
  show("mmap of no bytes", sys(NR_mmap, 0, 0, PROT_READ, MAP_PRIVATE, big, 0));
  m = (char *)sys(NR_mmap, 0, 4096, PROT_READ, MAP_PRIVATE, big, 4096);
  yes("mmap of the second page", (long)m > 0 && m[0] == 't');
  sys(NR_munmap, m, 4096);

  // Closing every descriptor of a file frees it: no way to see it but the number of descriptors that can be made.
  int n = 0;
  for (; n < 200; n++) {
    long x = memfd("x", MFD_CLOEXEC);
    if (x < 0) break;
    sys(NR_ftruncate, x, 1 << 16);
    sys(NR_close, x);
  }
  show("many memfds made and closed", n);
}

static long flock(long fd, long op) { return sys(NR_flock, fd, op); }
static long open_rw(const char *path) { return sys(NR_openat, AT_FDCWD, path, O_RDWR | O_CREAT, 0644); }

static void locks(void) {
  show("flock of a bad descriptor", flock(99, LOCK_EX));
  long a = open_rw("/work/lock.txt");
  long b = open_rw("/work/lock.txt");
  show("flock of operation 0", flock(a, 0));
  show("flock of LOCK_NB alone", flock(a, LOCK_NB));
  show("flock of LOCK_SH and LOCK_EX", flock(a, LOCK_SH | LOCK_EX));
  show("flock of LOCK_UN and LOCK_EX", flock(a, LOCK_UN | LOCK_EX));
  show("flock of a bit that is not defined", flock(a, 16));
  show("flock of LOCK_MAND", flock(a, 32));
  show("flock of LOCK_MAND and LOCK_SH", flock(a, 32 | LOCK_SH));
  show("LOCK_UN with LOCK_NB", flock(a, LOCK_UN | LOCK_NB));
  show("flock of LOCK_MAND to a bad descriptor", flock(99, 32));
  show("flock of LOCK_MAND and a bit that is not defined", flock(a, 32 | 16));
  show("flock of a high bit", flock(a, 1ul << 40));
  show("flock of a bad descriptor and operation 0", flock(99, 0));
  show("LOCK_UN of a file that is not locked", flock(a, LOCK_UN));
  show("LOCK_EX", flock(a, LOCK_EX));
  show("LOCK_EX again on the same open file", flock(a, LOCK_EX));
  show("LOCK_EX|LOCK_NB on another open file of it", flock(b, LOCK_EX | LOCK_NB));
  show("LOCK_SH|LOCK_NB on another open file of it", flock(b, LOCK_SH | LOCK_NB));
  long d = sys(NR_dup, a);
  show("LOCK_EX|LOCK_NB through a duplicate", flock(d, LOCK_EX | LOCK_NB));
  show("close of the original", sys(NR_close, a));
  show("the duplicate still holds the lock", flock(b, LOCK_EX | LOCK_NB));
  show("LOCK_UN through the duplicate", flock(d, LOCK_UN));
  show("then the other open file gets it", flock(b, LOCK_EX | LOCK_NB));
  show("LOCK_UN through the duplicate does not take it back", flock(d, LOCK_UN));
  show("the other open file still has it", flock(d, LOCK_SH | LOCK_NB));
  show("LOCK_UN", flock(b, LOCK_UN));
  show("LOCK_SH|LOCK_NB on the first", flock(d, LOCK_SH | LOCK_NB));
  show("LOCK_SH|LOCK_NB on the second", flock(b, LOCK_SH | LOCK_NB));
  show("LOCK_EX|LOCK_NB with another share held", flock(b, LOCK_EX | LOCK_NB));
  show("the share of the first is kept after the refused upgrade", flock(d, LOCK_EX | LOCK_NB));
  show("LOCK_UN of the second", flock(b, LOCK_UN));
  show("the first upgrades with no other share", flock(d, LOCK_EX | LOCK_NB));
  show("the first downgrades", flock(d, LOCK_SH | LOCK_NB));
  show("another share is possible", flock(b, LOCK_SH | LOCK_NB));
  show("LOCK_UN of the first", flock(d, LOCK_UN));
  show("LOCK_UN of the second again", flock(b, LOCK_UN));

  // A read-only descriptor takes a lock too, and so do files that are not regular.
  long ro = sys(NR_openat, AT_FDCWD, "/work/lock.txt", 0);
  show("LOCK_EX on a descriptor open for reading", flock(ro, LOCK_EX));
  show("LOCK_UN of it", flock(ro, LOCK_UN));
  long wo = sys(NR_openat, AT_FDCWD, "/work/lock.txt", O_WRONLY);
  show("LOCK_SH on a descriptor open for writing", flock(wo, LOCK_SH));
  show("LOCK_UN of it again", flock(wo, LOCK_UN));
  long dir = sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY);
  show("LOCK_EX on a directory", flock(dir, LOCK_EX));
  long dir2 = sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY);
  show("LOCK_EX|LOCK_NB on a second open of the directory", flock(dir2, LOCK_EX | LOCK_NB));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("LOCK_EX on a pipe", flock(p[0], LOCK_EX));
  show("LOCK_EX|LOCK_NB on the other end of the pipe", flock(p[1], LOCK_EX | LOCK_NB));
  long ev = sys(NR_eventfd2, 0, 0);
  show("LOCK_EX on an eventfd", flock(ev, LOCK_EX));
  long mf = memfd("m", 0);
  show("LOCK_EX on a memfd", flock(mf, LOCK_EX));
  show("LOCK_EX|LOCK_NB on a duplicate of the memfd", flock(sys(NR_dup, mf), LOCK_EX | LOCK_NB));
  long pf = pidfd_open(sys(NR_getpid), 0);
  show("LOCK_EX on a pidfd", flock(pf, LOCK_EX));
  long opath = sys(NR_openat, AT_FDCWD, "/work/lock.txt", 010000000);
  show("LOCK_EX on an O_PATH descriptor", flock(opath, LOCK_EX));
  show("LOCK_UN on an O_PATH descriptor", flock(opath, LOCK_UN));

  // The lock is on the open file: a child that inherits the descriptor holds the same lock; its own open conflicts.
  show("LOCK_EX before the fork", flock(b, LOCK_EX));
  long child = fork();
  if (child == 0) {
    long own = open_rw("/work/lock.txt");
    long r1 = flock(own, LOCK_EX | LOCK_NB);
    long r2 = flock(b, LOCK_EX | LOCK_NB);
    quit((r1 < 0 ? 1 : 0) + (r2 == 0 ? 2 : 0));
  }
  show_hex("the child's own open conflicts (1) and the inherited descriptor does not (2)", (u64)wait_status(child) >> 8);
  show("LOCK_UN before the next part", flock(b, LOCK_UN));

  // A wait for a lock ends when the holder lets go.
  show("LOCK_EX of the parent", flock(b, LOCK_EX));
  child = fork();
  if (child == 0) {
    long own = open_rw("/work/lock.txt");
    long r = flock(own, LOCK_EX);
    quit(r == 0 ? 5 : 6);
  }
  sleep_ms(100);
  int status = -1;
  show("the child waits for the lock", sys(NR_wait4, child, &status, WNOHANG, 0));
  show("LOCK_UN wakes it", flock(b, LOCK_UN));
  show_hex("the child got the lock", (u64)wait_status(child) >> 8);

  // The end of the holder releases the lock, with no unlock.
  child = fork();
  if (child == 0) {
    long own = open_rw("/work/lock.txt");
    flock(own, LOCK_EX);
    sleep_ms(100);
    quit(0);
  }
  sleep_ms(30);
  show("the child holds the lock", flock(b, LOCK_EX | LOCK_NB));
  show("a wait for the lock with the child ending", flock(b, LOCK_EX));
  wait_status(child);
  show("LOCK_UN", flock(b, LOCK_UN));

  // A handler interrupts the wait for a lock.
  show("LOCK_EX of the parent again", flock(b, LOCK_EX));
  child = fork();
  if (child == 0) {
    long own = open_rw("/work/lock.txt");
    handled = 0;
    sigaction(SIGUSR1, on_signal, 0, 0);
    long r = flock(own, LOCK_EX);
    quit(r == -4 && handled == SIGUSR1 ? 8 : 9);
  }
  // The signal is sent until the child has ended: one that came before the child waited would leave it waiting for ever.
  int ended = 0;
  while (sys(NR_wait4, child, &ended, WNOHANG, 0) == 0) {
    sleep_ms(10);
    sys(NR_kill, child, SIGUSR1);
  }
  show_hex("a signal ends the wait with EINTR", (u64)ended >> 8);
  show("LOCK_UN", flock(b, LOCK_UN));

  show("close of the last descriptor releases", sys(NR_close, b));
  long c = open_rw("/work/lock.txt");
  show("a new open takes the lock", flock(c, LOCK_EX | LOCK_NB));
  show("close of the holder, with the child's descriptors long gone", sys(NR_close, c));
  long e = open_rw("/work/lock.txt");
  show("and then it is free", flock(e, LOCK_EX | LOCK_NB));
}

int main(int argc, char **argv, char **envp) {
  open_and_poll();
  threads();
  send_signal();
  get_fd();
  files();
  locks();
  return 0;
}

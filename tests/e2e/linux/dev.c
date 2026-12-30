// The character devices every program expects in /dev: null, zero, full, urandom, random and tty. Their stat, their reads and writes, their positions,
// and what a mapping of them does. The directory /dev holds these and the four links to the descriptors.
#include "sys.h"

static long open(const char *path, long flags, long mode) { return sys(NR_openat, AT_FDCWD, path, flags, mode); }

static void stat_device(const char *path) {
  struct stat s;
  long r = sys(NR_newfstatat, AT_FDCWD, path, &s, 0);
  label(path);
  if (r < 0) {
    result(r);
  } else {
    say("mode ");
    oct(s.mode);
    say(" rdev ");
    hex(s.rdev);
    say(" size ");
    num(s.size);
    say(" nlink ");
    num(s.nlink);
    say(" uid ");
    num(s.uid);
    say(" gid ");
    num(s.gid);
    say(" blocks ");
    num(s.blocks);
  }
  end();
}

static int zeros(const u8 *b, long n) {
  for (long i = 0; i < n; i++)
    if (b[i]) return 0;
  return 1;
}

static void device(const char *path) {
  static u8 buf[256];
  label("== ");
  say(path);
  end();
  stat_device(path);
  long fd = show("open", open(path, O_RDWR, 0));
  if (fd < 0) return;
  struct stat s;
  show("fstat", sys(NR_fstat, fd, &s));
  show_oct("   mode", s.mode);
  show_hex("   rdev", s.rdev);
  show("   size", s.size);
  show("   nlink", s.nlink);
  for (int i = 0; i < 256; i++) buf[i] = 0x5a;
  long n = show("read 16", sys(NR_read, fd, buf, 16));
  yes("   the bytes are zeros", n > 0 && zeros(buf, n));
  yes("   the rest of the buffer is untouched", buf[16] == 0x5a);
  show("read 0", sys(NR_read, fd, buf, 0));
  show("write 5", sys(NR_write, fd, "hello", 5));
  show("write 0", sys(NR_write, fd, "", 0));
  show("lseek set 100", sys(NR_lseek, fd, 100, 0));
  show("lseek cur", sys(NR_lseek, fd, 0, 1));
  show("lseek cur 5", sys(NR_lseek, fd, 5, 1));
  show("lseek end", sys(NR_lseek, fd, 0, 2));
  show("lseek end -1", sys(NR_lseek, fd, -1, 2));
  show("lseek set -1", sys(NR_lseek, fd, -1, 0));
  show("lseek set 0", sys(NR_lseek, fd, 0, 0));
  show("lseek of an unknown kind", sys(NR_lseek, fd, 0, 9));
  sys(NR_read, fd, buf, 16);
  show("lseek cur after a read", sys(NR_lseek, fd, 0, 1));
  sys(NR_write, fd, "hello", 5);
  show("lseek cur after a write", sys(NR_lseek, fd, 0, 1));
  show("pread 4 at 10", sys(NR_pread64, fd, buf, 4, 10));
  show("pwrite 4 at 10", sys(NR_pwrite64, fd, "abcd", 4, 10));
  show("ioctl TCGETS", sys(NR_ioctl, fd, 0x5401, buf));
  show("dup", sys(NR_dup, fd) >= 0);
  show("fcntl F_GETFL", sys(NR_fcntl, fd, F_GETFL) & 3);
  show("getdents64", sys(NR_getdents64, fd, buf, 256));
  show("close", sys(NR_close, fd));
  fd = show("open read-only", open(path, 0, 0));
  show("   write", sys(NR_write, fd, "x", 1));
  sys(NR_close, fd);
  fd = show("open write-only", open(path, O_WRONLY, 0));
  show("   read", sys(NR_read, fd, buf, 1));
  sys(NR_close, fd);
  fd = show("open with O_TRUNC", open(path, O_WRONLY | O_TRUNC, 0));
  sys(NR_close, fd);
  fd = show("open with O_APPEND", open(path, O_WRONLY | O_APPEND, 0));
  show("   write", sys(NR_write, fd, "x", 1));
  sys(NR_close, fd);
  show("open with O_CREAT and O_EXCL", open(path, O_CREAT | O_EXCL | O_WRONLY, 0600));
  show("open with O_CREAT", open(path, O_CREAT | O_WRONLY, 0600) >= 0);
  show("open with O_DIRECTORY", open(path, O_DIRECTORY, 0));
  show("open with O_NOFOLLOW", open(path, O_NOFOLLOW, 0) >= 0);
  static char name[64];
  long k = len(path);
  for (long i = 0; i < k; i++) name[i] = path[i];
  name[k] = '/';
  name[k + 1] = 'x';
  name[k + 2] = 0;
  show("open below it", open(name, 0, 0));
}

static void random_bytes(void) {
  static u8 a[64], b[64];
  long fd = open("/dev/urandom", 0, 0), same_bytes = 1;
  show("read 64 of urandom", sys(NR_read, fd, a, 64));
  show("read 64 of urandom again", sys(NR_read, fd, b, 64));
  for (int i = 0; i < 64; i++) same_bytes &= a[i] == b[i];
  yes("the two reads differ", !same_bytes);
  yes("the first read is not all zeros", !zeros(a, 64));
  static u8 big[200000];
  show("read 200000 of urandom", sys(NR_read, fd, big, 200000));
  yes("the last bytes are not all zeros", !zeros(big + 199000, 1000));
  sys(NR_close, fd);
  fd = open("/dev/random", 0, 0);
  show("read 64 of random", sys(NR_read, fd, a, 64));
  yes("they are not all zeros", !zeros(a, 64));
  sys(NR_close, fd);
}

static void big_io(void) {
  static u8 big[200000];
  long fd = open("/dev/zero", O_RDWR, 0);
  for (int i = 0; i < 200000; i++) big[i] = 7;
  show("read 200000 of zero", sys(NR_read, fd, big, 200000));
  yes("all zeros", zeros(big, 200000));
  show("write 200000 to zero", sys(NR_write, fd, big, 200000));
  sys(NR_close, fd);
  fd = open("/dev/null", O_RDWR, 0);
  show("write 200000 to null", sys(NR_write, fd, big, 200000));
  show("read 200000 of null", sys(NR_read, fd, big, 200000));
  sys(NR_close, fd);
  fd = open("/dev/full", O_RDWR, 0);
  show("write 200000 to full", sys(NR_write, fd, big, 200000));
  static long iov[2] = { 0, 2 };
  iov[0] = (long)"ab";
  show("writev to full", sys(NR_writev, fd, iov, 1));
  sys(NR_close, fd);
}

static void maps(void) {
  enum { PROT_RW = 3, MAP_SHARED = 1, MAP_PRIVATE = 2 };
  long fd = open("/dev/zero", O_RDWR, 0);
  long a = sys(NR_mmap, 0, 8192, PROT_RW, MAP_PRIVATE, fd, 0);
  yes("private map of zero", a > 0);
  if (a > 0) {
    volatile u8 *p = (u8 *)a;
    yes("   it reads as zeros", p[0] == 0 && p[8191] == 0);
    p[5] = 9;
    yes("   it writes", p[5] == 9);
    show("   munmap", sys(NR_munmap, a, 8192));
  }
  long b = sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE, fd, 4096);
  yes("private map of zero at an offset", b > 0);
  show("map of zero at an unaligned offset", sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE, fd, 1));
  sys(NR_close, fd);
  fd = open("/dev/null", O_RDWR, 0);
  show("private map of null", sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE, fd, 0));
  sys(NR_close, fd);
  fd = open("/dev/urandom", 0, 0);
  show("private map of urandom", sys(NR_mmap, 0, 4096, 1, MAP_PRIVATE, fd, 0));
  sys(NR_close, fd);
  fd = open("/dev/full", O_RDWR, 0);
  show("private map of full", sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE, fd, 0));
  sys(NR_close, fd);
}

// A shared mapping of /dev/zero is shared memory: a child and its parent see each other's stores, and the object has as many bytes as the mapping,
// whatever offset it was made at.
static void shared_zero(void) {
  enum { PROT_RW = 3, MAP_SHARED = 1 };
  static int status;
  long fd = open("/dev/zero", O_RDWR, 0);
  volatile u8 *m = (volatile u8 *)sys(NR_mmap, 0, 8192, PROT_RW, MAP_SHARED, fd, 0);
  long pid = sys(NR_clone, SIGCHLD, 0, 0, 0, 0);
  if (pid == 0) {
    m[1] = 'z';
    sys(NR_exit_group, 0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("the store of a child in a shared map of zero", m[1]);
  volatile u8 *at = (volatile u8 *)sys(NR_mmap, 0, 8192, PROT_RW, MAP_SHARED, fd, 4096);
  for (long page = 0; page < 2; page++) {
    pid = sys(NR_clone, SIGCHLD, 0, 0, 0, 0);
    if (pid == 0) {
      at[page * 4096] = 1;
      sys(NR_exit_group, 0);
    }
    sys(NR_wait4, pid, &status, 0, 0);
    show("status of a store in a page of a shared map of zero at an offset", status);
  }
  sys(NR_close, fd);
}

// The permissions, the offset and the name that /proc/self/maps has for the mapping that starts at p. The device and the inode are the kernel's own.
static void maps_line(const char *what, volatile void *p) {
  static char text[65536];
  long fd = open("/proc/self/maps", 0, 0), n = 0, got;
  while ((got = sys(NR_read, fd, text + n, (long)sizeof text - 1 - n)) > 0) n += got;
  sys(NR_close, fd);
  for (char *line = text, *next; line < text + n; line = next + 1) {
    for (next = line; next < text + n && *next != '\n'; next++) {}
    u64 start = 0;
    char *c = line;
    for (; *c != '-'; c++) start = start * 16 + (*c <= '9' ? *c - '0' : *c - 'a' + 10);
    if (start != (u64)p) continue;
    char *field[6];
    int fields = 0;
    for (; c < next && fields < 6; c++)
      if (c[-1] == ' ' && *c != ' ') field[fields++] = c;
    say(what);
    say(": ");
    bytes(field[0], 14);   // the permissions and the offset
    if (fields > 4) bytes(field[4], (u64)(next - field[4]));   // the name
    end();
  }
}

// A descriptor that is not open for writing shares nothing: zero memory that can never be written.
static void zero_opened_to_read(void) {
  long fd = open("/dev/zero", 0, 0);
  volatile char *m = (volatile char *)sys(NR_mmap, 0, 2 * 4096, 1, 1, fd, 4096);
  show("the second page of a map of zero opened to read", m[4096]);
  show("MADV_FREE of it", sys(NR_madvise, m, 4096, 8));
  show("MADV_REMOVE of it", sys(NR_madvise, m, 4096, 9));
  show("mprotect to write", sys(NR_mprotect, m, 4096, 3));
  maps_line("maps", m);
  sys(NR_munmap, m, 2 * 4096);
  sys(NR_close, fd);
}

static void shared_zero_name(void) {
  long fd = open("/dev/zero", O_RDWR, 0);
  volatile char *m = (volatile char *)sys(NR_mmap, 0, 4096, 3, 1, fd, 4096);
  maps_line("maps of a shared map of zero", m);
  sys(NR_munmap, m, 4096);
  sys(NR_close, fd);
}

// The names /dev lists, as the presence of each: a kernel lists them in an order of its own.
static void directory(void) {
  static char buf[4096];
  static const char *const names[] = { "null", "zero", "full", "urandom", "random", "tty" };
  long fd = open("/dev", O_DIRECTORY, 0), used = 0, n;
  show("open /dev", fd >= 0);
  while ((n = sys(NR_getdents64, fd, buf + used, sizeof buf - used)) > 0) used += n;
  int found[6] = {0}, types[6] = {0}, others = 0;
  for (long at = 0; at < used;) {
    u16 reclen = *(u16 *)(buf + at + 16);
    const char *name = buf + at + 19;
    u8 type = *(u8 *)(buf + at + 18);
    int known = same(name, ".") || same(name, "..");
    for (int i = 0; i < 6; i++)
      if (same(name, names[i])) {
        found[i] = 1;
        types[i] = type;
        known = 1;
      }
    if (!known) others++;
    at += reclen;
  }
  for (int i = 0; i < 6; i++) {
    label(names[i]);
    say("type ");
    num(types[i]);
    end();
  }
  for (int i = 0; i < 6; i++) yes(names[i], found[i]);
  show("other entries", others);
  struct stat s;
  show("stat /dev", sys(NR_newfstatat, AT_FDCWD, "/dev", &s, 0));
  show_oct("   mode", s.mode & 0170000);
  sys(NR_close, fd);
}

int main(int argc, char **argv, char **envp) {
  int nullfd = open("/dev/null", O_WRONLY, 0);
  int ep = sys(NR_epoll_create1, 0), pipe[2];
  u64 event[2] = { 1, 1 };
  const char *sinks[] = { "/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom" };
  for (int i = 0; i < 5; i++) {
    int fd = open(sinks[i], O_RDWR, 0);
    show(sinks[i], sys(NR_epoll_ctl, ep, 1, fd, event));
    struct { int fd; u16 events, revents; } poll = { fd, 0x3ff, 0 };
    struct timespec zero = { 0 };
    sys(NR_ppoll, &poll, 1, &zero);
    show("poll", poll.revents);
    if (sys(NR_pipe2, pipe, 0)) return 1;
    sys(NR_write, pipe[1], "abc", 3);
    show("splice", sys(76, pipe[0], 0, fd, 0, 3, 2));
    sys(NR_close, pipe[0]);
    sys(NR_close, pipe[1]);
    sys(NR_close, fd);
  }
  show("null hole", sys(NR_lseek, nullfd, 0, 4));
  if (sys(NR_pipe2, pipe, 0)) return 1;
  sys(NR_write, pipe[1], "x", 1);
  show("splice to null", sys(76, pipe[0], 0, nullfd, 0, 1, 2));
  sys(NR_close, pipe[0]);
  sys(NR_close, pipe[1]);
  sys(NR_close, nullfd);
  sys(NR_close, ep);
  static char block[4 << 20];
  struct { void *base; u64 size; } vec[512];
  for (int i = 0; i < 512; i++) {
    vec[i].base = block;
    vec[i].size = sizeof block;
  }
  int zero = open("/dev/zero", 0, 0);
  show("readv limit", sys(NR_readv, zero, vec, 512));
  sys(NR_close, zero);
  directory();
  static const char *const paths[] = { "/dev/null", "/dev/zero", "/dev/full", "/dev/urandom", "/dev/random" };
  for (int i = 0; i < 5; i++) device(paths[i]);
  random_bytes();
  big_io();
  maps();
  shared_zero();
  zero_opened_to_read();
  shared_zero_name();
  stat_device("/dev/tty");
  show("open /dev/tty", open("/dev/tty", O_RDWR, 0));
  show("open /dev/tty read-only", open("/dev/tty", 0, 0));
  return 0;
}

// Clocks, random bytes, the identity of the system and of the process, the umask and the working directory.
#include "sys.h"

static void clocks(void) {
  struct timespec a = { -1, -1 }, b = { -1, -1 };
  show("CLOCK_REALTIME", sys(NR_clock_gettime, 0, &a));
  yes("it is after 2020", a.sec > 1577836800);
  yes("nanoseconds are below a second", a.nsec >= 0 && a.nsec < 1000000000);
  show("CLOCK_MONOTONIC", sys(NR_clock_gettime, 1, &a));
  sys(NR_clock_gettime, 1, &b);
  yes("it does not go back", b.sec > a.sec || (b.sec == a.sec && b.nsec >= a.nsec));
  yes("nanoseconds are below a second", a.nsec >= 0 && a.nsec < 1000000000);
  show("CLOCK_MONOTONIC_RAW", sys(NR_clock_gettime, 4, &a));
  show("CLOCK_REALTIME_COARSE", sys(NR_clock_gettime, 5, &a));
  show("CLOCK_MONOTONIC_COARSE", sys(NR_clock_gettime, 6, &a));
  show("CLOCK_BOOTTIME", sys(NR_clock_gettime, 7, &a));
  show("a clock that does not exist", sys(NR_clock_gettime, 100, &a));
  show("a bad address", sys(NR_clock_gettime, 0, 8));
  struct timespec tv = { -1, -1 };
  long zone[2] = { 7, 7 };
  show("gettimeofday", sys(NR_gettimeofday, &tv, 0));
  yes("it is after 2020", tv.sec > 1577836800);
  yes("microseconds are below a second", tv.nsec >= 0 && tv.nsec < 1000000);
  show("gettimeofday with a zone", sys(NR_gettimeofday, &tv, zone));
  show("the zone is zero", zone[0] | zone[1]);
  show("gettimeofday without a time", sys(NR_gettimeofday, 0, 0));
  show("gettimeofday into a bad address", sys(NR_gettimeofday, 8, 0));
  show("gettimeofday into a bad zone", sys(NR_gettimeofday, &tv, 8));
  struct timespec t = { 0, 1000000 };
  sys(NR_clock_gettime, 1, &a);
  show("nanosleep 1 ms", sys(NR_nanosleep, &t, 0));
  sys(NR_clock_gettime, 1, &b);
  yes("at least 1 ms passed", (b.sec - a.sec) * 1000000000 + b.nsec - a.nsec >= 1000000);
  t.nsec = 1000000000;
  show("nanosleep with a bad nanosecond count", sys(NR_nanosleep, &t, 0));
  t.sec = -1;
  t.nsec = 0;
  show("nanosleep with negative seconds", sys(NR_nanosleep, &t, 0));
  show("nanosleep with a bad address", sys(NR_nanosleep, 8, 0));
  t.sec = 0;
  show("nanosleep 0", sys(NR_nanosleep, &t, 0));
  t.nsec = 1000000;
  show("clock_nanosleep CLOCK_MONOTONIC 1 ms", sys(NR_clock_nanosleep, 1, 0, &t, 0));
  show("clock_nanosleep CLOCK_REALTIME 1 ms", sys(NR_clock_nanosleep, 0, 0, &t, 0));
  show("clock_nanosleep until a time that has passed", sys(NR_clock_nanosleep, 1, 1, &t, 0));
  show("clock_nanosleep with a clock that does not exist", sys(NR_clock_nanosleep, 100, 0, &t, 0));
  t.nsec = -1;
  show("clock_nanosleep with a bad nanosecond count", sys(NR_clock_nanosleep, 1, 0, &t, 0));
  show("clock_nanosleep with a bad address", sys(NR_clock_nanosleep, 1, 0, 8, 0));
}

static void random(void) {
  static u8 a[512], b[16];
  show("getrandom 16", sys(NR_getrandom, a, 16, 0));
  show("getrandom 16 again", sys(NR_getrandom, b, 16, 0));
  int differ = 0;
  for (int i = 0; i < 16; i++) differ |= a[i] != b[i];
  yes("the bytes differ", differ);
  show("getrandom 0", sys(NR_getrandom, a, 0, 0));
  show("getrandom 256", sys(NR_getrandom, a, 256, 0));
  show("getrandom 512", sys(NR_getrandom, a, 512, 0));
  int filled = 0;
  for (int i = 384; i < 512; i++) filled |= a[i];
  yes("the last bytes are filled", filled);
  show("getrandom GRND_NONBLOCK", sys(NR_getrandom, a, 16, 1));
  show("getrandom GRND_RANDOM", sys(NR_getrandom, a, 16, 2));
  show("getrandom GRND_INSECURE", sys(NR_getrandom, a, 16, 4));
  show("getrandom GRND_RANDOM|GRND_INSECURE", sys(NR_getrandom, a, 16, 6));
  show("getrandom into a bad address", sys(NR_getrandom, 8, 16, 0));
}

static void identity(void) {
  static char u[6 * 65];
  show("uname", sys(NR_uname, u));
  show_text("sysname", u, (long)len(u));
  show_text("machine", u + 4 * 65, (long)len(u + 4 * 65));
  yes("the node has a name", u[65] != 0);
  yes("the release starts with a digit", u[2 * 65] >= '0' && u[2 * 65] <= '9');
  show("uname into a bad address", sys(NR_uname, 8));
  long pid = sys(NR_getpid);
  yes("getpid is positive", pid > 0);
  yes("gettid is the pid", sys(NR_gettid) == pid);
  yes("getppid is positive and another process", sys(NR_getppid) > 0 && sys(NR_getppid) != pid);
  yes("set_tid_address returns the tid", sys(NR_set_tid_address, 0) == pid);
  show("getuid", sys(NR_getuid));
  show("geteuid", sys(NR_geteuid));
  show("getgid", sys(NR_getgid));
  show("getegid", sys(NR_getegid));
  show_oct("umask at the start", (u64)sys(NR_umask, 0777));
  show_oct("umask returns the last one", (u64)sys(NR_umask, 07777022));
  show_oct("umask keeps the permission bits", (u64)sys(NR_umask, 022));
}

static void cwd(const char *what) {
  char buf[64];
  long n = sys(NR_getcwd, buf, 64);
  label(what);
  if (n < 0) {
    result(n);
  } else {
    text(buf, (u64)n - 1);
    say(" returns ");
    num(n);
  }
  end();
}
static void directories(void) {
  char buf[64];
  cwd("getcwd at the start");
  show("chdir /dir", sys(NR_chdir, "/dir"));
  cwd("getcwd");
  show("getcwd into 4 bytes", sys(NR_getcwd, buf, 4));
  show("getcwd into 5 bytes", sys(NR_getcwd, buf, 5));
  show("getcwd into 0 bytes", sys(NR_getcwd, buf, 0));
  show("getcwd into a bad address", sys(NR_getcwd, 8, 64));
  long fd = show("open a relative path", sys(NR_openat, AT_FDCWD, "a.txt", 0, 0));
  sys(NR_close, fd);
  fd = show("open ../file.txt", sys(NR_openat, AT_FDCWD, "../file.txt", 0, 0));
  sys(NR_close, fd);
  show("chdir sub", sys(NR_chdir, "sub"));
  cwd("getcwd");
  show("chdir ../..", sys(NR_chdir, "../.."));
  cwd("getcwd");
  show("chdir ..", sys(NR_chdir, ".."));
  cwd("getcwd above the root");
  show("chdir missing", sys(NR_chdir, "/missing"));
  show("chdir a file", sys(NR_chdir, "/file.txt"));
  show("chdir an empty path", sys(NR_chdir, ""));
  show("chdir a bad address", sys(NR_chdir, 8));
  show("chdir through a link", sys(NR_chdir, "/dirlink/sub"));
  cwd("getcwd names the directory, not the link");
  sys(NR_chdir, "/");
  long dfd = sys(NR_openat, AT_FDCWD, "/dirlink/sub", O_DIRECTORY, 0);
  show("fchdir", sys(NR_fchdir, dfd));
  cwd("getcwd after fchdir");
  sys(NR_chdir, "/");
  long pfd = sys(NR_openat, AT_FDCWD, "/dir", 010000000 | O_DIRECTORY, 0);
  show("fchdir of an O_PATH descriptor", sys(NR_fchdir, pfd));
  cwd("getcwd after it");
  long ffd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("fchdir of a file", sys(NR_fchdir, ffd));
  sys(NR_close, dfd);
  show("fchdir of a closed descriptor", sys(NR_fchdir, dfd));
  sys(NR_close, pfd);
  sys(NR_close, ffd);
  sys(NR_chdir, "/");
  show("chdir //dir/./sub/", sys(NR_chdir, "//dir/./sub/"));
  cwd("getcwd is normalized");
  cwd("getcwd after the failures");
}

// FUTEX_CLOCK_REALTIME is for the waits that take an absolute time. The word never equals the expected value, so no call below blocks.
static void futex_clock(void) {
  enum { WAIT = 0, WAKE = 1, WAIT_BITSET = 9, PRIVATE = 128, REALTIME = 256 };
  static u32 word = 1;
  struct timespec t = { 0, 0 };
  show("futex WAIT mismatch", sys(NR_futex, &word, WAIT | PRIVATE, 0, &t));
  show("futex WAIT with CLOCK_REALTIME", sys(NR_futex, &word, WAIT | PRIVATE | REALTIME, 0, &t));
  show("futex WAIT shared with CLOCK_REALTIME", sys(NR_futex, &word, WAIT | REALTIME, 0, &t));
  show("futex WAKE with CLOCK_REALTIME", sys(NR_futex, &word, WAKE | PRIVATE | REALTIME, 1));
  show("futex WAIT_BITSET with CLOCK_REALTIME", sys(NR_futex, &word, WAIT_BITSET | PRIVATE | REALTIME, 0, &t, 0, 0xffffffff));
}

// The capability bounding set, which libcap probes with PR_CAPBSET_READ until the kernel refuses a number.
static void capabilities(void) {
  enum { PR_CAPBSET_READ = 23 };
  show("PR_CAPBSET_READ 0", sys(NR_prctl, PR_CAPBSET_READ, 0));
  show("PR_CAPBSET_READ 21", sys(NR_prctl, PR_CAPBSET_READ, 21));
  show("PR_CAPBSET_READ 40", sys(NR_prctl, PR_CAPBSET_READ, 40));
  show("PR_CAPBSET_READ 41", sys(NR_prctl, PR_CAPBSET_READ, 41));
  show("PR_CAPBSET_READ 63", sys(NR_prctl, PR_CAPBSET_READ, 63));
  show("PR_CAPBSET_READ 64", sys(NR_prctl, PR_CAPBSET_READ, 64));
  show("PR_CAPBSET_READ -1", sys(NR_prctl, PR_CAPBSET_READ, -1));
}

// A socket of the local family that nothing listens at, which is what the C library's name-service cache client makes before it falls back to files.
struct sockaddr_un {
  u16 family;
  char path[108];
};
static long connect_to(long fd, const char *path, u64 length) {
  struct sockaddr_un a = { 1, { 0 } };
  for (u64 i = 0; path[i] && i < 107; i++) a.path[i] = path[i];
  return sys(NR_connect, fd, &a, length);
}
static void sockets(void) {
  enum { AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, NONBLOCK = 04000, CLOEXEC = 02000000, ALL = SOCK_STREAM | NONBLOCK | CLOEXEC };
  struct stat s;
  struct sockaddr_un abstract = { 1, { 0, 'x' } }, other = { AF_INET, { 0 } };
  long fd = sys(NR_socket, AF_UNIX, ALL, 0);
  yes("socket", fd >= 0);
  show("F_GETFD", sys(NR_fcntl, fd, F_GETFD));
  show_oct("F_GETFL", (u64)sys(NR_fcntl, fd, F_GETFL));
  sys(NR_fstat, fd, &s);
  show_oct("the mode of a socket", s.mode);
  char b[4];
  show("read of an unconnected socket", sys(NR_read, fd, b, 4));
  show("seek", sys(NR_lseek, fd, 0, 0));
  show("sendfile from a socket", sys(NR_sendfile, 1, fd, 0, 1));
  long regular = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("sendfile to a socket", sys(NR_sendfile, fd, regular, 0, 1));
  sys(NR_close, regular);
  show("mmap of a socket", sys(NR_mmap, 0, 4096, 1, 2, fd, 0));
  show("connect to a path that does not exist", connect_to(fd, "/var/run/nscd/socket", 2 + 21));
  show("connect to a file", connect_to(fd, "/file.txt", 2 + 10));
  show("connect to a directory", connect_to(fd, "/dir", 2 + 5));
  show("connect below a file", connect_to(fd, "/file.txt/x", 2 + 12));
  show("connect to an abstract name", sys(NR_connect, fd, &abstract, 4));
  show("connect with a length of 1", connect_to(fd, "/dir", 1));
  show("connect with a length of 0", connect_to(fd, "/dir", 0));
  show("connect to another family", sys(NR_connect, fd, &other, 16));
  show("connect to a bad address", sys(NR_connect, fd, 8, 16));
  show("connect of a descriptor that is no socket", connect_to(1, "/dir", 2 + 5));
  show("connect of a closed descriptor", connect_to(99, "/dir", 2 + 5));
  long copy = sys(NR_dup, fd);
  yes("dup", copy >= 0);
  sys(NR_close, copy);
  show("close", sys(NR_close, fd));
  show("socket of an unknown family", sys(NR_socket, 999, SOCK_STREAM, 0));
  show("socket of an unknown type", sys(NR_socket, AF_UNIX, 99, 0));
  show("socket with a protocol it does not have", sys(NR_socket, AF_UNIX, SOCK_STREAM, 7));
  fd = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  show_oct("F_GETFL without flags", (u64)sys(NR_fcntl, fd, F_GETFL));
  show("F_GETFD without flags", sys(NR_fcntl, fd, F_GETFD));
  sigaction(SIGPIPE, (void *)1, 0, 0);
  show("write to an unconnected socket", sys(NR_write, fd, "x", 1));
  sys(NR_close, fd);
}

// Resource usage and limits. The values vary between machines and runs, so the program prints only what every kernel agrees on.
static void usage(void) {
  u64 ru[18], tms[4], lim[2], other[2];
  show("getrusage of the process", sys(NR_getrusage, 0, ru));
  yes("the time of the process is not negative", (long)ru[0] >= 0 && (long)ru[1] >= 0 && ru[1] < 1000000);
  show("getrusage of the children", sys(NR_getrusage, -1, ru));
  show("getrusage of the thread", sys(NR_getrusage, 1, ru));
  show("getrusage of both", sys(NR_getrusage, -2, ru));
  show("getrusage of an unknown who", sys(NR_getrusage, 7, ru));
  show("getrusage into a bad address", sys(NR_getrusage, 0, 8));
  show("getrusage of an unknown who into a bad address", sys(NR_getrusage, 7, 8));
  long t0 = sys(NR_times, tms);
  long t1 = sys(NR_times, 0);
  yes("times counts ticks that do not go back", t1 >= t0);
  yes("times gives no time to the children yet", tms[2] == 0 && tms[3] == 0);
  show("times into a bad address", sys(NR_times, 8));
  show("getrlimit of the stack", sys(NR_getrlimit, 3, lim));
  yes("the soft limit is not above the hard one", lim[0] <= lim[1]);
  show("prlimit64 of the same", sys(NR_prlimit64, 0, 3, 0, other));
  yes("getrlimit and prlimit64 agree", lim[0] == other[0] && lim[1] == other[1]);
  show("getrlimit of a resource past the last", sys(NR_getrlimit, 16, lim));
  show("getrlimit into a bad address", sys(NR_getrlimit, 3, 8));
}

static void descriptors(void) {
  show("sync", sys(NR_sync));
  show("syncfs of standard output", sys(NR_syncfs, 1));
  show("syncfs of a closed descriptor", sys(NR_syncfs, 99));
  long a = sys(NR_dup, 1), b = sys(NR_dup, 1), c = sys(NR_dup, 1);
  yes("three descriptors in a row", b == a + 1 && c == b + 1);
  show("close_range of the last first", sys(NR_close_range, c, a, 0));
  show("close_range with an unknown flag", sys(NR_close_range, a, c, 1));
  show("close_range takes 32 bits of the flags", sys(NR_close_range, 200, 300, 4ull << 32));
  show("close_range CLOEXEC", sys(NR_close_range, a, b, 4));
  show("F_GETFD of one of them", sys(NR_fcntl, a, F_GETFD));
  show("F_GETFD of the one past the range", sys(NR_fcntl, c, F_GETFD));
  show("close_range", sys(NR_close_range, a, b, 0));
  show("F_GETFD of a closed one", sys(NR_fcntl, a, F_GETFD));
  show("F_GETFD of the other closed one", sys(NR_fcntl, b, F_GETFD));
  show("F_GETFD of the one kept", sys(NR_fcntl, c, F_GETFD));
  show("close_range of descriptors that are not open", sys(NR_close_range, 200, 300, 0));
  show("close_range to the end", sys(NR_close_range, c, 0xffffffffull, 0));
  show("F_GETFD of the one it closed", sys(NR_fcntl, c, F_GETFD));
}

int main(int argc, char **argv, char **envp) {
  sockets();
  capabilities();
  clocks();
  random();
  identity();
  directories();
  futex_clock();
  usage();
  descriptors();
  return 0;
}

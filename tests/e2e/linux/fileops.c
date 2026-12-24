// What file calls answer for the flags, commands and requests that have no effect here or that the file system does not take.
#include "sys.h"

enum { NR_lsetxattr = 6, NR_fsetxattr = 7, NR_mknodat = 33, NR_symlinkat = 36, NR_fchmod = 52, NR_fchmodat = 53 };

static void xattrs(long fd) {
  show("setxattr of a missing file", sys(NR_setxattr, "/work/none", "user.a", "b", 1, 0));
  show("fsetxattr of a bad descriptor", sys(NR_fsetxattr, 99, "user.a", "b", 1, 0));
}

static void commands(long fd) {
  static int pair[2];
  sys(NR_pipe2, pair, 0);
  show("F_GETPIPE_SZ", sys(NR_fcntl, pair[0], 1032));
  show("F_GETPIPE_SZ", sys(NR_fcntl, pair[1], 1032));
  show("F_GETPIPE_SZ of a file", sys(NR_fcntl, fd, 1032));
  show("F_SETOWN", sys(NR_fcntl, fd, 8, sys(NR_getpid)));
  show("F_GETOWN is the caller", sys(NR_fcntl, fd, 9) == sys(NR_getpid));
  show("F_SETSIG 10", sys(NR_fcntl, fd, 10, 10));
  show("F_GETSIG", sys(NR_fcntl, fd, 11));
  show("F_SETSIG 100", sys(NR_fcntl, fd, 10, 100));
  static int owner[2];
  show("F_GETOWN_EX", sys(NR_fcntl, fd, 16, owner));
  show("F_GETOWN_EX tells a process", owner[0] == 1 && owner[1] == sys(NR_getpid));
  sys(154, 0, 0);   // setpgid: a group of its own, numbered as the process
  owner[0] = 2;
  owner[1] = sys(NR_getpid);
  show("F_SETOWN_EX of a process group", sys(NR_fcntl, fd, 15, owner));
  show("F_GETOWN tells the group negated", sys(NR_fcntl, fd, 9) == -sys(NR_getpid));
  owner[0] = 3;
  show("F_SETOWN_EX of an unknown type", sys(NR_fcntl, fd, 15, owner));
  show("F_SETOWN_EX from a bad address", sys(NR_fcntl, fd, 15, 8));
  show("F_SETFL O_ASYNC on a file", sys(NR_fcntl, fd, F_SETFL, 020000));
  show_oct("O_ASYNC is not among its status flags", (u64)sys(NR_fcntl, fd, F_GETFL) & 020000);
  show("an unknown command", sys(NR_fcntl, fd, 5000));
}

static void requests(long fd) {
  static u64 buf[16];
  static int on = 1, off = 0;
  show("an unknown request", sys(NR_ioctl, fd, 0x6699, buf));
  show("FIOASYNC on a file", sys(NR_ioctl, fd, 0x5452, &on));
  static int pair[2];
  sys(199, 1, 1, 0, pair);   // socketpair
  show("FIOASYNC off on a socket", sys(NR_ioctl, pair[0], 0x5452, &off));
  static int n;
  long ep = sys(NR_epoll_create1, 0);
  show("FIONREAD of an epoll descriptor", sys(NR_ioctl, ep, 0x541b, &n));
}

static void opens(void) {
  show("O_SYNC", sys(NR_openat, AT_FDCWD, "/work/f", O_WRONLY | 04010000) >= 0);
  show("O_DSYNC", sys(NR_openat, AT_FDCWD, "/work/f", O_WRONLY | 010000) >= 0);
  sys(NR_symlinkat, "f", AT_FDCWD, "/work/l");
  long fd = sys(NR_openat, AT_FDCWD, "/work/l", 010000000 | O_NOFOLLOW);
  show("O_PATH and O_NOFOLLOW of a link", fd >= 0);
  static struct stat st;
  show("fstat of it", sys(NR_fstat, fd, &st));
  show_oct("its type", st.mode & 0170000);
  show("its size", st.size);
  static char buf[64];
  show("read of it", sys(NR_read, fd, buf, 1));
  show("fchmod of it", sys(NR_fchmod, fd, 0600));
  show_text("readlinkat of it", buf, sys(NR_readlinkat, fd, "", buf, 64));
}

static void nodes(void) {
  show("mknodat of a file", sys(NR_mknodat, AT_FDCWD, "/work/n", 0100644, 0));
  show("mknodat of a FIFO that exists", sys(NR_mknodat, AT_FDCWD, "/work/f", 010644, 0));
}

static void sends(void) {
  long from = sys(NR_openat, AT_FDCWD, "/work/from", O_CREAT | O_RDWR, 0644), to = sys(NR_openat, AT_FDCWD, "/work/to", O_CREAT | O_RDWR, 0644);
  sys(NR_write, from, "0123456789", 10);
  static long off = 2;
  show("sendfile with an offset", sys(NR_sendfile, to, from, &off, 4));
  show("the offset moved", off);
  show("the position of the source did not", sys(NR_lseek, from, 0, 1));
  show("sendfile past the end", sys(NR_sendfile, to, from, &off, 100));
  show("the offset", off);
  off = -1;
  show("sendfile with a negative offset", sys(NR_sendfile, to, from, &off, 1));
  show("sendfile with a bad offset pointer", sys(NR_sendfile, to, from, 8, 1));
  static char buf[64];
  sys(NR_lseek, to, 0, 0);
  show_text("what arrived", buf, sys(NR_read, to, buf, 64));
}

int main(int argc, char **argv, char **envp) {
  long fd = sys(NR_openat, AT_FDCWD, "/work/f", O_CREAT | O_RDWR, 0644);
  xattrs(fd);
  commands(fd);
  requests(fd);
  opens();
  nodes();
  sends();
  return 0;
}

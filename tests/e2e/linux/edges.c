// The answers of calls at their edges: the flags a C library sign-extends into sigaction, a reset that waits on a socket whose reading is shut
// down, a receive of no bytes, a shutdown of a local listener, and the errno of file calls that are wrong in two ways at once.
#include "sys.h"

enum { MSG_DONTWAIT = 0x40, SHUT_RD = 0, AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, SOCK_NONBLOCK = 04000, FIONREAD = 0x541b,
  NR_symlinkat = 36, NR_linkat = 37, NR_truncate_ = 45, NR_bind = 200, NR_listen = 201, NR_accept = 202 };

struct address { u16 family; char path[14]; };
struct inet { u16 family, port; u8 ip[4]; u8 zero[8]; };

static void handler(int sig) { show("the handler runs for signal", sig); }

static void flags_of_a_handler(const char *what, u64 flags) {
  static struct ksigaction old;
  show(what, sigaction(SIGUSR1, (void *)handler, flags, 0));
  sys(NR_rt_sigaction, SIGUSR1, 0, &old, 8);
  show_hex("flags read back", old.flags);
  show("kill", sys(NR_kill, sys(NR_getpid), SIGUSR1));
  sys(NR_rt_sigaction, SIGUSR1, 0, &old, 8);
  yes("the handler is still set", old.handler == (void *)handler);
}

static void receive(const char *what, long fd, long n, long flags) {
  static char b[8];
  show(what, sys(NR_recvfrom, fd, b, n, flags, 0, 0));
}

static void reset_then_shutdown(long fd) {
  show("shutdown SHUT_RD with a reset waiting", sys(NR_shutdown, fd, SHUT_RD));
  receive("recv", fd, 7, 0);
  receive("recv again", fd, 7, 0);
}

static void resets(void) {
  static int pair[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, pair);
  sys(NR_write, pair[0], "abc", 3);
  sys(NR_close, pair[1]);
  reset_then_shutdown(pair[0]);

  static struct inet ia = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  static u32 size = sizeof ia;
  long ls = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_bind, ls, &ia, sizeof ia);
  sys(NR_listen, ls, 4);
  sys(NR_getsockname, ls, &ia, &size);
  long c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  show("connect", sys(NR_connect, c, &ia, sizeof ia));
  show("FIONREAD of a listener", sys(NR_ioctl, ls, FIONREAD, &size));
  long a = sys(NR_accept, ls, 0, 0);
  sys(NR_write, c, "abc", 3);
  sys(NR_close, a);
  reset_then_shutdown(c);
  show("FIONREAD of an epoll instance", sys(NR_ioctl, sys(NR_epoll_create1, 0), FIONREAD, &size));
}

static void no_bytes(void) {
  static int pair[2], status;
  static char b[8];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0, pair);
  receive("recv of no bytes from an empty socket", pair[0], 0, 0);
  show("read of no bytes from it", sys(NR_read, pair[0], b, 0));
  sys(NR_write, pair[1], "a", 1);
  receive("recv of no bytes with a byte there", pair[0], 0, 0);

  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, pair);
  receive("recv of no bytes that does not wait", pair[0], 0, MSG_DONTWAIT);
  long pid = fork();
  if (pid == 0) {
    sleep_ms(10);
    sys(NR_write, pair[1], "b", 1);
    quit(0);
  }
  receive("recv of no bytes that waits", pair[0], 0, 0);
  receive("the byte it waited for", pair[0], 1, MSG_DONTWAIT);
  sys(NR_wait4, pid, &status, 0, 0);
}

static int ready(long fd) {
  struct { int fd; short events, revents; } p = { fd, 0x2005, 0 };          // POLLIN | POLLOUT | POLLRDHUP
  static const u64 none[2];
  sys(NR_ppoll, &p, 1, none, 0, 8);
  return p.revents;
}

// A listener of the local family goes on listening after a shutdown, with the connections that wait; a shut reading side takes no more of them.
static void local_listener(const char *name, long how) {
  static struct address a = { AF_UNIX, "" };
  static int size = 4;
  a.path[1] = name[0];
  show(name, how);
  long ls = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  sys(NR_bind, ls, &a, sizeof a);
  sys(NR_listen, ls, 4);
  sys(NR_connect, sys(NR_socket, AF_UNIX, SOCK_STREAM, 0), &a, sizeof a);
  show("shutdown", sys(NR_shutdown, ls, how));
  show_hex("poll with one waiting", ready(ls));
  show("connect", sys(NR_connect, sys(NR_socket, AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0), &a, sizeof a));
  yes("the waiting one is accepted", sys(NR_accept, ls, 0, 0) >= 0);
  if (how != 1) {
    yes("then SO_ACCEPTCONN", ({ static int on; sys(NR_getsockopt, ls, 1, 30, &on, &size); on; }) == 1);
    show("accept of an empty queue", sys(NR_accept, ls, 0, 0));
    show_hex("poll of an empty queue", ready(ls));
  }
}

static void names(void) {
  sys(NR_chdir, "/work");
  long f = sys(NR_openat, AT_FDCWD, "a", O_CREAT | O_RDWR, 0644);
  sys(NR_write, f, "0123456789abcdefghij", 20);
  long g = sys(NR_openat, AT_FDCWD, "b", O_CREAT | O_RDWR, 0644);
  sys(NR_mkdirat, AT_FDCWD, "d", 0755);
  long d = sys(NR_openat, AT_FDCWD, "d", O_DIRECTORY, 0);
  show("renameat2 NOREPLACE of a missing name onto a file", sys(NR_renameat2, AT_FDCWD, "nosuch", AT_FDCWD, "a", 1));
  show("renameat2 NOREPLACE of a missing name onto a directory", sys(NR_renameat2, AT_FDCWD, "nosuch", AT_FDCWD, "d", 1));
  long h = sys(NR_dup, f);
  show("copy_file_range within one file at its end", sys(NR_copy_file_range, f, 0, h, 0, 8, 0));
  static long off;
  off = 30;
  show("copy_file_range within one file past its end", sys(NR_copy_file_range, f, &off, f, 0, 8, 0));
  sys(NR_lseek, f, 4, 0);
  show("copy_file_range that overlaps itself", sys(NR_copy_file_range, f, 0, h, 0, 8, 0));
  show("copy_file_range from a directory", sys(NR_copy_file_range, d, 0, g, 0, 8, 0));
  show("copy_file_range to a directory", sys(NR_copy_file_range, g, 0, d, 0, 8, 0));
  show("sendfile from a directory", sys(NR_sendfile, g, d, 0, 8));
  show("sendfile to a directory", sys(NR_sendfile, d, g, 0, 8));
  sys(NR_symlinkat, "nowhere", AT_FDCWD, "l");
  sys(NR_close, sys(NR_openat, AT_FDCWD, "f", O_CREAT, 0644));
  show("symlink onto a link with a slash", sys(NR_symlinkat, "t", AT_FDCWD, "l/"));
  show("symlink onto a directory with a slash", sys(NR_symlinkat, "t", AT_FDCWD, "d/"));
  show("symlink onto a file with a slash", sys(NR_symlinkat, "t", AT_FDCWD, "f/"));
  show("symlink onto a new name with a slash", sys(NR_symlinkat, "t", AT_FDCWD, "new/"));
  show("mkdir of a link with a slash", sys(NR_mkdirat, AT_FDCWD, "l/", 0755));
  show("link onto a link with a slash", sys(NR_linkat, AT_FDCWD, "f", AT_FDCWD, "l/", 0));
  show("link onto a file with a slash", sys(NR_linkat, AT_FDCWD, "f", AT_FDCWD, "a/", 0));
  show("link onto a new name with a slash", sys(NR_linkat, AT_FDCWD, "f", AT_FDCWD, "new/", 0));
  sys(NR_symlinkat, "loop", AT_FDCWD, "loop");
  show("link of a missing file through a loop", sys(NR_linkat, AT_FDCWD, "nosuch", AT_FDCWD, "loop/x", 0));
  show("rename of a missing file through a loop", sys(NR_renameat, AT_FDCWD, "nosuch", AT_FDCWD, "loop/x"));
  show("link from a loop", sys(NR_linkat, AT_FDCWD, "loop/x", AT_FDCWD, "nosuch/y", 0));
}

int main(int argc, char **argv, char **envp) {
  flags_of_a_handler("SA_RESETHAND", 0x80000000ul);
  flags_of_a_handler("SA_RESETHAND sign-extended", 0xffffffff80000000ul);
  flags_of_a_handler("flags no kernel knows", 0x00200400ul);
  resets();
  no_bytes();
  local_listener("r", SHUT_RD);
  local_listener("w", 1);
  local_listener("b", 2);
  names();
  return 0;
}

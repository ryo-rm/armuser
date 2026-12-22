// A signal to a process group, a request of a device to a file or a pipe, and a socket option the layer keeps, as the kernel answers them.
#include "sys.h"

enum { NOGROUP = 99999, MTIOCGET = 0x801c6d02, SOL_SOCKET = 1, SO_BROADCAST = 6, AF_INET = 2, SOCK_DGRAM = 2 };

static long member(long group, int fds[2]) {
  long pid = fork();
  if (pid == 0) {
    char c;
    sys(NR_read, fds[0], &c, 1);
    quit(0);
  }
  sys(NR_setpgid, pid, group ? group : pid);
  return pid;
}

static void groups(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  long first = member(0, fds);
  long second = member(first, fds);
  show("kill of the group with signal 0", sys(NR_kill, -first, 0));
  show("kill of a group nobody holds", sys(NR_kill, -NOGROUP, SIGTERM));
  show("kill of the group of the caller with signal 0", sys(NR_kill, 0, 0));
  show("kill of a group with a signal above 64", sys(NR_kill, -first, 65));
  show("kill of the group with SIGTERM", sys(NR_kill, -first, SIGTERM));
  long status = 0;
  yes("the first member ends", sys(NR_wait4, first, &status, 0, 0) == first);
  show_hex("the status of the first", status);
  yes("the second member ends", sys(NR_wait4, second, &status, 0, 0) == second);
  show_hex("the status of the second", status);
  show("kill of the group after both ended", sys(NR_kill, -first, 0));
}

static void requests(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  char buf[64];
  show("a tape request of a pipe", sys(NR_ioctl, fds[0], MTIOCGET, buf));
  int fd = (int)sys(NR_openat, -100, "groups.tmp", O_RDWR | O_CREAT, 0600);
  show("a tape request of a file", sys(NR_ioctl, fd, MTIOCGET, buf));
  sys(NR_unlinkat, -100, "groups.tmp", 0);
}

static void options(void) {
  int s = (int)sys(NR_socket, AF_INET, SOCK_DGRAM, 0);
  int on = 1, got = 0;
  u32 n = 4;
  show("SO_BROADCAST set", sys(NR_setsockopt, s, SOL_SOCKET, SO_BROADCAST, &on, 4));
  show("SO_BROADCAST get", sys(NR_getsockopt, s, SOL_SOCKET, SO_BROADCAST, &got, &n));
  show("the value", got);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  groups();
  requests();
  options();
  return 0;
}

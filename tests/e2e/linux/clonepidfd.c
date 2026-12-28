// CLONE_PIDFD: clone and clone3 give the parent a descriptor of the child, which waitid and pidfd_send_signal take, and the flags and addresses they
// refuse with it.
#include "sys.h"

enum { NR_poll_ = 73, NR_pidfd_send_signal = 424, P_PIDFD = 3, CLONE_VM = 0x100, CLONE_VFORK = 0x4000, CLONE_PIDFD = 0x1000, CLONE_PARENT_SETTID = 0x100000, CLONE_DETACHED = 0x400000 };

struct clone_args {
  u64 flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls, set_tid, set_tid_size, cgroup;
};

static void collect(int fd) {
  static int info[32];
  show("waitid of the pidfd", sys(NR_waitid, P_PIDFD, fd, info, WEXITED, 0));
  show("si_code", info[2]);
  show("si_status", info[6]);
  sys(NR_close, fd);
}

static void forked(void) {
  int fd = -1;
  long pid = sys(NR_clone, CLONE_PIDFD | SIGCHLD, 0, &fd, 0, 0);
  if (pid == 0) {
    show("the child has no such descriptor", sys(NR_fcntl, 3, F_GETFD, 0));
    quit(7);
  }
  yes("a fork", pid > 0);
  show("its pidfd", fd);
  show("close-on-exec", sys(NR_fcntl, fd, F_GETFD, 0));
  collect(fd);
}

static void signalled(void) {
  int fd = -1;
  long pid = sys(NR_clone, CLONE_PIDFD | SIGCHLD, 0, &fd, 0, 0);
  if (pid == 0) {
    for (;;) sleep_ms(1000);
  }
  show("signal by the pidfd", sys(NR_pidfd_send_signal, fd, SIGTERM, 0, 0));
  collect(fd);
}

// A child of vfork runs on the memory of its parent, so it leaves by the call alone.
long vfork_exit(u64 flags, int *pidfd);
__asm__(".text\n.global vfork_exit\nvfork_exit:\n  mov x2, x1\n  mov x1, #0\n  mov x3, #0\n  mov x4, #0\n  mov x8, #220\n  svc #0\n"
        "  cbnz x0, 1f\n  mov x0, #5\n  mov x8, #93\n  svc #0\n1:\n  ret\n");
static void borrowed(void) {
  int fd = -1;
  yes("a vfork", vfork_exit(CLONE_PIDFD | CLONE_VM | CLONE_VFORK | SIGCHLD, &fd) > 0);
  collect(fd);
}

static void three(void) {
  int fd = -1;
  struct clone_args a = { CLONE_PIDFD, (u64)&fd, 0, 0, SIGCHLD, 0, 0, 0, 0, 0, 0 };
  long pid = sys(NR_clone3, &a, 64);
  if (pid == 0) quit(9);
  yes("clone3", pid > 0);
  collect(fd);
}

// A child made with no exit signal is a clone child: its parent gets no SIGCHLD, and only a wait with __WCLONE or __WALL takes it. execve makes it a
// child like any other.
static volatile int told;
static void on_child(int sig) {
  (void)sig;
  told++;
}
static void silent(char **envp) {
  int fd = -1, status = 0;
  static int info[32];
  sigaction(SIGCHLD, on_child, SA_RESTART, 0);
  yes("a vfork without an exit signal", vfork_exit(CLONE_PIDFD | CLONE_VM | CLONE_VFORK, &fd) > 0);
  show("waitid without __WCLONE", sys(NR_waitid, P_PIDFD, fd, info, WEXITED, 0));
  show("wait4 without it", sys(NR_wait4, -1, &status, 0, 0));
  show("waitid with __WCLONE", sys(NR_waitid, P_PIDFD, fd, info, WEXITED | 0x80000000u, 0));
  show("si_status", info[6]);
  show("SIGCHLD taken", told);
  sys(NR_close, fd);
  // The read end of the pipe sees the end of the file once execve has closed the other.
  int gate[2];
  char c;
  sys(NR_pipe2, gate, 02000000 /* O_CLOEXEC */);
  long pid = sys(NR_clone, 0, 0, 0, 0, 0);
  if (pid == 0) {
    char *args[] = { "/bin/clonepidfd", "leave", 0 };
    sys(NR_execve, args[0], args, envp);
    quit(1);
  }
  sys(NR_close, gate[1]);
  sys(NR_read, gate[0], &c, 1);
  sys(NR_close, gate[0]);
  show("wait4 of a child that execed", sys(NR_wait4, pid, &status, 0, 0) == pid);
  show("its status", status >> 8);
  show("SIGCHLD taken", told);
}

static void refused_(void) {
  int fd = -1, status = 0;
  show("with CLONE_PARENT_SETTID in one word", sys(NR_clone, CLONE_PIDFD | CLONE_PARENT_SETTID | SIGCHLD, 0, &fd, 0, 0));
  show("with CLONE_DETACHED", sys(NR_clone, CLONE_PIDFD | CLONE_DETACHED | SIGCHLD, 0, &fd, 0, 0));
  show("into a bad address", sys(NR_clone, CLONE_PIDFD | SIGCHLD, 0, 8, 0, 0));
  show("no child was made", sys(NR_wait4, -1, &status, 0, 0));
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1) return 3;
  (void)argv;
  forked();
  signalled();
  borrowed();
  three();
  refused_();
  silent(envp);
  return 0;
}

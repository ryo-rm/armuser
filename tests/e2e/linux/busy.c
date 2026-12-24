// ETXTBSY: a file that is open for writing cannot be executed, and a program that runs cannot be written. The program is a copy of this one.
#include "sys.h"

enum { NR_truncate_ = 45 };

static void running(const char *path) {
  show("open a running program to write", sys(NR_openat, AT_FDCWD, path, O_WRONLY, 0));
  show("open it to read and write", sys(NR_openat, AT_FDCWD, path, O_RDWR, 0));
  show("open it to truncate", sys(NR_openat, AT_FDCWD, path, O_TRUNC, 0));
  show("truncate it", sys(NR_truncate_, path, 0));
  yes("open it to read", sys(NR_openat, AT_FDCWD, path, 0, 0) >= 0);
  long pid = fork();
  if (pid == 0) {
    show("open it to write in a forked child", sys(NR_openat, AT_FDCWD, path, O_WRONLY, 0));
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
}

static void run(const char *path, char **envp) {
  static int status;
  char *args[] = { (char *)path, "running", 0 };
  long pid = fork();
  if (pid == 0) {
    show("execve", sys(NR_execve, path, args, envp));
    quit(1);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("status", status);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    running(argv[0]);
    return 0;
  }
  static char buf[65536];
  long from = sys(NR_openat, AT_FDCWD, "/bin/busy", 0, 0), to = sys(NR_openat, AT_FDCWD, "/work/copy", O_CREAT | O_WRONLY, 0755);
  long n;
  while ((n = sys(NR_read, from, buf, sizeof buf)) > 0) sys(NR_write, to, buf, n);
  long also = sys(NR_dup, to);
  run("/work/copy", envp);
  sys(NR_close, to);
  run("/work/copy", envp);
  sys(NR_close, also);
  run("/work/copy", envp);
  yes("open it to write when it has ended", sys(NR_openat, AT_FDCWD, "/work/copy", O_WRONLY, 0) >= 0);
  return 0;
}

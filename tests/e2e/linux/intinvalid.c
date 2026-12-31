#include "sys.h"

enum { NR_fallocate = 47, NR_splice = 76, NR_tgkill = 131, NR_msgget = 186, NR_semget = 190, NR_shmget = 194 };

int main(int argc, char **argv, char **envp) {
  int fd = sys(NR_openat, AT_FDCWD, "/file.txt", O_RDWR);
  if (fd < 0) return 1;
  long high = 1L << 32;
  show("close", sys(NR_close, high | 0xffffffff));
  show("same descriptor", sys(NR_dup3, high | fd, fd, 0));
  show("dup3 flags", sys(NR_dup3, fd, fd + 1, high | 1));
  show("fcntl", sys(NR_fcntl, fd, high | 9999));
  show("lseek", sys(NR_lseek, fd, 0, high | 6));
  char buf[16];
  show("zero", sys(NR_readlinkat, AT_FDCWD, "/link", buf, high));
  show("negative", sys(NR_readlinkat, AT_FDCWD, "/link", buf, 0x80000000));
  show("minus one", sys(NR_readlinkat, AT_FDCWD, "/link", buf, -1));
  show("fallocate", sys(NR_fallocate, fd, high | 2, 0, 1));
  show("splice", sys(NR_splice, fd, 0, fd, 0, 1, high | 16));
  show("kill", sys(NR_kill, sys(NR_getpid), high | 65));
  show("tgkill", sys(NR_tgkill, sys(NR_getpid), sys(NR_gettid), high | 65));
  show("action", sys(NR_rt_sigaction, high | 65, 0, 0, 8));
  u64 mask = 0;
  show("mask", sys(NR_rt_sigprocmask, high | 3, &mask, 0, 8));
  show("msgget", sys(NR_msgget, high | 123, high));
  show("semget", sys(NR_semget, 0, high | 0xffffffff, 0600));
  show("shmget", sys(NR_shmget, 0, 0, high | 0600));
  show("madvise", sys(NR_madvise, 0, 0, high | 999));
  show("mprotect", sys(NR_mprotect, 0, 4096, high | 8));
  return 0;
}

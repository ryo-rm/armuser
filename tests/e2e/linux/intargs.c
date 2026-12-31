#include "sys.h"

enum {
  NR_fallocate = 47, NR_vmsplice = 75, NR_splice = 76, NR_signalfd4 = 74, NR_tgkill = 131, NR_msgget = 186, NR_msgctl = 187, NR_semget = 190,
  NR_semctl = 191, NR_semop = 193, NR_shmget = 194, NR_shmctl = 195
};

static long high(long n) { return 0x1234567800000000L | (u32)n; }

int main(int argc, char **argv, char **envp) {
  char buf[16];
  int fd = sys(NR_openat, high(AT_FDCWD), "file.txt", high(O_RDWR));
  if (fd < 0) return 1;
  int copy = fd + 1;
  yes("dup3", sys(NR_dup3, high(fd), high(copy), high(O_CLOEXEC)) == copy);
  show("fcntl", sys(NR_fcntl, high(copy), high(F_GETFD)));
  show("close", sys(NR_close, high(copy)));
  show("lseek", sys(NR_lseek, high(fd), 1, high(0)));
  show("readlinkat", sys(NR_readlinkat, high(AT_FDCWD), "link", buf, high(2)));
  show("fallocate", sys(NR_fallocate, high(fd), high(0), 0, 32));
  int p[2];
  if (sys(NR_pipe2, p, high(O_NONBLOCK))) return 2;
  show("splice", sys(NR_splice, high(fd), 0, high(p[1]), 0, 2, high(0)));
  show("read", sys(NR_read, high(p[0]), buf, 2));
  show("write", sys(NR_write, high(p[1]), buf, 2));
  long iov[] = {(long)buf, 1};
  show("readv", sys(NR_readv, high(fd), iov, high(1)));
  show("preadv", sys(NR_preadv, high(fd), iov, high(1), 0));
  show("preadv2", sys(NR_preadv2, high(fd), iov, high(1), 0, 0, high(0)));
  show("vmsplice", sys(NR_vmsplice, high(p[1]), iov, high(1), high(0)));
  show("copy flags", sys(NR_copy_file_range, high(fd), 0, high(fd), 0, 0, high(0)));
  show("kill", sys(NR_kill, high(sys(NR_getpid)), high(0)));
  show("tgkill", sys(NR_tgkill, high(sys(NR_getpid)), high(sys(NR_gettid)), high(0)));
  show("action", sys(NR_rt_sigaction, high(SIGUSR1), 0, 0, 8));
  u64 mask = 0;
  show("mask", sys(NR_rt_sigprocmask, high(2), &mask, 0, 8));
  long sigfd = sys(NR_signalfd4, high(-1), &mask, 8, high(O_CLOEXEC));
  yes("signalfd4", sigfd >= 0);
  if (sigfd >= 0) sys(NR_close, sigfd);
  long sem = sys(NR_semget, high(0), high(1), high(0600));
  yes("semget", sem >= 0);
  short op[3] = {0};
  show("semop", sys(NR_semop, high(sem), op, high(1)));
  show("semctl", sys(NR_semctl, high(sem), high(0), high(0)));
  long msg = sys(NR_msgget, high(0), high(0600));
  yes("msgget", msg >= 0);
  show("msgctl", sys(NR_msgctl, high(msg), high(0)));
  long shm = sys(NR_shmget, high(0), 4096, high(0600));
  yes("shmget", shm >= 0);
  show("shmctl", sys(NR_shmctl, high(shm), high(0)));
  long page = sys(NR_mmap, 0, 4096, high(1), high(2), high(fd), 0);
  yes("mmap", page >= 0);
  page = sys(NR_mmap, 0, 4096, 1, high(3), fd, 0);
  show("shared validate", page < 0 ? page : 0);
  page = sys(NR_mmap, 0, 4096, 3, 0x22, -1, 0);
  if (page < 0) return 3;
  show("madvise", sys(NR_madvise, page, 4096, high(0)));
  show("mprotect", sys(NR_mprotect, page, 4096, high(1)));
  show("mprotect bit 32", sys(NR_mprotect, page, 4096, (1L << 32) | 1));
  show("mremap flags", sys(NR_mremap, page, 4096, 4096, high(0)));
  return 0;
}

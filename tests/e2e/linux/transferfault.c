#include "sys.h"

enum { NR_splice = 76, NR_sync_file_range = 84 };

static void contents(int fd, int pipe) {
  char data[8] = {0};
  show("file size", sys(NR_lseek, fd, 0, 2));
  show("file read", sys(NR_pread64, fd, data, sizeof data, 0));
  show("file byte", data[0]);
  data[0] = 0;
  show("pipe read", sys(NR_read, pipe, data, sizeof data));
  show("pipe byte", data[0]);
}

int main(int argc, char **argv, char **envp) {
  show("bad sync flags", sys(NR_sync_file_range, -1, 0, 0, 8));
  show("bad sync offset", sys(NR_sync_file_range, -1, -1, 0, 0));
  show("bad sync end", sys(NR_sync_file_range, -1, 0, -1, 0));
  show("bad copy flags", sys(NR_copy_file_range, -1, 0, -1, 0, 1, 1));
  show("bad send count", sys(NR_sendfile, -1, -1, 0, -1));
  int fd = sys(NR_openat, AT_FDCWD, "/transfer", O_CREAT | O_RDWR, 0600);
  if (fd < 0) return 1;
  show("sync flags", sys(NR_sync_file_range, fd, 0, 0, 8));
  show("copy flags", sys(NR_copy_file_range, fd, 0, fd, 0, 1, 1));
  show("send count", sys(NR_sendfile, fd, fd, 0, -1));
  show("bad copy output", sys(NR_copy_file_range, fd, 0, -1, 0, 1, 1));
  show("bad send output", sys(NR_sendfile, -1, fd, 0, -1));
  show("bad send offset", sys(NR_sendfile, -1, -1, 1, -1));
  long negative = -1;
  show("negative send offset", sys(NR_sendfile, -1, -1, &negative, 1));
  show("valid send offset", sys(NR_sendfile, -1, -1, &(long){0}, -1));
  long page = sys(NR_mmap, 0, 4096, 1, 0x22, -1, 0);
  if (page < 0) return 2;
  const volatile long *offset = (void *)page;
  show("pipe2", sys(NR_pipe2, page, 0));
  int p[2];
  if (sys(NR_pipe2, p, O_NONBLOCK)) return 3;
  yes("no descriptors installed", p[0] == fd + 1 && p[1] == fd + 2);
  if (sys(NR_write, p[1], "abc", 3) != 3) return 4;
  show("to file", sys(NR_splice, p[0], 0, fd, page, 3, 0));
  show("output offset", *offset);
  show("file position", sys(NR_lseek, fd, 0, 1));
  contents(fd, p[0]);
  if (sys(NR_pwrite64, fd, "xyz", 3, 0) != 3) return 5;
  show("from file", sys(NR_splice, fd, page, p[1], 0, 3, 0));
  show("input offset", *offset);
  show("file position", sys(NR_lseek, fd, 0, 1));
  contents(fd, p[0]);
  return 0;
}

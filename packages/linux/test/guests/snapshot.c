// The guest of the snapshot tests: C against raw system calls, in programs that argv[1] chooses. It is built by packages/linux/test/snapshot_run.ts.
//   lines (the default): stores a byte in each page of a 2 MiB array and reads them all again before each line, so that more than 1 MiB is resident;
//     prints "start", reads /file.txt one line at a time through a descriptor it keeps open, and for each line prints "got LINE", forks a
//     child that counts to 20000 and writes the count to a pipe, prints the count the parent read, sleeps for 10 ms and prints "end".
//   store: prints "start", sleeps for 10 ms, stores a byte in each of 768 pages of a 3 MiB mapping, reads them back and prints the sum, then "end".
//   reread: prints "start", sleeps for 10 ms, stores 1 in a page, then twelve times stores to each of 768 pages of a new mapping, unmaps it and adds 1
//     to the first page's byte, and prints the byte.
//   turns: a child and its parent each write a letter after each of 8 rounds of a counting loop, of different lengths (rounds longer than the time slice of a
//     process, so that the letters of the two interleave).
//   write: opens /file.txt, announces it and waits long enough for a snapshot before writing two bytes.
//   gather: stores a letter in each of 8 pages that are not neighbours, prints "start", sleeps for 10 ms and writes the letters with one writev.
//   file-moved: reads a line of /file.txt, renames the file, announces it and reads the next line through the same descriptor.
//   dir-moved: lists one entry of /d, renames /d, announces it, lists the rest through the same descriptor and opens /d/a relative to it.
//   dir-removed: opens /d/empty, removes it, announces it, and then lists it, closes it and, given a second argument, asks fstat of it first.
#include "../../../../tests/e2e/linux/sys.h"

enum { PROT_RW = 3, MAP_PRIVATE_ANONYMOUS = 0x22, PAGES = 768, PAGE = 4096 };

static char ballast[2 << 20];

static void out(const char *s) { sys(NR_write, 1, s, len(s)); }

static void count(u64 n) {
  for (volatile u64 i = 0; i < n; i++) {}
}

static int lines(void) {
  for (u64 i = 0; i < sizeof ballast / PAGE; i++) ballast[i * PAGE] = 1;
  out("start\n");
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  for (;;) {
    char text_line[64];
    u64 n = 0;
    char c;
    while (sys(NR_read, fd, &c, 1) == 1 && c != '\n') text_line[n++] = c;
    if (n == 0) break;
    say("got ");
    bytes(text_line, n);
    end();
    volatile u64 touched = 0;
    for (u64 i = 0; i < sizeof ballast / PAGE; i++) touched += (u8)ballast[i * PAGE];
    int pipefd[2];
    sys(NR_pipe2, pipefd, 0);
    if (fork() == 0) {
      count(20000);
      num(20000);
      sys(NR_write, pipefd[1], line, line_n);
      quit(0);
    }
    sys(NR_close, pipefd[1]);
    char answer[16];
    long got = sys(NR_read, pipefd[0], answer, sizeof answer);
    sys(NR_close, pipefd[0]);
    line_n = 0;
    bytes(answer, (u64)got);
    end();
    sys(NR_wait4, -1, 0, 0, 0);
  }
  sleep_ms(10);
  out("end\n");
  return 0;
}

static int store(void) {
  out("start\n");
  sleep_ms(10);
  volatile char *p = (volatile char *)sys(NR_mmap, 0, PAGES * PAGE, PROT_RW, MAP_PRIVATE_ANONYMOUS, -1, 0);
  for (u64 i = 0; i < PAGES; i++) p[i * PAGE] = (char)(i % 100 + 1);
  u64 sum = 0;
  for (u64 i = 0; i < PAGES; i++) sum += (u8)p[i * PAGE];
  say("sum ");
  num((long)sum);
  end();
  out("end\n");
  return 0;
}

static int reread(void) {
  volatile char *old = (volatile char *)sys(NR_mmap, 0, PAGE, PROT_RW, MAP_PRIVATE_ANONYMOUS, -1, 0);
  out("start\n");
  sleep_ms(10);
  old[0] = 1;
  for (int round = 0; round < 12; round++) {
    volatile char *fresh = (volatile char *)sys(NR_mmap, 0, PAGES * PAGE, PROT_RW, MAP_PRIVATE_ANONYMOUS, -1, 0);
    for (u64 i = 0; i < PAGES; i++) fresh[i * PAGE] = 9;
    sys(NR_munmap, fresh, PAGES * PAGE);
    old[0] = (char)(old[0] + 1);
  }
  say("value ");
  num((u8)old[0]);
  end();
  return 0;
}

static int gather(void) {
  static struct { const void *base; u64 len; } parts[8];
  for (u64 i = 0; i < 8; i++) {
    ballast[2 * i * PAGE] = (char)('a' + i);
    parts[i].base = &ballast[2 * i * PAGE];
    parts[i].len = 1;
  }
  out("start\n");
  sleep_ms(10);
  sys(NR_writev, 1, parts, 8);
  return 0;
}

static int turns(void) {
  long child = fork();
  for (int round = 0; round < 8; round++) {
    count(child == 0 ? 400000 : 520000);
    sys(NR_write, 1, child == 0 ? "a" : "b", 1);
  }
  if (child == 0) quit(0);
  sys(NR_wait4, child, 0, 0, 0);
  return 0;
}

static void announce(const char *text) {
  out(text);
  count(20000);
}

static int file_moved(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  char text[4];
  sys(NR_read, fd, text, 4);
  show("rename", sys(NR_renameat, AT_FDCWD, "/file.txt", AT_FDCWD, "/moved.txt"));
  announce("announced\n");
  show_text("next", text, sys(NR_read, fd, text, 4));
  return 0;
}

// The entries of one getdents64 call, one line each, without "." and "..". The count of bytes the call returned.
static long list(long fd, u64 cap) {
  static char buf[1024];
  long n = sys(NR_getdents64, fd, buf, cap);
  for (long at = 0; at < n; at += *(u16 *)(buf + at + 16)) {
    if (!same(buf + at + 19, ".") && !same(buf + at + 19, "..")) show_text("entry", buf + at + 19, (long)len(buf + at + 19));
  }
  return n;
}

static int dir_moved(void) {
  long fd = sys(NR_openat, AT_FDCWD, "/d", O_DIRECTORY, 0);
  // Room for one record of a one-letter name at a time: ".", ".." and the first entry.
  for (int i = 0; i < 3; i++) list(fd, 24);
  show("rename", sys(NR_renameat, AT_FDCWD, "/d", AT_FDCWD, "/e"));
  announce("announced\n");
  while (list(fd, 1024) > 0) {}
  show("openat a", sys(NR_openat, fd, "a", 0, 0) >= 0);
  return 0;
}

static int dir_removed(int ask) {
  sys(NR_mkdirat, AT_FDCWD, "/d/empty", 0755);
  long fd = sys(NR_openat, AT_FDCWD, "/d/empty", O_DIRECTORY, 0);
  show("rmdir", sys(NR_unlinkat, AT_FDCWD, "/d/empty", AT_REMOVEDIR));
  announce("announced\n");
  struct stat s;
  if (ask) show("fstat", sys(NR_fstat, fd, &s));
  show("getdents64", list(fd, 1024));
  show("openat", sys(NR_openat, fd, "a", 0, 0));
  show("close", sys(NR_close, fd));
  return 0;
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc > 1 && same(argv[1], "store")) return store();
  if (argc > 1 && same(argv[1], "gather")) return gather();
  if (argc > 1 && same(argv[1], "reread")) return reread();
  if (argc > 1 && same(argv[1], "turns")) return turns();
  if (argc > 1 && same(argv[1], "write")) {
    long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 1, 0);
    if (fd < 0) return 1;
    out("opened\n");
    count(20000);
    return sys(NR_write, fd, "OK", 2) == 2 ? 0 : 1;
  }
  if (argc > 1 && same(argv[1], "file-moved")) return file_moved();
  if (argc > 1 && same(argv[1], "dir-moved")) return dir_moved();
  if (argc > 1 && same(argv[1], "dir-removed")) return dir_removed(argc > 2);
  return lines();
}

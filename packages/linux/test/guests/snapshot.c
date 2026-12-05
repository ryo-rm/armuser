// The guest of the snapshot tests: C against raw system calls, in programs that argv[1] chooses. It is built by packages/linux/test/snapshot_run.ts.
//   lines (the default): stores a byte in each page of a 2 MiB array and reads them all again before each line, so that more than 1 MiB is resident;
//     prints "start", reads /file.txt one line at a time through a descriptor it keeps open, and for each line prints "got LINE", forks a
//     child that counts to 20000 and writes the count to a pipe, prints the count the parent read, sleeps for 10 ms and prints "end".
//   store: prints "start", sleeps for 10 ms, stores a byte in each of 768 pages of a 3 MiB mapping, reads them back and prints the sum, then "end".
//   turns: a child and its parent each write a letter after each of 8 rounds of a counting loop, of different lengths (rounds longer than the time slice of a
//     process, so that the letters of the two interleave).
//   write: opens /file.txt, announces it and waits long enough for a snapshot before writing two bytes.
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

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc > 1 && same(argv[1], "store")) return store();
  if (argc > 1 && same(argv[1], "turns")) return turns();
  if (argc > 1 && same(argv[1], "write")) {
    long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 1, 0);
    if (fd < 0) return 1;
    out("opened\n");
    count(20000);
    return sys(NR_write, fd, "OK", 2) == 2 ? 0 : 1;
  }
  return lines();
}

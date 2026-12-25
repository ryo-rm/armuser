// Shared anonymous memory between a process and its children: what each sees of the other's stores, and what a page past the object does.
#include "sys.h"

enum { PAGE = 4096, MADV_DONTNEED = 4, MADV_FREE = 8, MADV_DONTFORK = 10, MADV_WIPEONFORK = 18, MADV_REMOVE = 9, MADV_POPULATE_READ = 22, MADV_POPULATE_WRITE = 23, MREMAP_MAYMOVE = 1, ANON = 0x21, SIGBUS = 7 };

struct siginfo {
  int signo, err, code, pad;
  u64 addr;
  char rest[104];
};

static int status;

static volatile char *map(long len) { return (volatile char *)sys(NR_mmap, 0, len, 3, ANON, -1, 0); }
static void reap(long pid) {
  sys(NR_wait4, pid, &status, 0, 0);
  show("child status", status);
}

// The address the handler of SIGBUS compares the fault with.
static u64 watched;
static void on_bus(int sig, struct siginfo *info, void *context) {
  (void)context;
  show("signal", sig);
  show("si_code", info->code);
  show("si_addr past the first byte of the page", (long)(info->addr - watched));
  quit(3);
}
// A child that reads the byte at p, and what the kernel does to it.
static void touch(const char *what, volatile char *p) {
  say(what);
  end();
  long pid = fork();
  if (pid == 0) {
    sigaction(SIGBUS, (void *)on_bus, SA_SIGINFO, 0);
    watched = (u64)p & ~(u64)(PAGE - 1);
    show("read", *p);
    quit(0);
  }
  reap(pid);
}

static void stores_both_ways(void) {
  volatile char *m = map(4 * PAGE);
  m[0] = 'a';
  long pid = fork();
  if (pid == 0) {
    show("the child reads what the parent stored", m[0]);
    m[0] = 'b';
    m[PAGE] = 'c';
    quit(0);
  }
  reap(pid);
  show("the parent reads the child's store", m[0]);
  show("and of a page neither had touched", m[PAGE]);
  show("a page nobody stored in", m[2 * PAGE]);
  sys(NR_munmap, m, 4 * PAGE);
}

static void calls_reach_it(void) {
  volatile char *m = map(2 * PAGE);
  static int pipes[2];
  sys(NR_pipe2, pipes, 0);
  long pid = fork();
  if (pid == 0) {
    show("write of the pipe", sys(NR_write, pipes[1], "across two", 10));
    show("read into the mapping", sys(NR_read, pipes[0], m + PAGE - 5, 10));
    quit(0);
  }
  reap(pid);
  show_text("the parent writes it out", (const char *)m + PAGE - 5, 10);
  sys(NR_close, pipes[0]);
  sys(NR_close, pipes[1]);
  sys(NR_munmap, m, 2 * PAGE);
}

static void outlives_the_parents_mapping(void) {
  volatile char *m = map(2 * PAGE);
  static int go[2];
  sys(NR_pipe2, go, 0);
  m[0] = 'k';
  long pid = fork();
  if (pid == 0) {
    char c;
    sys(NR_read, go[0], &c, 1);
    show("the child reads after the parent unmapped", m[0]);
    quit(0);
  }
  show("munmap", sys(NR_munmap, m, 2 * PAGE));
  sys(NR_write, go[1], "x", 1);
  reap(pid);
  sys(NR_close, go[0]);
  sys(NR_close, go[1]);
}

static void grown_past_the_object(void) {
  volatile char *m = map(2 * PAGE);
  m[0] = 'g';
  volatile char *to = (volatile char *)sys(NR_mremap, m, 2 * PAGE, 3 * PAGE, MREMAP_MAYMOVE);
  show("the grown mapping keeps its byte", to[0]);
  touch("past the object", to + 2 * PAGE + 123);
  static int pipes[2];
  sys(NR_pipe2, pipes, 0);
  show("write from past the object", sys(NR_write, pipes[1], to + 2 * PAGE, 1));
  sys(NR_close, pipes[0]);
  sys(NR_close, pipes[1]);
  show("shrink", sys(NR_mremap, to, 3 * PAGE, PAGE, 0) == (long)to ? 0 : -1);
  show("the first byte after the shrink", to[0]);
  sys(NR_munmap, to, PAGE);
}

static void advice(void) {
  volatile char *m = map(2 * PAGE);
  m[0] = 'm';
  m[PAGE] = 'n';
  show("MADV_DONTNEED", sys(NR_madvise, m, PAGE, MADV_DONTNEED));
  show("MADV_WIPEONFORK", sys(NR_madvise, m, PAGE, MADV_WIPEONFORK));
  show("MADV_FREE", sys(NR_madvise, m, PAGE, MADV_FREE));
  show("the byte stays", m[0]);
  show("MADV_DONTFORK", sys(NR_madvise, m + PAGE, PAGE, MADV_DONTFORK));
  long pid = fork();
  if (pid == 0) {
    static int pipes[2];
    sys(NR_pipe2, pipes, 0);
    show("the child reads the first page", m[0]);
    show("and writes from the page it was not given", sys(NR_write, pipes[1], m + PAGE, 1));
    quit(0);
  }
  reap(pid);
  sys(NR_munmap, m, 2 * PAGE);
}

static void grandchild(void) {
  volatile char *m = map(PAGE);
  long pid = fork();
  if (pid == 0) {
    long inner = fork();
    if (inner == 0) {
      m[0] = 'q';
      quit(0);
    }
    sys(NR_wait4, inner, &status, 0, 0);
    quit(0);
  }
  reap(pid);
  show("the store of a grandchild", m[0]);
}

static void populate_and_remove(void) {
  volatile char *m = map(2 * PAGE);
  m[0] = 'r';
  volatile char *to = (volatile char *)sys(NR_mremap, m, 2 * PAGE, 3 * PAGE, MREMAP_MAYMOVE);
  show("MADV_POPULATE_READ of the object", sys(NR_madvise, to, 2 * PAGE, MADV_POPULATE_READ));
  show("MADV_POPULATE_READ past the object", sys(NR_madvise, to + 2 * PAGE, PAGE, MADV_POPULATE_READ));
  show("MADV_POPULATE_WRITE past the object", sys(NR_madvise, to, 3 * PAGE, MADV_POPULATE_WRITE));
  show("MADV_REMOVE", sys(NR_madvise, to, PAGE, MADV_REMOVE));
  show("the byte after MADV_REMOVE", to[0]);
  sys(NR_munmap, to, 3 * PAGE);
}

static long open(const char *path, long flags, long mode) { return sys(NR_openat, -100, path, flags, mode); }

// The permissions, the offset and the name that /proc/self/maps has for the mapping that starts at p. The device and the inode are the kernel's own.
static void maps_line(const char *what, volatile void *p) {
  static char text[65536];
  long fd = open("/proc/self/maps", 0, 0), n = 0, got;
  while ((got = sys(NR_read, fd, text + n, (long)sizeof text - 1 - n)) > 0) n += got;
  sys(NR_close, fd);
  for (char *line = text, *next; line < text + n; line = next + 1) {
    for (next = line; next < text + n && *next != '\n'; next++) {}
    u64 start = 0;
    char *c = line;
    for (; *c != '-'; c++) start = start * 16 + (*c <= '9' ? *c - '0' : *c - 'a' + 10);
    if (start != (u64)p) continue;
    char *field[6];
    int fields = 0;
    for (; c < next && fields < 6; c++)
      if (c[-1] == ' ' && *c != ' ') field[fields++] = c;
    say(what);
    say(": ");
    bytes(field[0], 14);   // the permissions and the offset
    if (fields > 4) bytes(field[4], (u64)(next - field[4]));   // the name
    end();
  }
}

static void names(void) {
  volatile char *m = map(PAGE);
  maps_line("maps of anonymous shared memory", m);
  sys(NR_munmap, m, PAGE);
}

int main(int argc, char **argv, char **envp) {
  (void)argc, (void)argv, (void)envp;
  stores_both_ways();
  calls_reach_it();
  outlives_the_parents_mapping();
  grown_past_the_object();
  advice();
  grandchild();
  populate_and_remove();
  names();
  return 0;
}

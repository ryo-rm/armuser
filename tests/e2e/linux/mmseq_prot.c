// Loads, stores and calls that the protection of the small mapping denies are counted and not made: the layer holds a mapping of the direct region
// to its protection in system calls only.
#include "sys.h"

enum { PAGE = 4096, WINDOW = 8, ROUNDS = 6, OPS = 120, SIGILL = 4, SIGBUS = 7, SIGSEGV = 11, NR_ftruncate = 46, NR_memfd_create = 279 };
enum { ANON = 0x22, SHARED_ANON = 0x21, SHARED_FD = 1, PRIVATE_FD = 2, FIXED = 0x10, NORESERVE = 0x4000, GROWSDOWN = 0x100, MREMAP_MAYMOVE = 1 };
enum { LAZY, SHARED, MEMFD, FILED, RESERVED, SMALL, GROWS, SLOTS };
enum { MAP, PROTECT, UNMAP, LOAD, STORE, CALL, OUT_OF, INTO, LIMIT, REMAP, KINDS };
static const char *const kinds[KINDS] = { "map", "protect", "unmap", "load", "store", "call", "read by a call", "write by a call", "getrlimit", "remap" };
static const char *const slot_names[SLOTS] = { "lazy", "shared", "memfd", "file", "reserved", "small", "grows" };
static const int protections[] = { 0, 1, 2, 3, 3, 3, 5, 7 };
#define STRIDE (16ul << 20)
#define RET 0xd65f03c0u

struct slot {
  char *base;
  int pages;
  int first, count;    // the pages the operations are made on
  int prot[WINDOW];    // the protection of each, -1 for none
};
static struct slot slots[SLOTS];
static int pipes[2], file, memfd, left_out, status;
static int signals[32], counts[KINDS];
static u64 state;

static int below(int n) {
  state ^= state << 13;
  state ^= state >> 7;
  state ^= state << 17;
  return (int)((state >> 16) % (u64)n);
}

static char *watched;
static void on_fault(int sig, void *info, void *context) {
  (void)context;
  say(" signal ");
  num(sig);
  say(" code ");
  num(((int *)info)[2]);
  if (sig != SIGILL) {
    say(" at ");
    num((long)(*(u64 *)((char *)info + 16) - (u64)watched));
  }
  end();
  quit(100 + sig);
}

static char *page(const struct slot *s, int i) { return s->base + (long)(s->first + i) * PAGE; }

// In a child, so that a fault does not end the run. True when the child got through.
static int probe(struct slot *s, int i, int kind, int at) {
  volatile char *p = page(s, i) + at;
  end();
  long pid = fork();
  if (pid == 0) {
    watched = s->base;
    say("  child ");
    if (kind == LOAD) {
      num(*p);
    } else if (kind == STORE) {
      *p = 1;
      say("stored");
    } else {
      __asm__ volatile("blr %0" : : "r"(page(s, i)) : "x30", "memory");
      say("returned");
    }
    end();
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  if (status >> 8 >= 100) signals[(status >> 8) - 100]++;
  return status == 0;
}

// Read through a pipe: a load of a page that denies it would fault.
static void sums(void) {
  u64 h = 0xcbf29ce484222325ul;
  for (int k = 0; k < SLOTS; k++) {
    struct slot *s = &slots[k];
    for (int i = 0; i < s->count; i++) {
      char byte;
      if (s->prot[i] < 0 || sys(NR_write, pipes[1], page(s, i) + 64, 1) != 1) continue;
      sys(NR_read, pipes[0], &byte, 1);
      h = (h ^ (u64)(u8)byte ^ (u64)(k * WINDOW + i) << 8) * 0x100000001b3ul;
    }
  }
  say(" sum ");
  hex(h);
}

static void map(int k) {
  struct slot *s = &slots[k];
  int prot = protections[below(sizeof protections / sizeof protections[0])];
  char *at = s->base;
  long r;
  if (k == LAZY) {
    s->pages = 256, s->first = 248, s->count = WINDOW;
    r = sys(NR_mmap, at, s->pages * PAGE, prot, ANON | FIXED, -1, 0);
  } else if (k == SHARED) {
    s->pages = s->count = 4;
    r = sys(NR_mmap, at, s->pages * PAGE, prot, SHARED_ANON | FIXED, -1, 0);
  } else if (k == MEMFD) {
    s->pages = s->count = 4;
    r = sys(NR_mmap, at, s->pages * PAGE, prot, SHARED_FD | FIXED, memfd, 0);
  } else if (k == FILED) {
    s->pages = s->count = 5;
    r = sys(NR_mmap, at, s->pages * PAGE, prot, PRIVATE_FD | FIXED, file, 0);
  } else if (k == RESERVED) {
    s->pages = s->count = WINDOW;
    r = sys(NR_mmap, at, s->pages * PAGE, 0, ANON | FIXED | NORESERVE, -1, 0);
    prot = 0;
  } else if (k == SMALL) {
    s->pages = s->count = WINDOW;
    r = sys(NR_mmap, at, s->pages * PAGE, prot, ANON | FIXED, -1, 0);
  } else {
    s->pages = s->count = 1;
    sys(NR_munmap, at - 512 * PAGE, 513 * PAGE);
    sys(NR_mmap, at - 512 * PAGE, PAGE, 3, ANON | FIXED, -1, 0);
    prot = 3;
    r = sys(NR_mmap, at, PAGE, prot, ANON | FIXED | GROWSDOWN, -1, 0);
  }
  say(" ");
  result(r < 0 ? r : 0);
  say(" prot ");
  num(prot);
  for (int i = 0; i < WINDOW; i++) s->prot[i] = i < s->count && r >= 0 ? prot : -1;
}

static int leaves(int k, int i, int kind) {
  struct slot *s = &slots[k];
  int need = kind == STORE ? 2 : kind == CALL ? 4 : 7;
  if (k != SMALL || s->prot[i] < 0 || (s->prot[i] & need) != 0) return 0;
  left_out++;
  say(" left out");
  return 1;
}

static void access(int k, int kind) {
  struct slot *s = &slots[k];
  int i = below(s->count);
  say(" ");
  num(i);
  if (leaves(k, i, kind)) return;
  if (kind == STORE) {
    int value = 1 + below(120);
    if (probe(s, i, STORE, 64)) {
      *(volatile u32 *)page(s, i) = RET;
      *(volatile char *)(page(s, i) + 64) = (char)value;
    }
  } else {
    probe(s, i, kind, kind == LOAD ? 64 : 0);
  }
}

// 250 to 261 pages down is about the guard gap above the mapping 512 pages below.
static char *under(void) {
  int down = below(3) == 0 ? 250 + below(12) : 1 + below(16);
  say(" below ");
  num(down);
  return slots[GROWS].base - (long)down * PAGE;
}

static void grow(int kind) {
  struct slot *s = &slots[GROWS];
  char *at = under() + 64;
  end();
  long pid = fork();
  if (pid == 0) {
    watched = s->base;
    say("  child ");
    if (kind == STORE) *at = 1;
    num(*at);
    end();
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  if (status >> 8 >= 100) signals[(status >> 8) - 100]++;
  if (status == 0 && kind == STORE) *at = 2;
}

static void call_on(char *at, int kind) {
  char bytes8[8];
  say(" -> ");
  if (kind == OUT_OF) {
    long r = sys(NR_write, pipes[1], at + 64, 8);
    result(r);
    if (r > 0) sys(NR_read, pipes[0], bytes8, 8);
  } else if (kind == INTO) {
    for (int b = 0; b < 8; b++) bytes8[b] = (char)(1 + below(120));
    sys(NR_write, pipes[1], bytes8, 8);
    long r = sys(NR_read, pipes[0], at + 64, 8);
    result(r);
    while (sys(NR_read, pipes[0], bytes8, 8) > 0) {}
  } else {
    result(sys(NR_getrlimit, 3, at + 128));
  }
}

static void call(int k, int kind) {
  struct slot *s = &slots[k];
  if (k == GROWS && below(2)) {
    call_on(under(), kind);
    return;
  }
  int i = below(s->count);
  say(" ");
  num(i);
  call_on(page(s, i), kind);
}

static void operate(int k, int kind) {
  struct slot *s = &slots[k];
  say(kinds[kind]);
  say(" ");
  say(slot_names[k]);
  counts[kind]++;
  if (kind == MAP) {
    map(k);
  } else if (kind == PROTECT) {
    int i = below(s->count), n = 1 + below(s->count - i), prot = protections[below(sizeof protections / sizeof protections[0])];
    long r = sys(NR_mprotect, page(s, i), n * PAGE, prot);
    say(" ");
    num(i);
    say(" ");
    num(n);
    say(" prot ");
    num(prot);
    say(" -> ");
    result(r);
    for (int p = i; p < i + n; p++)
      if (r == 0 && s->prot[p] >= 0) s->prot[p] = prot;
  } else if (kind == UNMAP) {
    int i = below(s->count);
    say(" ");
    num(i);
    say(" -> ");
    result(sys(NR_munmap, page(s, i), PAGE));
    s->prot[i] = -1;
  } else if (kind == LOAD || kind == STORE || kind == CALL) {
    if (k == GROWS && below(2))
      grow(kind == STORE ? STORE : LOAD);
    else
      access(k, kind);
  } else if (kind == REMAP) {
    int to = 250 + below(14);
    long r = sys(NR_mremap, s->base, s->pages * PAGE, to * PAGE, MREMAP_MAYMOVE);
    say(" to ");
    num(to);
    say(" -> ");
    result(r < 0 ? r : 0);
    if (r >= 0) {
      s->base = (char *)r;
      s->pages = to;
      s->count = to - s->first < WINDOW ? to - s->first : WINDOW;
      for (int p = 0; p < s->count; p++)
        if (s->prot[p] < 0) s->prot[p] = s->prot[p ? p - 1 : 0];
    }
  } else {
    call(k, kind);
  }
  sums();
  end();
}

int main(int argc, char **argv, char **envp) {
  (void)argc, (void)argv, (void)envp;
  sigaction(SIGSEGV, (void *)on_fault, SA_SIGINFO, 0);
  sigaction(SIGBUS, (void *)on_fault, SA_SIGINFO, 0);
  sigaction(SIGILL, (void *)on_fault, SA_SIGINFO, 0);
  sys(NR_pipe2, pipes, O_NONBLOCK);
  file = (int)sys(NR_openat, AT_FDCWD, "/work/prot", O_RDWR | O_CREAT, 0600);
  show("file", sys(NR_ftruncate, file, 2 * PAGE + 100));
  memfd = (int)sys(NR_memfd_create, "prot", 0);
  show("memfd", sys(NR_ftruncate, memfd, 4 * PAGE));
  for (int round = 0; round < ROUNDS; round++) {
    state = 0x9e3779b97f4a7c15ul * (u64)(round + 1);
    show("round", round);
    char *room = (char *)sys(NR_mmap, 0, SLOTS * STRIDE, 0, ANON | NORESERVE, -1, 0);
    for (int k = 0; k < SLOTS; k++) {
      slots[k].base = k == SMALL ? (char *)0x2000000ul : room + k * STRIDE + 2048 * PAGE;
      slots[k].count = 0;
    }
    for (int k = 0; k < SLOTS; k++) {
      operate(k, MAP);
    }
    for (int op = 0; op < OPS; op++) {
      int k = below(SLOTS), pick = below(24);
      int kind = pick < 2 ? MAP : pick < 7 ? PROTECT : pick == 7 ? UNMAP : pick < 11 ? LOAD : pick < 14 ? STORE : pick < 16 ? CALL
               : pick < 18 ? OUT_OF : pick < 20 ? INTO : pick < 22 ? LIMIT : REMAP;
      if (kind == REMAP && k != LAZY) kind = PROTECT;
      if (kind == UNMAP && k == GROWS) kind = STORE;
      operate(k, kind);
    }
    sys(NR_munmap, room, SLOTS * STRIDE);
    sys(NR_munmap, 0x2000000ul, WINDOW * PAGE);
  }
  for (int kind = 0; kind < KINDS; kind++) show(kinds[kind], counts[kind]);
  show("SIGILL", signals[SIGILL]);
  show("SIGBUS", signals[SIGBUS]);
  show("SIGSEGV", signals[SIGSEGV]);
  show("left out", left_out);
  return 0;
}

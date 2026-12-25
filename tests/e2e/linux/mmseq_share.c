// Sequences of memory operations on shared anonymous mappings by three processes, from fixed seeds: each line is one operation, what it answered,
// and a sum of every readable page the process holds, so that one byte two kernels disagree on shows in the line of the operation that made it.
// The processes take turns over pipes: one coordinator and two workers, which it forks anew from time to time so that they inherit its mappings.
#include "sys.h"

enum { PAGE = 4096, SLOTS = 4, MOST = 8, WORKERS = 2, ROUNDS = 4, OPS = 40, MADV_DONTNEED = 4, MREMAP_MAYMOVE = 1, ANON = 0x21, SIGBUS = 7 };
enum { MAP, UNMAP, STORE, LOAD, REMAP, DONTNEED, READ_INTO, WRITE_FROM, PROBE, REFORK, KINDS };
static const char *const names[KINDS] = { "map", "unmap", "store", "load", "remap", "dontneed", "read into", "write from", "probe", "refork" };

// What a process knows of one of its mappings: its pages, which of them are still mapped, the page of the object each shows, and the pages the
// object has.
struct slot {
  volatile char *base;
  int pages, size;
  char mapped[MOST];
  int page[MOST];
};
static struct slot slots[SLOTS];
static int self, data[2], status;
static u64 state;

static int below(int n) {
  state ^= state << 13;
  state ^= state >> 7;
  state ^= state << 17;
  return (int)((state >> 16) % (u64)n);
}
static int readable(const struct slot *s, int i) { return s->mapped[i] && s->page[i] < s->size; }
static int whole(const struct slot *s) {
  for (int i = 0; i < s->pages; i++)
    if (!s->mapped[i]) return 0;
  return s->pages > 0;
}
static void sums(void) {
  u64 h = 0xcbf29ce484222325ul;
  for (int k = 0; k < SLOTS; k++)
    for (int i = 0; i < slots[k].pages; i++)
      if (readable(&slots[k], i)) h = (h ^ (*(volatile u64 *)(slots[k].base + i * PAGE) + (u64)(k * MOST + i))) * 0x100000001b3ul;
  say(" sum ");
  hex(h);
}

static u64 watched;
static void on_bus(int sig, void *info, void *context) {
  (void)context;
  say(" signal ");
  num(sig);
  say(" code ");
  num(((int *)info)[2]);
  say(" at ");
  num((long)(*(u64 *)((char *)info + 16) - watched));
  end();
  quit(3);
}

static void answer(long r) {
  say(" -> ");
  result(r);
}
// Whether an operation of the kind has something to do at page i of s.
static int usable(int kind, const struct slot *s, int i) {
  if (kind == STORE || kind == LOAD || kind == READ_INTO) return readable(s, i);
  if (kind == REMAP) return whole(s);
  return s->mapped[i];
}
// A mapping and a page of it for the operation, from a random one on; a probe and a write look for a page past the object first.
static struct slot *choose(int kind, int *page) {
  int slot = below(SLOTS), start = below(MOST);
  for (int past = kind == PROBE || kind == WRITE_FROM; past >= 0; past--)
    for (int k = 0; k < SLOTS; k++) {
      struct slot *s = &slots[(slot + k) % SLOTS];
      for (int t = 0; t < s->pages; t++) {
        int i = (start + t) % s->pages;
        if (usable(kind, s, i) && (!past || s->page[i] >= s->size)) {
          *page = i;
          return s;
        }
      }
    }
  return 0;
}

static void operate(int kind) {
  int i = 0, n = 1 + below(2), value = 1 + below(250);
  struct slot *s = kind == MAP ? &slots[below(SLOTS)] : choose(kind, &i);
  num(self);
  say(" ");
  say(names[kind]);
  if (!s) {
    say(" none");
    sums();
    end();
    return;
  }
  say(" ");
  num(s - slots);
  if (kind == MAP) {
    for (int i = 0; i < s->pages; i++)
      if (s->mapped[i]) sys(NR_munmap, s->base + i * PAGE, PAGE);
    int pages = 1 + below(MOST / 2);
    long r = sys(NR_mmap, 0, pages * PAGE, 3, ANON, -1, 0);
    s->base = (volatile char *)r;
    s->pages = s->size = pages;
    for (int i = 0; i < pages; i++) s->mapped[i] = 1, s->page[i] = i;
    answer(r < 0 ? r : 0);
  } else {
    if (i + n > s->pages) n = s->pages - i;
    say(" ");
    num(i);
    if (kind == UNMAP) {
      answer(sys(NR_munmap, s->base + i * PAGE, n * PAGE));
      for (int k = i; k < i + n; k++) s->mapped[k] = 0;
    } else if (kind == STORE) {
      s->base[i * PAGE] = (char)value;
      s->base[i * PAGE + 7] = (char)self;
    } else if (kind == LOAD) {
      say(" ");
      num(s->base[i * PAGE]);
    } else if (kind == REMAP) {
      int to = 1 + below(MOST);
      long r = sys(NR_mremap, s->base, s->pages * PAGE, to * PAGE, MREMAP_MAYMOVE);
      say(" to ");
      num(to);
      answer(r < 0 ? r : 0);
      if (r >= 0) {
        s->base = (volatile char *)r;
        for (int k = s->pages; k < to; k++) s->mapped[k] = 1, s->page[k] = s->page[k - 1] + 1;
        s->pages = to;
      }
    } else if (kind == DONTNEED) {
      answer(sys(NR_madvise, s->base + i * PAGE, PAGE, MADV_DONTNEED));
    } else if (kind == READ_INTO) {
      char bytes8[8];
      for (int k = 0; k < 8; k++) bytes8[k] = (char)(value + k);
      sys(NR_write, data[1], bytes8, 8);
      answer(sys(NR_read, data[0], s->base + i * PAGE, 8));
    } else if (kind == WRITE_FROM) {
      u64 got = 0;
      long r = sys(NR_write, data[1], s->base + i * PAGE, 8);
      answer(r);
      if (r > 0) {
        sys(NR_read, data[0], &got, 8);
        say(" ");
        hex(got);
      }
    } else {
      end();
      long pid = fork();
      if (pid == 0) {
        sigaction(SIGBUS, (void *)on_bus, SA_SIGINFO, 0);
        watched = (u64)(s->base + i * PAGE);
        say("  probe reads ");
        num(s->base[i * PAGE]);
        end();
        quit(0);
      }
      sys(NR_wait4, pid, &status, 0, 0);
      say("  probe status ");
      num(status);
    }
  }
  sums();
  end();
}

// A worker: makes each operation the coordinator sends it, from the seed that comes with it.
static int to[WORKERS][2], from[2];
static long pids[WORKERS];
struct command {
  u64 seed;
  int kind;
};
static void start(int w) {
  sys(NR_pipe2, to[w], 0);
  pids[w] = fork();
  if (pids[w] == 0) {
    struct command c;
    self = w + 1;
    sys(NR_close, to[w][1]);
    while (sys(NR_read, to[w][0], &c, sizeof c) == sizeof c) {
      state = c.seed;
      operate(c.kind);
      sys(NR_write, from[1], "k", 1);
    }
    quit(0);
  }
  sys(NR_close, to[w][0]);
}
static void stop(int w) {
  sys(NR_close, to[w][1]);
  sys(NR_wait4, pids[w], &status, 0, 0);
  show("worker status", status);
}

int main(int argc, char **argv, char **envp) {
  (void)argc, (void)argv, (void)envp;
  sys(NR_pipe2, data, 0);
  sys(NR_pipe2, from, 0);
  int counts[KINDS] = { 0 };
  for (int round = 0; round < ROUNDS; round++) {
    u64 seed = 0x9e3779b97f4a7c15ul * (u64)(round + 1);
    show("round", round);
    state = seed;
    for (int k = 0; k < 2 * SLOTS; k++) operate(MAP);
    // A worker holds the write ends of the pipes of the workers forked before it, so they are stopped in the reverse order.
    for (int w = 0; w < WORKERS; w++) start(w);
    for (int op = 0; op < OPS; op++) {
      state = seed ^ (u64)(op + 1) * 0x2545f4914f6cdd1dul;
      int who = below(WORKERS + 1), pick = below(20);
      int kind = pick < 3 ? MAP : pick < 5 ? UNMAP : pick < 9 ? STORE : pick < 11 ? LOAD : pick < 14 ? REMAP : pick == 14 ? DONTNEED
               : pick == 15 ? READ_INTO : pick == 16 ? WRITE_FROM : pick < 19 ? PROBE : REFORK;
      counts[kind]++;
      if (kind == REFORK) {
        say("refork");
        end();
        for (int w = WORKERS - 1; w >= 0; w--) stop(w);
        for (int w = 0; w < WORKERS; w++) start(w);
      } else if (who == 0) {
        self = 0;
        operate(kind);
      } else {
        struct command c = { state, kind };
        char done;
        sys(NR_write, to[who - 1][1], &c, sizeof c);
        sys(NR_read, from[0], &done, 1);
      }
    }
    for (int w = WORKERS - 1; w >= 0; w--) stop(w);
    for (int k = 0; k < SLOTS; k++) {
      for (int i = 0; i < slots[k].pages; i++)
        if (slots[k].mapped[i]) sys(NR_munmap, slots[k].base + i * PAGE, PAGE);
      slots[k].pages = 0;
    }
  }
  for (int kind = 0; kind < KINDS; kind++) show(names[kind], counts[kind]);
  return 0;
}

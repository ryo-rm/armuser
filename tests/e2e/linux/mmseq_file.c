// Sequences of memory and file operations on shared mappings of two files by three processes, from fixed seeds: each line is one operation, what it
// answered, and a sum of every file and every readable page the process holds, so that one byte two kernels disagree on shows in the line of the
// operation that made it. The processes take turns over pipes: one coordinator and two workers, which it forks anew from time to time so that they
// inherit its mappings.
#include "sys.h"

enum { PAGE = 4096, FILES = 2, SLOTS = 4, MOST = 6, PAGES = 5, WORKERS = 2, ROUNDS = 4, OPS = 60, MREMAP_MAYMOVE = 1, MADV_DONTNEED = 4,
       MS_SYNC = 4, SIGBUS = 7, NR_ftruncate = 46, NR_msync = 227,
       MADV_REMOVE = 9, NR_memfd_create = 279 };
enum { MAP, UNMAP, STORE, LOAD, REMAP, PWRITE, PREAD, TRUNCATE, MSYNC, DONTNEED, PROTECT, READ_INTO, WRITE_FROM, PROBE, REFORK, KINDS };
static const char *const names[KINDS] = { "map",   "unmap",    "store",   "load",      "remap",      "pwrite", "pread", "truncate",
                                          "msync", "dontneed", "protect", "read into", "write from", "probe",  "refork" };

// What a process knows of one of its mappings: its pages, which of them are still mapped, the page of the file each shows, and whether it can be
// written.
struct slot {
  volatile char *base;
  int pages, file, writable;
  char mapped[MOST];
  int page[MOST];
};
static struct slot slots[SLOTS];
static long files[FILES];
static int self, data[2], status;
static u64 state;

static int below(int n) {
  state ^= state << 13;
  state ^= state >> 7;
  state ^= state << 17;
  return (int)((state >> 16) % (u64)n);
}
static long size_of(int file) {
  static struct stat st;
  sys(NR_fstat, files[file], &st);
  return st.size;
}
static int readable(const struct slot *s, int i) { return s->mapped[i] && (long)s->page[i] * PAGE < size_of(s->file); }
// The bytes of the page that the file has.
static long held(const struct slot *s, int i) {
  long n = size_of(s->file) - (long)s->page[i] * PAGE;
  return n > PAGE ? PAGE : n;
}
static int whole(const struct slot *s) {
  for (int i = 0; i < s->pages; i++)
    if (!s->mapped[i]) return 0;
  return s->pages > 0;
}
static u64 mix(u64 h, u64 v) { return (h ^ v) * 0x100000001b3ul; }
static void sums(void) {
  static unsigned char content[PAGES * PAGE];
  u64 h = 0xcbf29ce484222325ul;
  for (int f = 0; f < FILES; f++) {
    long n = sys(NR_pread64, files[f], content, sizeof content, 0);
    h = mix(h, (u64)n);
    for (long i = 0; i < n; i++)
      if (content[i]) h = mix(mix(h, content[i]), (u64)i);
  }
  for (int k = 0; k < SLOTS; k++)
    for (int i = 0; i < slots[k].pages; i++) {
      if (!readable(&slots[k], i)) continue;
      long n = held(&slots[k], i);
      for (long at = 0; at < n; at += 64) h = mix(h, (u64)(u8)slots[k].base[i * PAGE + at] + (u64)(k * MOST + i));
    }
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
  if (kind == STORE || kind == LOAD || kind == READ_INTO || kind == WRITE_FROM) return readable(s, i);
  if (kind == REMAP) return whole(s);
  return s->mapped[i];
}
// A mapping and a page of it for the operation, from a random one on.
static struct slot *choose(int kind, int *page) {
  int slot = below(SLOTS), start = below(MOST);
  for (int k = 0; k < SLOTS; k++) {
    struct slot *s = &slots[(slot + k) % SLOTS];
    for (int t = 0; t < s->pages; t++) {
      int i = (start + t) % s->pages;
      if (usable(kind, s, i)) {
        *page = i;
        return s;
      }
    }
  }
  return 0;
}

// An operation on a file through its descriptor.
static void on_file(int kind) {
  int f = below(FILES), value = 1 + below(250);
  long at = below(PAGES - 1) * PAGE + below(PAGE / 64) * 64;
  say(" file ");
  num(f);
  say(" ");
  if (kind == PWRITE) {
    char bytes8[8];
    for (int k = 0; k < 8; k++) bytes8[k] = (char)(value + k);
    num(at);
    answer(sys(NR_pwrite64, files[f], bytes8, 8, at));
  } else if (kind == PREAD) {
    u64 got = 0;
    num(at);
    answer(sys(NR_pread64, files[f], &got, 8, at));
    say(" ");
    hex(got);
  } else {
    long size = below(3) == 0 ? below(PAGES) * PAGE : at + 64;
    num(size);
    answer(sys(NR_ftruncate, files[f], size));
  }
}

static void operate(int kind) {
  int i = 0, n = 1 + below(2), value = 1 + below(250);
  num(self);
  say(" ");
  say(names[kind]);
  if (kind == PWRITE || kind == PREAD || kind == TRUNCATE) {
    on_file(kind);
    sums();
    end();
    return;
  }
  struct slot *s = kind == MAP ? &slots[below(SLOTS)] : choose(kind, &i);
  if (!s) {
    say(" none");
    sums();
    end();
    return;
  }
  say(" ");
  num(s - slots);
  if (kind == MAP) {
    for (int k = 0; k < s->pages; k++)
      if (s->mapped[k]) sys(NR_munmap, s->base + k * PAGE, PAGE);
    int pages = 1 + below(MOST / 2), first = below(3);
    s->file = below(FILES);
    s->writable = below(4) != 0;
    long r = sys(NR_mmap, 0, pages * PAGE, s->writable ? 3 : 1, 1, files[s->file], first * PAGE);
    s->base = (volatile char *)r;
    s->pages = pages;
    for (int k = 0; k < pages; k++) s->mapped[k] = 1, s->page[k] = first + k;
    say(" file ");
    num(s->file);
    say(" page ");
    num(first);
    answer(r < 0 ? r : 0);
  } else {
    if (i + n > s->pages) n = s->pages - i;
    say(" ");
    num(i);
    // An offset in the page where the file has a byte: what lies past the end of the file in its last page is no part of the file.
    long spot = readable(s, i) ? (below(64) * 64) % held(s, i) : 0;
    spot -= spot % 64;
    if (kind == UNMAP) {
      answer(sys(NR_munmap, s->base + i * PAGE, n * PAGE));
      for (int k = i; k < i + n; k++) s->mapped[k] = 0;
    } else if (kind == STORE) {
      if (s->writable) s->base[i * PAGE + spot] = (char)value;
      else say(" read only");
    } else if (kind == LOAD) {
      say(" ");
      num(s->base[i * PAGE + spot]);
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
    } else if (kind == MSYNC) {
      answer(sys(NR_msync, s->base + i * PAGE, PAGE, MS_SYNC));
    } else if (kind == DONTNEED) {
#ifdef MEMORY_FILES
      int advice = below(2) ? MADV_REMOVE : MADV_DONTNEED;
#else
      int advice = MADV_DONTNEED;
#endif
      answer(sys(NR_madvise, s->base + i * PAGE, PAGE, advice));
    } else if (kind == PROTECT) {
      s->writable = below(2);
      answer(sys(NR_mprotect, s->base, s->pages * PAGE, s->writable ? 3 : 1));
      // A part that is unmapped makes the call fail after it changed the pages before the hole: the whole mapping is taken as read-only.
      if (!whole(s)) s->writable = 0, sys(NR_mprotect, s->base + i * PAGE, PAGE, 1);
    } else if (kind == READ_INTO) {
      char bytes8[8];
      for (int k = 0; k < 8; k++) bytes8[k] = (char)(value + k);
      if (held(s, i) - spot >= 8) {
        sys(NR_write, data[1], bytes8, 8);
        long r = sys(NR_read, data[0], s->base + i * PAGE + spot, 8);
        answer(r);
        if (r < 0) sys(NR_read, data[0], bytes8, 8);
      }
    } else if (kind == WRITE_FROM) {
      u64 got = 0;
      long r = sys(NR_write, data[1], s->base + i * PAGE + spot, 8);
      answer(r);
      if (r > 0) {
        sys(NR_read, data[0], &got, 8);
        // Only the bytes that the file has.
        if (held(s, i) - spot < 8) got &= (1ul << (8 * (held(s, i) - spot))) - 1;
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

// A worker: makes each operation the coordinator sends it, from the seed that comes with it. It keeps its mappings until the coordinator forks anew.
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
#ifdef MEMORY_FILES
  files[0] = sys(NR_memfd_create, "one", 0);
  files[1] = sys(NR_memfd_create, "two", 0);
#else
  files[0] = sys(NR_openat, AT_FDCWD, "/work/one", O_CREAT | O_RDWR | O_TRUNC, 0644);
  files[1] = sys(NR_openat, AT_FDCWD, "/work/two", O_CREAT | O_RDWR | O_TRUNC, 0644);
#endif
  int counts[KINDS] = { 0 };
  for (int round = 0; round < ROUNDS; round++) {
    u64 seed = 0x9e3779b97f4a7c15ul * (u64)(round + 1);
    show("round", round);
    state = seed;
    show("size", sys(NR_ftruncate, files[0], 3 * PAGE));
    show("size", sys(NR_ftruncate, files[1], 2 * PAGE + 128));
    for (int k = 0; k < 2 * SLOTS; k++) operate(MAP);
    // A worker holds the write ends of the pipes of the workers forked before it, so they are stopped in the reverse order.
    for (int w = 0; w < WORKERS; w++) start(w);
    for (int op = 0; op < OPS; op++) {
      state = seed ^ (u64)(op + 1) * 0x2545f4914f6cdd1dul;
      int who = below(WORKERS + 1), pick = below(30);
      int kind = pick < 3 ? MAP : pick < 4 ? UNMAP : pick < 10 ? STORE : pick < 12 ? LOAD : pick < 14 ? REMAP : pick < 17 ? PWRITE
               : pick < 19 ? PREAD : pick < 21 ? TRUNCATE : pick == 21 ? MSYNC : pick == 22 ? DONTNEED : pick == 23 ? PROTECT
               : pick == 24 ? READ_INTO : pick == 25 ? WRITE_FROM : pick < 29 ? PROBE : REFORK;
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

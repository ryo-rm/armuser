// Futexes and robust lists on words of memory files and System V segments: between processes, through mappings of their own, and while a memory
// file is truncated under a waiter or under a list.
#include "sys.h"

enum {
  PAGE = 4096, RW = 3, SHARED = 1, ANON = 0x20, WAIT = 0, WAKE = 1, CMP_REQUEUE = 4, IPC_RMID = 0, IPC_CREAT = 01000,
  NR_ftruncate = 46, NR_set_robust_list = 99, NR_sched_yield = 124, NR_shmget = 194, NR_shmctl = 195, NR_shmat = 196, NR_shmdt = 197,
  NR_memfd_create = 279,
};
#define OWNER_DIED 0x40000000u

static int status;

static u32 *map(long len, long flags, long fd) { return (u32 *)sys(NR_mmap, 0, len, RW, flags, fd, 0); }
static long wait_on(volatile u32 *at, u32 val, long seconds) {
  struct timespec t = { seconds, 0 };
  return sys(NR_futex, at, WAIT, val, &t);
}
static long wake(volatile u32 *at, long n) { return sys(NR_futex, at, WAKE, n); }
// Returns once n processes are known to wait, now on to.
static void parked(volatile u32 *from, volatile u32 *to, long n) {
  for (long got = 0; got < n;) {
    long r = sys(NR_futex, from, CMP_REQUEUE, 0, n - got, to, *from);
    if (r < 0) {
      show("requeue", r);
      return;
    }
    got += r;
    if (got < n) sys(NR_sched_yield);
  }
}
static void ended(long pid) { sys(NR_wait4, pid, &status, 0, 0); }
static long memory_file(long pages) {
  long fd = sys(NR_memfd_create, "futex", 0);
  sys(NR_ftruncate, fd, pages * PAGE);
  return fd;
}

// The child waits through a mapping it made itself, at another address than the parent's.
static void between_processes(const char *what, u32 *first, u32 *(*again)(long), long id) {
  say(what);
  end();
  long pid = fork();
  if (pid == 0) {
    u32 *second = again(id);
    yes("the second mapping is elsewhere", second != first);
    sys(NR_munmap, first, PAGE);
    show("the wait", wait_on(second, 0, 10));
    quit(0);
  }
  parked(&first[0], &first[1], 1);
  long woken = wake(&first[1], 1);
  ended(pid);
  show("a wake through the first mapping", woken);
  show("status", status);
}
static u32 *map_again(long fd) { return map(PAGE, SHARED, fd); }
static u32 *attach_again(long id) { return (u32 *)sys(NR_shmat, id, 0, 0); }

static void a_waiter_on_a_truncated_memory_file(void) {
  say("a memory file truncated under a waiter");
  end();
  long fd = memory_file(2);
  u32 *m = map(2 * PAGE, SHARED, fd), *high = m + PAGE / 4;
  long pid = fork();
  if (pid == 0) {
    show("the wait", wait_on(high, 0, 10));
    quit(0);
  }
  parked(high, high + 1, 1);
  show("ftruncate to one page", sys(NR_ftruncate, fd, PAGE));
  show("a wake past the end of the file", wake(high + 1, 1));
  show("a wait past the end of the file", wait_on(high, 0, 1));
  show("ftruncate back", sys(NR_ftruncate, fd, 2 * PAGE));
  long woken = wake(high + 1, 1);
  ended(pid);
  show("a wake of the new page", woken);
  show("status", status);
  sys(NR_munmap, m, 2 * PAGE);
  sys(NR_close, fd);
}

struct entry {
  struct entry *next;
  u64 pad;
};
struct head {
  struct entry *first;
  long offset;
  struct entry *pending;
};
static struct head head;
static u32 *lock_of(struct entry *e) { return (u32 *)((char *)e + head.offset); }

// Two maps of two pages: `cut`, of a memory file that loses its second page, and `kept`. A lock lies a page away from its entry, so the locks
// of the entries in the first page of `cut` go with the second page.
static void robust(const char *what, int shape) {
  say(what);
  end();
  long fd = memory_file(2);
  u32 *cut = map(2 * PAGE, SHARED, fd), *kept = map(2 * PAGE, SHARED | ANON, -1);
  struct entry *a = (struct entry *)cut, *b = (struct entry *)kept, *c = (struct entry *)(kept + 16);
  // The entry of this shape that the truncation takes, with its lock a page before it.
  struct entry *d = (struct entry *)(cut + PAGE / 4);
  head.offset = shape == 4 ? -PAGE : PAGE;
  long pid = fork();
  if (pid == 0) {
    u32 tid = (u32)sys(NR_gettid);
    if (shape == 4) {
      b = (struct entry *)(kept + PAGE / 4);
      c = (struct entry *)(kept + PAGE / 4 + 16);
    }
    struct entry *end_of_list = (struct entry *)&head;
    head.pending = c;
    if (shape == 0) {
      head.first = a;
      a->next = b;
      b->next = end_of_list;
    } else if (shape == 1) {
      head.first = b;
      b->next = a;
      a->next = end_of_list;
    } else if (shape == 2) {
      head.first = b;
      b->next = end_of_list;
      head.pending = a;
    } else if (shape == 3) {
      head.first = b;
      b->next = end_of_list;
    } else {
      head.first = b;
      b->next = d;
      d->next = end_of_list;
      *lock_of(d) = tid;
    }
    *lock_of(b) = tid;
    *lock_of(c) = tid;
    if (shape != 4) *lock_of(a) = tid;
    sys(NR_set_robust_list, &head, sizeof head);
    sys(NR_ftruncate, fd, PAGE);
    quit(0);
  }
  ended(pid);
  show("status", status);
  show("ftruncate back", sys(NR_ftruncate, fd, 2 * PAGE));
  if (shape == 4) {
    b = (struct entry *)(kept + PAGE / 4);
    c = (struct entry *)(kept + PAGE / 4 + 16);
    yes("the lock of the entry that was cut is marked", (*(u32 *)((char *)d - PAGE) & OWNER_DIED) != 0);
  }
  yes("the lock of b is marked", (*lock_of(b) & OWNER_DIED) != 0);
  if (shape != 2) yes("the pending lock is marked", (*lock_of(c) & OWNER_DIED) != 0);
  sys(NR_munmap, cut, 2 * PAGE);
  sys(NR_munmap, kept, 2 * PAGE);
  sys(NR_close, fd);
}

int main(int argc, char **argv, char **envp) {
  long fd = memory_file(1);
  u32 *m = map(PAGE, SHARED, fd);
  between_processes("a memory file", m, map_again, fd);
  sys(NR_munmap, m, PAGE);
  sys(NR_close, fd);
  long id = sys(NR_shmget, 0, PAGE, IPC_CREAT | 0600);
  u32 *s = attach_again(id);
  between_processes("a System V segment", s, attach_again, id);
  sys(NR_shmdt, s);
  sys(NR_shmctl, id, IPC_RMID, 0);
  a_waiter_on_a_truncated_memory_file();
  robust("a lock that was cut, before another", 0);
  robust("a lock that was cut, after another", 1);
  robust("a pending lock that was cut", 2);
  robust("a pending lock beside a whole list", 3);
  robust("an entry that was cut", 4);
  return 0;
}

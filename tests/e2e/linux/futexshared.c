#include "sys.h"

enum {
  PAGE = 4096, RW = 3, NONE = 0, SHARED = 1, PRIVATE = 2, ANON = 0x20, MREMAP_MAYMOVE = 1,
  WAIT = 0, WAKE = 1, REQUEUE = 3, CMP_REQUEUE = 4, WAKE_OP = 5, WAIT_BITSET = 9, WAKE_BITSET = 10, PRIV = 128,
  NR_set_robust_list = 99, NR_sched_yield = 124, NR_ftruncate = 46,
};
#define OWNER_DIED 0x40000000u
#define WAITERS 0x80000000u
#define FUTEX_OP(op, arg, cmp, with) (((u32)(op) << 28) | ((u32)(cmp) << 24) | ((u32)(arg) << 12) | (u32)(with))
enum { OP_SET = 0, OP_ADD = 1, CMP_EQ = 0, CMP_LT = 2, UNKNOWN = 7 };

static int status;
static char stack[16384] __attribute__((aligned(16)));
static volatile u32 ctid;

static u32 *map(long len, long flags, long fd) { return (u32 *)sys(NR_mmap, 0, len, RW, flags, fd, 0); }
static u32 *anon(long len) { return map(len, SHARED | ANON, -1); }
static long futex(volatile u32 *at, long op, long val, const struct timespec *t, volatile u32 *at2, long val3) {
  return sys(NR_futex, at, op, val, t, at2, val3);
}
static long wait_on(volatile u32 *at, u32 val, long seconds) {
  struct timespec t = { seconds, 0 };
  return futex(at, WAIT, val, &t, 0, 0);
}
static long wake(volatile u32 *at, long n) { return futex(at, WAKE, n, 0, 0, 0); }
// Returns once n processes are known to wait, now on to.
static void parked(volatile u32 *from, volatile u32 *to, long n) {
  for (long got = 0; got < n;) {
    long r = futex(from, CMP_REQUEUE, 0, (const struct timespec *)(n - got), to, *from);
    if (r < 0) {
      show("requeue", r);
      return;
    }
    got += r;
    if (got < n) sys(NR_sched_yield);
  }
}
static void reap(const char *what, long pid) {
  sys(NR_wait4, pid, &status, 0, 0);
  show(what, status);
}
// The parent writes nothing from a wake until the children it woke have ended: the order of the lines is then that of the program.
static void ended(long pid) { sys(NR_wait4, pid, &status, 0, 0); }
static long child_waits(volatile u32 *at, const char *what) {
  long pid = fork();
  if (pid == 0) {
    show(what, wait_on(at, 0, 10));
    quit(0);
  }
  return pid;
}

static void wait_and_wake(void) {
  u32 *m = anon(PAGE);
  long pid = child_waits(&m[0], "a wake of another process ends the wait");
  parked(&m[0], &m[1], 1);
  long unshared = futex(&m[1], WAKE | PRIV, 1, 0, 0, 0), woken = wake(&m[1], 1);
  ended(pid);
  show("a private wake of the word", unshared);
  show("a shared wake of the word", woken);
  show("status", status);
  pid = fork();
  if (pid == 0) {
    struct timespec t = { 0, 300000000 };
    show("a private wait that a shared wake does not end", futex(&m[2], WAIT | PRIV, 0, &t, 0, 0));
    quit(0);
  }
  sleep_ms(100);
  woken = wake(&m[2], 1);
  ended(pid);
  show("the shared wake", woken);
  show("status", status);
  show("a wait that nobody ends", wait_on(&m[3], 0, 0));
  show("a wait for another value", wait_on(&m[3], 1, 1));
  sys(NR_munmap, m, PAGE);
}

// A word of private memory, waited on by a thread with or without the private flag: an operation of the other kind does not reach the wait.
static u32 own[2];
static long own_flag, own_waited;
static void wait_own(void *arg) {
  (void)arg;
  struct timespec t = { 10, 0 };
  own_waited = futex(&own[0], WAIT | own_flag, 0, &t, 0, 0);
}
static void kinds(const char *what, long flag) {
  long other = flag ^ PRIV;
  own_flag = flag;
  ctid = 1;
  start_thread(stack + sizeof stack, (u32 *)&ctid, wait_own, 0);
  // The wait is known to be there once a requeue of its own kind has moved it.
  while (futex(&own[0], CMP_REQUEUE | flag, 0, (const struct timespec *)1, &own[1], 0) == 0) sys(NR_sched_yield);
  long requeued = futex(&own[1], REQUEUE | other, 0, (const struct timespec *)1, &own[0], 0);
  long missed = futex(&own[1], WAKE | other, 1, 0, 0, 0), woken = futex(&own[1], WAKE | flag, 1, 0, 0, 0);
  join_thread(&ctid);
  say(what);
  end();
  show("a requeue of the other kind", requeued);
  show("a wake of the other kind", missed);
  show("a wake of its kind", woken);
  show("the wait", own_waited);
}

static void bitsets(void) {
  u32 *m = anon(PAGE);
  long pid[2];
  for (int i = 0; i < 2; i++) {
    pid[i] = fork();
    if (pid[i] == 0) {
      show(i ? "the waiter of bit 2" : "the waiter of bit 1", futex(&m[0], WAIT_BITSET, 0, 0, 0, i ? 2 : 1));
      quit(0);
    }
  }
  parked(&m[0], &m[1], 2);
  long other = futex(&m[1], WAKE_BITSET, 2, 0, 0, 4), second = futex(&m[1], WAKE_BITSET, 2, 0, 0, 2);
  ended(pid[1]);
  show("a wake of bit 4", other);
  show("a wake of bit 2", second);
  show("status", status);
  long first = futex(&m[1], WAKE_BITSET, 2, 0, 0, 1);
  ended(pid[0]);
  show("a wake of bit 1", first);
  show("status", status);
  sys(NR_munmap, m, PAGE);
}

static void requeue(void) {
  u32 *m = anon(PAGE);
  static u32 mine;
  long pid[3];
  for (int i = 0; i < 3; i++) pid[i] = child_waits(&m[0], "a waiter that was moved is woken");
  parked(&m[0], &m[1], 3);
  long differs = futex(&m[1], CMP_REQUEUE, 1, (const struct timespec *)2, &m[2], 5);
  long one = futex(&m[1], CMP_REQUEUE, 1, (const struct timespec *)1, &m[2], 0);
  long moved = futex(&m[1], REQUEUE, 0, (const struct timespec *)1, &mine, 0);
  long there = wake(&m[2], 3), here = wake(&mine, 3), statuses = 0;
  for (int i = 0; i < 3; i++) {
    ended(pid[i]);
    statuses |= status;
  }
  show("a compare that fails", differs);
  show("wake one and move one", one);
  show("move one to private memory", moved);
  show("on the word of the move", there);
  show("on private memory", here);
  show("statuses", statuses);
  sys(NR_munmap, m, PAGE);
}

static void wake_op(void) {
  u32 *m = anon(PAGE);
  long a = child_waits(&m[0], "a waiter of WAKE_OP");
  parked(&m[0], &m[1], 1);
  long b = child_waits(&m[2], "a waiter of WAKE_OP");
  parked(&m[2], &m[3], 1);
  long both = futex(&m[1], WAKE_OP, 1, (const struct timespec *)1, &m[3], FUTEX_OP(OP_SET, 5, CMP_EQ, 0));
  ended(a);
  int statuses = status;
  ended(b);
  show("WAKE_OP", both);
  show("the second word", m[3]);
  show("statuses", statuses | status);
  show("WAKE_OP that wakes on one", futex(&m[1], WAKE_OP, 1, (const struct timespec *)1, &m[3], FUTEX_OP(OP_ADD, 1, CMP_LT, 0)));
  show("the second word", m[3]);
  show("an operation that is not known", futex(&m[1], WAKE_OP, 1, (const struct timespec *)1, &m[3], FUTEX_OP(UNKNOWN, 0, CMP_EQ, 0)));
  show("a comparison that is not known", futex(&m[1], WAKE_OP, 1, (const struct timespec *)1, &m[3], FUTEX_OP(OP_ADD, 1, UNKNOWN, 0)));
  show("the second word", m[3]);
  show("a second word that is not mapped", futex(&m[1], WAKE_OP, 1, (const struct timespec *)1, (u32 *)8, 0));
  sys(NR_munmap, m, PAGE);
}

static u32 *view;
static void move_view(void *arg) {
  (void)arg;
  while (futex(view, CMP_REQUEUE, 0, (const struct timespec *)1, view + 1, 0) == 0) sys(NR_sched_yield);
  u32 *to = (u32 *)sys(NR_mremap, view, 2 * PAGE, 16 * PAGE, MREMAP_MAYMOVE);
  to[PAGE / 4] = to != view;
}
static void drop_view(void *arg) {
  (void)arg;
  while (futex(view, CMP_REQUEUE, 0, (const struct timespec *)1, view + 1, 0) == 0) sys(NR_sched_yield);
  view[PAGE / 4] = sys(NR_munmap, view, PAGE) == 0;
}
static void changes(const char *what, void (*change)(void *)) {
  u32 *m = anon(2 * PAGE);
  long pid = fork();
  if (pid == 0) {
    view = m;
    ctid = 1;
    start_thread(stack + sizeof stack, (u32 *)&ctid, change, 0);
    show(what, wait_on(m, 0, 10));
    join_thread(&ctid);
    quit(0);
  }
  while (((volatile u32 *)m)[PAGE / 4] == 0) sys(NR_sched_yield);
  long woken = wake(&m[1], 1);
  ended(pid);
  show("wake through the other process's mapping", woken);
  show("status", status);
  sys(NR_munmap, m, 2 * PAGE);
}

static void views_of_a_file(void) {
  long fd = sys(NR_openat, AT_FDCWD, "work/futex", O_CREAT | O_RDWR | O_TRUNC, 0600);
  show("ftruncate", sys(NR_ftruncate, fd, 2 * PAGE));
  u32 *first = map(2 * PAGE, SHARED, fd);
  long pid = fork();
  if (pid == 0) {
    u32 *second = map(2 * PAGE, SHARED, fd);
    yes("the second mapping is elsewhere", second != first);
    sys(NR_munmap, first, 2 * PAGE);
    show("a wait on a mapping made after the fork", wait_on(second, 0, 10));
    quit(0);
  }
  parked(&first[0], &first[1], 1);
  long woken = wake(&first[1], 1);
  ended(pid);
  show("wake", woken);
  show("status", status);
  u32 *high = first + PAGE / 4;
  pid = child_waits(high, "a wait on a page that was truncated away");
  parked(high, high + 1, 1);
  show("ftruncate to one page", sys(NR_ftruncate, fd, PAGE));
  show("a wake past the end of the file", wake(high + 1, 1));
  show("a wait past the end of the file", wait_on(high, 0, 1));
  show("ftruncate back", sys(NR_ftruncate, fd, 2 * PAGE));
  woken = wake(high + 1, 1);
  ended(pid);
  show("a wake of the new page", woken);
  show("status", status);
  sys(NR_munmap, first, 2 * PAGE);
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "work/futex", 0);
}

static void addresses(void) {
  u32 *m = anon(PAGE);
  sys(NR_munmap, m, PAGE);
  show("a shared wake of an unmapped word", wake(m, 1));
  show("a private wake of an unmapped word", futex(m, WAKE | PRIV, 1, 0, 0, 0));
  show("a shared wait on an unmapped word", wait_on(m, 0, 1));
  show("a shared requeue from it", futex(m, REQUEUE, 1, (const struct timespec *)1, m, 0));
}

struct entry {
  struct entry *next;
  u32 lock, pad;
};
struct head {
  struct entry *first;
  long offset;
  struct entry *pending;
};
static struct head head;
static void take(struct entry *e) {
  head.first = e;
  head.offset = 8;
  head.pending = 0;
  e->next = (struct entry *)&head;
  show("set_robust_list", sys(NR_set_robust_list, &head, sizeof head));
  e->lock = (u32)sys(NR_gettid);
}
static const char *self;
static void dies(const char *how, long way, u32 waiters) {
  struct entry *e = (struct entry *)anon(PAGE);
  u32 *ready = (u32 *)e + 16;
  say(how);
  end();
  long pid = fork();
  if (pid == 0) {
    take(e);
    e->lock |= waiters;
    *ready = 1;
    wake(ready, 1);
    sleep_ms(100);
    if (way == 0) sys(NR_kill, sys(NR_getpid), SIGKILL);
    if (way == 1) quit(0);
    if (way == 2) {
      const char *argv[] = { self, "child", 0 };
      sys(NR_execve, self, argv, 0);
    }
    if (way == 3) *(volatile u32 *)8 = 1;
    for (;;) sys(NR_exit, 0);
  }
  while (*(volatile u32 *)ready == 0) wait_on(ready, 0, 10);
  if (waiters) {
    // Not shown: it ends by the wake, or at once when the owner has ended already.
    wait_on(&e->lock, (u32)pid | waiters, 10);
  } else {
    sys(NR_wait4, pid, &status, 0, 0);
    pid = 0;
  }
  yes("the owner died", (e->lock & OWNER_DIED) != 0);
  yes("no owner is left", (e->lock & ~(OWNER_DIED | WAITERS)) == 0);
  yes("the waiters bit stays", (e->lock & WAITERS) == waiters);
  if (pid) sys(NR_wait4, pid, &status, 0, 0);
  show("status", status);
  sys(NR_munmap, e, PAGE);
}
static void a_third_process_takes_over(void) {
  struct entry *e = (struct entry *)anon(PAGE);
  u32 *go = (u32 *)e + 16;
  long owner = fork();
  if (owner == 0) {
    take(e);
    e->lock |= WAITERS;
    *go = 1;
    wake(go, 1);
    wait_on(go + 1, 0, 10);
    quit(0);
  }
  while (*(volatile u32 *)go == 0) wait_on(go, 0, 10);
  u32 held = e->lock;
  long waiter = fork();
  if (waiter == 0) {
    wait_on(&e->lock, held, 10);
    yes("the third process sees the owner died", (e->lock & OWNER_DIED) != 0);
    quit(0);
  }
  sleep_ms(100);
  sys(NR_kill, owner, SIGKILL);
  reap("status of the waiter", waiter);
  reap("status of the owner", owner);
  sys(NR_munmap, e, PAGE);
}

int main(int argc, char **argv, char **envp) {
  self = argv[0];
  if (argc > 1) return 0;
  wait_and_wake();
  kinds("a private wait on private memory", PRIV);
  kinds("a shared wait on private memory", 0);
  bitsets();
  requeue();
  wake_op();
  changes("a wait whose mapping moved", move_view);
  changes("a wait whose mapping was removed", drop_view);
  views_of_a_file();
  addresses();
  dies("killed with a waiter", 0, WAITERS);
  dies("exit_group with a waiter", 1, WAITERS);
  dies("execve with a waiter", 2, WAITERS);
  dies("a fault with a waiter", 3, WAITERS);
  dies("the last thread exits", 4, WAITERS);
  dies("killed without a waiter", 0, 0);
  a_third_process_takes_over();
  return 0;
}

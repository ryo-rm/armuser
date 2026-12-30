// Each thread returns through its signal frame on a non-executable stack. No action supplies a restorer.
#include "sys.h"

enum { THREADS = 6, STACK = 256 << 10, NR_sched_yield = 124, NR_tgkill = 131, WAIT_PRIVATE = 128, WAKE_PRIVATE = 129 };
struct thread {
  u32 tid, ctid, id;
  u32 ready, handled, entered, resume, word, done;
};
static struct thread threads[THREADS];
static char (*stacks)[STACK];
#define load(p) __atomic_load_n((p), __ATOMIC_ACQUIRE)
#define store(p, v) __atomic_store_n((p), (v), __ATOMIC_RELEASE)

static void check(int ok) {
  if (!ok) quit(1);
}

static struct thread *current(void) {
  struct thread *t;
  __asm__ volatile("mrs %0, tpidr_el0" : "=r"(t));
  return t;
}

static void action(int sig, void *handler, u64 flags) {
  struct ksigaction a = { handler, flags, 0, 0 };
  check(sys(NR_rt_sigaction, sig, &a, 0, 8) == 0);
}

static void body(struct thread *t);
static u32 go;
static void enter(void *arg) {
  struct thread *t = arg;
  __asm__ volatile("msr tpidr_el0, %0" :: "r"(t) : "memory");
  store(&t->ready, 1);
  while (!load(&go)) sys(NR_sched_yield);
  body(t);
}

static void spawn(void) {
  // A pool larger than 1 MiB puts the stacks in a lazy mapping where instruction fetch checks execute permission.
  stacks = (void *)sys(NR_mmap, 0, THREADS * STACK, 3, 0x22, -1, 0);
  check((long)stacks > 0);
  for (u32 i = 0; i < THREADS; i++) {
    struct thread *t = &threads[i];
    t->id = i;
    t->ctid = 1;
    long tid = start_thread(stacks[i] + STACK, &t->ctid, enter, t);
    check(tid > 0);
    t->tid = (u32)tid;
  }
  for (int i = 0; i < THREADS; i++) while (!load(&threads[i].ready)) sys(NR_sched_yield);
  store(&go, 1);
}

static void join_all(void) {
  for (int i = 0; i < THREADS; i++) {
    u32 tid;
    while ((tid = load(&threads[i].ctid))) sys(NR_futex, &threads[i].ctid, FUTEX_WAIT, tid, 0);
  }
}

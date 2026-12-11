// A guest program for the end-to-end tests: threads, futexes and fault handlers against the raw system calls of AArch64 Linux, with no C library.
// It is built by the clang and lld of Emscripten's LLVM (CMakeLists.txt). Each part prints one line, and packages/linux/test/threads.test.ts compares the lines
// with what Linux prints. "threads crash" ends by a fault in a thread, and "threads deadlock" leaves every thread waiting. "threads compute" runs four threads
// of arithmetic alone, "threads count" the first part alone, "threads mixed" four threads of arithmetic that take a shared mutex now and then, and
// "threads stuck" leaves three threads in ppoll for nothing, for the guest threads on host threads of tests/unit/linux/workers.cpp.
typedef unsigned long u64;
typedef long i64;
typedef unsigned int u32;

enum { NR_write = 64, NR_ppoll = 73, NR_exit = 93, NR_exit_group = 94, NR_futex = 98, NR_nanosleep = 101, NR_clock_gettime = 113, NR_sched_yield = 124, NR_tgkill = 131, NR_sigaltstack = 132,
       NR_rt_sigaction = 134, NR_getpid = 172, NR_gettid = 178 };
enum { FUTEX_WAIT = 0, FUTEX_WAKE = 1, FUTEX_PRIVATE = 128 };
enum { SIGILL = 4, SIGTRAP = 5, SIGUSR1 = 10, SIGSEGV = 11 };
#define SA_SIGINFO 4ul
#define SA_RESTORER 0x04000000ul
#define SA_ONSTACK 0x08000000ul
// What pthread_create passes: the memory, the files and the handlers are shared, the thread pointer is set, and the tid word is set and cleared.
#define THREAD_FLAGS 0x3d0f00ul
#define ESR_MAGIC 0x45535201u

static i64 sys(long nr, u64 a, u64 b, u64 c, u64 d, u64 e, u64 f) {
  register u64 x8 __asm__("x8") = (u64) nr;
  register u64 x0 __asm__("x0") = a;
  register u64 x1 __asm__("x1") = b;
  register u64 x2 __asm__("x2") = c;
  register u64 x3 __asm__("x3") = d;
  register u64 x4 __asm__("x4") = e;
  register u64 x5 __asm__("x5") = f;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
  return (i64) x0;
}

// thread_start(flags, stack, parent_tid, tls, child_tid, fn, arg): clone; the new thread calls fn(arg) on its stack and exits. restorer returns from a
// handler. _start passes the initial stack pointer to start.
long thread_start(u64 flags, void *stack, u32 *parent_tid, void *tls, u32 *child_tid, void (*fn)(void *), void *arg);
void restorer(void);
__asm__(".text\n"
        ".global thread_start\n"
        "thread_start:\n"
        "  mov x8, #220\n"
        "  svc #0\n"
        "  cbz x0, 1f\n"
        "  ret\n"
        "1:\n"
        "  mov x29, #0\n"
        "  mov x0, x6\n"
        "  blr x5\n"
        "  mov x0, #0\n"
        "  mov x8, #93\n"
        "  svc #0\n"
        ".global restorer\n"
        "restorer:\n"
        "  mov x8, #139\n"
        "  svc #0\n"
        ".global _start\n"
        "_start:\n"
        "  mov x29, #0\n"
        "  mov x0, sp\n"
        "  bl start\n");

void *memset(void *d, int c, u64 n) {
  volatile unsigned char *p = d;
  while (n--) *p++ = (unsigned char) c;
  return d;
}

static char line[512];
static u64 used;
static void text(const char *s) {
  while (*s) line[used++] = *s++;
}
static void number(i64 v) {
  char digits[24];
  int n = 0;
  u64 u = v < 0 ? -(u64) v : (u64) v;
  if (v < 0) line[used++] = '-';
  do digits[n++] = (char) ('0' + u % 10);
  while (u /= 10);
  while (n) line[used++] = digits[--n];
}
static void flush(void) {
  line[used++] = '\n';
  sys(NR_write, 1, (u64) line, used, 0, 0, 0);
  used = 0;
}

static i64 futex(u32 *word, int op, u32 value, void *timeout) { return sys(NR_futex, (u64) word, (u64) op, value, (u64) timeout, 0, 0); }

// A mutex of three states: 0 free, 1 held, 2 held with waiters.
static void lock(u32 *m) {
  u32 seen = 0;
  if (__atomic_compare_exchange_n(m, &seen, 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return;
  if (seen != 2) seen = __atomic_exchange_n(m, 2, __ATOMIC_ACQUIRE);
  while (seen != 0) {
    futex(m, FUTEX_WAIT | FUTEX_PRIVATE, 2, 0);
    seen = __atomic_exchange_n(m, 2, __ATOMIC_ACQUIRE);
  }
}
static void unlock(u32 *m) {
  if (__atomic_fetch_sub(m, 1, __ATOMIC_RELEASE) != 1) {
    __atomic_store_n(m, 0, __ATOMIC_RELEASE);
    futex(m, FUTEX_WAKE | FUTEX_PRIVATE, 1, 0);
  }
}

enum { THREADS = 4, ROUNDS = 20000 };
struct thread {
  u64 id;          // the thread pointer points here
  u32 tid;         // set by clone, cleared and woken by the exit
  u64 seen_id;
};
static struct thread threads[THREADS];
static char stacks[THREADS][65536] __attribute__((aligned(16)));

static long spawn(int i, void (*fn)(void *)) {
  threads[i].id = (u64) i + 1;
  return thread_start(THREAD_FLAGS, stacks[i] + sizeof stacks[i], &threads[i].tid, &threads[i], &threads[i].tid, fn, &threads[i]);
}
static void join(int i) {
  u32 tid;
  while ((tid = __atomic_load_n(&threads[i].tid, __ATOMIC_ACQUIRE)) != 0) futex(&threads[i].tid, FUTEX_WAIT, tid, 0);
}
static struct thread *self(void) {
  u64 tp;
  __asm__("mrs %0, tpidr_el0" : "=r"(tp));
  return (struct thread *) tp;
}

static u32 mutex;
static volatile u64 counter;
static void count(void *arg) {
  (void) arg;
  for (int i = 0; i < ROUNDS; i++) {
    lock(&mutex);
    u64 v = counter;
    if ((i & 255) == 0) sys(NR_sched_yield, 0, 0, 0, 0, 0, 0);   // the others find the mutex held and wait
    counter = v + 1;
    unlock(&mutex);
  }
  self()->seen_id = self()->id;
}

static u32 turn;
static char order[64];
static u32 order_used;
static void take_turns(void *arg) {
  const u32 me = (u32) ((struct thread *) arg)->id - 1;
  for (int i = 0; i < 8; i++) {
    u32 now;
    while ((now = __atomic_load_n(&turn, __ATOMIC_ACQUIRE)) != me) futex(&turn, FUTEX_WAIT, now, 0);
    order[order_used++] = (char) ('a' + me);
    __atomic_store_n(&turn, 1 - me, __ATOMIC_RELEASE);
    futex(&turn, FUTEX_WAKE, 1, 0);
  }
}

// What the last handler saw.
static volatile u64 seen_signal, seen_code, seen_addr, seen_far, seen_esr, seen_write, seen_sp, seen_tid;
static char alt_stack[16384] __attribute__((aligned(16)));

// A handler that skips the faulting instruction. uc is the ucontext: the fault address at 176, pc at 440, the records of the reserved area from 464.
static void on_fault(int sig, void *info, void *uc) {
  u64 *context = uc;
  seen_signal = (u64) sig;
  seen_code = ((u32 *) info)[2];
  seen_addr = ((u64 *) info)[2];
  seen_far = context[22];
  seen_esr = seen_write = 0;
  for (u64 at = 464; at < 464 + 4096 - 16;) {
    const u32 magic = *(u32 *) ((char *) uc + at), size = *(u32 *) ((char *) uc + at + 4);
    if (magic == 0 || size < 16) break;
    if (magic == ESR_MAGIC) {
      seen_esr = 1;
      seen_write = *(u64 *) ((char *) uc + at + 8) >> 6 & 1;
    }
    at += size;
  }
  seen_sp = (u64) &context;
  seen_tid = (u64) sys(NR_gettid, 0, 0, 0, 0, 0, 0);
  context[55] += 4;
}
static u32 signalled, never;
static void on_signal(int sig) {
  seen_signal = (u64) sig;
  seen_tid = (u64) sys(NR_gettid, 0, 0, 0, 0, 0, 0);
  signalled = 1;
}

static void handle(int sig, void *handler, u64 flags) {
  u64 action[4] = {(u64) handler, flags | SA_RESTORER, (u64) restorer, 0};
  sys(NR_rt_sigaction, (u64) sig, (u64) action, 0, 8, 0, 0);
}

static volatile u64 nowhere = 8;
static void store_to(u64 addr) { *(volatile u32 *) addr = 1; }
static int on_alt_stack(void) { return seen_sp >= (u64) alt_stack && seen_sp < (u64) alt_stack + sizeof alt_stack; }

static void fault_in_thread(void *arg) {
  (void) arg;
  store_to(nowhere + 8);
}
// The handler ends the wait with EINTR, or the wait finds the word already changed (EAGAIN) when the signal came first.
static i64 wait_result;
static void wait_for_signal(void *arg) {
  (void) arg;
  wait_result = futex(&signalled, FUTEX_WAIT, 0, 0);
}
static void crash(void *arg) {
  (void) arg;
  store_to(nowhere);
}
static void wait_forever(void *arg) {
  (void) arg;
  futex(&never, FUTEX_WAIT, 0, 0);
}
// A wait for no descriptor and no time: the call runs again at every turn of its thread, and nothing ends it.
static void poll_forever(void *arg) {
  (void) arg;
  sys(NR_ppoll, 0, 0, 0, 0, 8, 0);
}

// Arithmetic that touches no shared memory until its end: a linear congruential sequence, summed. tests/unit/linux/workers.cpp holds the sums.
enum { COMPUTE_ROUNDS = 28000000 };
static void compute(void *arg) {
  struct thread *t = arg;
  u64 x = t->id, sum = 0;
  for (u64 i = 0; i < COMPUTE_ROUNDS; i++) {
    x = x * 6364136223846793005ul + 1442695040888963407ul;
    sum += x >> 33;
  }
  t->seen_id = sum;
}

// Mostly private arithmetic, with a short hold of the shared mutex every MIXED_ROUNDS rounds and a write of one byte to standard error every
// MIXED_WRITE holds: the shape of a program whose threads share little.
enum { MIXED_HOLDS = 5000, MIXED_ROUNDS = 1000, MIXED_WRITE = 64 };
static void mixed(void *arg) {
  struct thread *t = arg;
  u64 x = t->id, sum = 0;
  for (u64 h = 0; h < MIXED_HOLDS; h++) {
    for (u64 i = 0; i < MIXED_ROUNDS; i++) {
      x = x * 6364136223846793005ul + 1442695040888963407ul;
      sum += x >> 33;
    }
    lock(&mutex);
    counter = counter + 1;
    unlock(&mutex);
    if (h % MIXED_WRITE == 0) sys(NR_write, 2, (u64) ".", 1, 0, 0, 0);
  }
  t->seen_id = sum;
}

static void count_part(void) {
  for (int i = 0; i < THREADS; i++) spawn(i, count);
  for (int i = 0; i < THREADS; i++) join(i);
  text("counter ");
  number((i64) counter);
  text(" ids");
  for (int i = 0; i < THREADS; i++) text(" "), number((i64) threads[i].seen_id);
  flush();
}

static int same(const char *a, const char *b) {
  while (*a && *a == *b) a++, b++;
  return *a == *b;
}

static int run(u64 argc, char **argv) {
  if (argc > 1 && same(argv[1], "crash")) {
    spawn(0, crash);
    join(0);
    return 1;
  }
  if (argc > 1 && same(argv[1], "deadlock")) {
    spawn(0, wait_forever);
    join(0);
    return 1;
  }
  if (argc > 1 && same(argv[1], "stuck")) {
    spawn(0, poll_forever);
    spawn(1, poll_forever);
    poll_forever(0);
    return 1;
  }
  if (argc > 1 && same(argv[1], "count")) {
    count_part();
    return 0;
  }
  if (argc > 1 && same(argv[1], "mixed")) {
    for (int i = 0; i < THREADS; i++) spawn(i, mixed);
    for (int i = 0; i < THREADS; i++) join(i);
    text("mixed ");
    number((i64) counter);
    for (int i = 0; i < THREADS; i++) text(" "), number((i64) threads[i].seen_id);
    flush();
    return 0;
  }
  if (argc > 1 && same(argv[1], "compute")) {
    for (int i = 0; i < THREADS; i++) spawn(i, compute);
    for (int i = 0; i < THREADS; i++) join(i);
    text("compute");
    for (int i = 0; i < THREADS; i++) text(" "), number((i64) threads[i].seen_id);
    // The CPU time of the process (CLOCK_PROCESS_CPUTIME_ID), which the layer counts by the host's clock.
    i64 cpu[2] = {0, 0};
    sys(NR_clock_gettime, 2, (u64) cpu, 0, 0, 0, 0);
    text(" cpu ");
    number(cpu[0] * 1000000000 + cpu[1]);
    flush();
    return 0;
  }

  count_part();

  spawn(0, take_turns);
  spawn(1, take_turns);
  join(0);
  join(1);
  text("turns ");
  text(order);
  flush();

  u64 stack[3] = {(u64) alt_stack, 0, sizeof alt_stack};
  sys(NR_sigaltstack, (u64) stack, 0, 0, 0, 0, 0);
  handle(SIGSEGV, on_fault, SA_SIGINFO | SA_ONSTACK);
  store_to(nowhere);
  text("segv signal ");
  number((i64) seen_signal);
  text(" code ");
  number((i64) seen_code);
  text(" addr ");
  number((i64) seen_addr);
  text(" far ");
  number((i64) seen_far);
  text(" esr ");
  number((i64) seen_esr);
  text(" write ");
  number((i64) seen_write);
  text(" altstack ");
  number(on_alt_stack());
  flush();

  const long tid = spawn(0, fault_in_thread);
  join(0);
  text("thread segv addr ");
  number((i64) seen_addr);
  text(" in thread ");
  number(seen_tid == (u64) tid);
  text(" altstack ");                 // the alternate stack belongs to the first thread
  number(on_alt_stack());
  flush();

  handle(SIGUSR1, on_signal, 0);
  const long waiter = spawn(0, wait_for_signal);
  sys(NR_sched_yield, 0, 0, 0, 0, 0, 0);
  sys(NR_tgkill, (u64) sys(NR_getpid, 0, 0, 0, 0, 0, 0), (u64) waiter, SIGUSR1, 0, 0, 0);
  join(0);
  text("usr1 signal ");
  number((i64) seen_signal);
  text(" in thread ");
  number(seen_tid == (u64) waiter);
  text(" interrupted ");
  number(wait_result == -4 || wait_result == -11);
  flush();

  handle(SIGTRAP, on_fault, SA_SIGINFO);
  handle(SIGILL, on_fault, SA_SIGINFO);
  __asm__ volatile("brk #1");
  text("trap signal ");
  number((i64) seen_signal);
  text(" code ");
  number((i64) seen_code);
  flush();
  __asm__ volatile(".inst 0x00000000");
  text("ill signal ");
  number((i64) seen_signal);
  text(" code ");
  number((i64) seen_code);
  flush();

  u64 short_time[2] = {0, 2000000};
  text("timeout ");
  number(futex(&never, FUTEX_WAIT, 0, short_time));
  text(" sleep ");
  number(sys(NR_nanosleep, (u64) short_time, 0, 0, 0, 0, 0));
  flush();
  return 0;
}

void start(u64 *sp) {
  sys(NR_exit_group, (u64) run(sp[0], (char **) (sp + 1)), 0, 0, 0, 0, 0);
  for (;;) {}
}

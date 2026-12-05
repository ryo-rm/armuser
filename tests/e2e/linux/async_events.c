// The calls of the group async_events (timers and the sources of events), as the kernel answers them. This program holds the cases of
// crates/linux/src/calls/async_events.rs and timers_state.rs. Times are shown as relations, never as values, so that two runs print the same.
#include "sys.h"

enum { CLOCK_MONOTONIC = 1, ITIMER_REAL = 0, ITIMER_VIRTUAL = 1, ITIMER_PROF = 2, SIGVTALRM = 26, SIGPROF = 27 };

struct itimerval {
  long interval_sec, interval_usec, value_sec, value_usec;
};
static struct itimerval tv(long interval_ms, long value_ms) {
  struct itimerval t = { interval_ms / 1000, interval_ms % 1000 * 1000, value_ms / 1000, value_ms % 1000 * 1000 };
  return t;
}
static long value_us(const struct itimerval *t) { return t->value_sec * 1000000 + t->value_usec; }
// What the handlers saw: how many signals, which, and the siginfo of the first.
static volatile int hits, order[8];
static volatile int first_signo, first_code, first_pid, first_uid;
static void on_timer(int sig, void *info, void *ctx) {
  (void)ctx;
  const int *w = (const int *)info;
  if (hits == 0) {
    first_signo = w[0];
    first_code = w[2];
    first_pid = w[4];
    first_uid = w[5];
  }
  if (hits < 8) order[hits] = sig;
  hits++;
}
// Computes for a while with no system call (a call is system time, which ITIMER_VIRTUAL does not count): the program reads the counter of the
// processor, which a program may read at EL0, until it has run for ns nanoseconds or n signals have arrived.
static u64 counter(void) {
  u64 v;
  __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v));
  return v;
}
static u64 frequency(void) {
  u64 v;
  __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(v));
  return v;
}
static void compute(long ns) {
  const u64 until = counter() + (u64)ns * (frequency() / 1000000) / 1000;
  while (counter() < until) {
  }
}
// Waits at most two seconds of that time for n signals; returns the signals that came.
static int spin_for(int n) {
  const u64 until = counter() + 2 * frequency();
  while (hits < n && counter() < until) {
  }
  return hits;
}
// Each handler blocks the other signal, so that order[] is the order of delivery: two signals that are pending at once are delivered lowest first, and
// the handler of the second would otherwise run on top of the first's before it has written anything.
static void arm_handlers(void) {
  const u64 both = 1ull << (SIGVTALRM - 1) | 1ull << (SIGPROF - 1);
  sigaction(SIGVTALRM, on_timer, SA_SIGINFO, both);
  sigaction(SIGPROF, on_timer, SA_SIGINFO, both);
}
static void show_timer(const char *what, const struct itimerval *t) {
  label(what);
  num(t->interval_sec);
  say(" ");
  num(t->interval_usec);
  say(" ");
  num(t->value_sec);
  say(" ");
  num(t->value_usec);
  end();
}

// ITIMER_VIRTUAL and ITIMER_PROF count the time the process computes: a spin is signalled after the time asked for, a sleep is not.
static void cpu_timers(void) {
  arm_handlers();
  for (int which = ITIMER_VIRTUAL; which <= ITIMER_PROF; which++) {
    const char *name = which == ITIMER_PROF ? "PROF" : "VIRTUAL";
    const int sig = which == ITIMER_PROF ? SIGPROF : SIGVTALRM;
    struct itimerval cur = { 9, 9, 9, 9 }, old = { 9, 9, 9, 9 }, set = tv(0, 40);
    hits = 0;
    show("getitimer unarmed", sys(NR_getitimer, which, &cur));
    show_timer(name, &cur);
    show("setitimer 40 ms", sys(NR_setitimer, which, &set, &old));
    show_timer("the old value", &old);
    sys(NR_getitimer, which, &cur);
    yes("the value is at most 40 ms, to a tick, and not 0", value_us(&cur) > 0 && value_us(&cur) <= 50000);
    yes("the interval is 0", cur.interval_sec == 0 && cur.interval_usec == 0);
    yes("a spin is signalled", spin_for(1) == 1);
    yes("by the signal of the timer", first_signo == sig && order[0] == sig);
    show_hex("si_code", (u64)first_code);
    show("si_pid", first_pid);
    show("si_uid", first_uid);
    sys(NR_getitimer, which, &cur);
    show_timer("after the signal of a timer without an interval", &cur);

    hits = 0;
    set = tv(0, 100);
    sys(NR_setitimer, which, &set, 0);
    sleep_ms(300);
    yes("a sleep is not signalled", hits == 0);
    sys(NR_getitimer, which, &cur);
    yes("a sleep leaves most of the time", value_us(&cur) > 50000 && value_us(&cur) <= 110000);
    set = tv(0, 0);
    sys(NR_setitimer, which, &set, &old);
    yes("the old value of a cancelled timer is what was left", value_us(&old) > 50000 && value_us(&old) <= 110000);

    set = tv(0, 1000);
    sys(NR_setitimer, which, &set, 0);
    sys(NR_getitimer, which, &cur);
    const long before = value_us(&cur);
    compute(30000000L);
    sys(NR_getitimer, which, &cur);
    yes("the time left falls while the process computes", value_us(&cur) < before);
    set = tv(0, 0);
    sys(NR_setitimer, which, &set, 0);

    hits = 0;
    set = tv(20, 20);
    sys(NR_setitimer, which, &set, 0);
    yes("a timer with an interval signals again and again", spin_for(3) >= 3);
    sys(NR_getitimer, which, &cur);
    show("the interval is kept", cur.interval_sec * 1000000 + cur.interval_usec);
    yes("and the timer stays armed", value_us(&cur) > 0 && value_us(&cur) <= 30000);
    set = tv(0, 0);
    sys(NR_setitimer, which, &set, 0);

    set = tv(0, 1000);
    sys(NR_setitimer, which, &set, 0);
    const long child = fork();
    if (child == 0) {
      sys(NR_getitimer, which, &cur);
      show_timer("a child's timer", &cur);
      quit(0);
    }
    sys(NR_wait4, child, 0, 0, 0);
    set = tv(0, 0);
    sys(NR_setitimer, which, &set, 0);
    show("setitimer with no new value", sys(NR_setitimer, which, 0, &old));
  }
  struct itimerval bad = tv(0, 0);
  show("getitimer of a timer that does not exist", sys(NR_getitimer, 3, &bad));
  show("setitimer of a timer that does not exist", sys(NR_setitimer, 3, &bad, 0));
  for (int which = ITIMER_VIRTUAL; which <= ITIMER_PROF; which++) {
    bad.value_usec = 1000000;
    show("a microsecond count of a million", sys(NR_setitimer, which, &bad, 0));
    bad.value_usec = 0;
    bad.interval_usec = -1;
    show("a negative microsecond count", sys(NR_setitimer, which, &bad, 0));
    bad.interval_usec = 0;
    bad.value_sec = -1;
    show("a negative second count", sys(NR_setitimer, which, &bad, 0));
    show("a new value outside the address space", sys(NR_setitimer, which, 8, 0));
    bad.value_sec = 0;
    show("an old value outside the address space", sys(NR_setitimer, which, &bad, 8));
  }
  // Two timers at once: each counts the same time and the shorter one comes first. The gap is far longer than one stretch of computing that a
  // busy host may count at once, after which both would be due together.
  hits = 0;
  struct itimerval a = tv(0, 300), b = tv(0, 30);
  sys(NR_setitimer, ITIMER_PROF, &a, 0);
  sys(NR_setitimer, ITIMER_VIRTUAL, &b, 0);
  yes("both timers signal", spin_for(2) == 2);
  yes("the shorter first", order[0] == SIGVTALRM && order[1] == SIGPROF);
}

// What a clock id names. It is an int: the numbers of the kernel's table that name no clock, the numbers past it, and a negative number that names
// a clock behind a descriptor are refused, and a negative number that names the CPU time of the caller is a clock.
static void clock_ids(void) {
  enum { NR_clock_nanosleep_ = 115 };
  struct timespec t = { -1, -1 }, none = { 0, 0 };
  show("clock_gettime of clock 10", sys(NR_clock_gettime, 10, &t));
  show("clock_gettime of clock 12", sys(NR_clock_gettime, 12, &t));
  show("clock_gettime of clock 15", sys(NR_clock_gettime, 15, &t));
  show("clock_gettime of clock 16", sys(NR_clock_gettime, 16, &t));
  show("clock_gettime of the monotonic clock with bits above the int", sys(NR_clock_gettime, (1ul << 32) | CLOCK_MONOTONIC, &t));
  show("clock_gettime of clock -1, a clock behind descriptor 0", sys(NR_clock_gettime, -1, &t));
  // The ids clock_getcpuclockid and pthread_getcpuclockid make: the number inverted and shifted by 3, with 2 for a process and 6 for a thread.
  u64 self = (u64)sys(NR_getpid), thread = (u64)sys(NR_gettid);
  show("clock_gettime of the CPU time of process 0, the caller", sys(NR_clock_gettime, (~0ul << 3) | 2, &t));
  show("clock_gettime of the CPU time of the caller by its number", sys(NR_clock_gettime, (~self << 3) | 2, &t));
  show("clock_gettime of the CPU time of the calling thread by its number", sys(NR_clock_gettime, (~thread << 3) | 6, &t));
  show("clock_gettime of the CPU time of a thread that does not exist", sys(NR_clock_gettime, (~99999ul << 3) | 6, &t));
  show("clock_getres of clock 10", sys(NR_clock_getres, 10, &t));
  t.sec = t.nsec = -1;
  show("clock_getres of the CPU time of the caller", sys(NR_clock_getres, (~0ul << 3) | 2, &t));
  yes("it counts nanoseconds", t.sec == 0 && t.nsec == 1);
  show("clock_nanosleep on clock 13", sys(NR_clock_nanosleep_, 13, 0, &none, 0));
  // The clocks a sleep takes are the ones of the kernel's own timers: the raw and the coarse clocks are not among them, and the clock of the CPU time of
  // a thread is none that any call takes for a sleep.
  show("clock_nanosleep on CLOCK_THREAD_CPUTIME_ID", sys(NR_clock_nanosleep_, 3, 0, &none, 0));
  show("clock_nanosleep on CLOCK_MONOTONIC_RAW", sys(NR_clock_nanosleep_, 4, 0, &none, 0));
  show("clock_nanosleep on CLOCK_REALTIME_COARSE", sys(NR_clock_nanosleep_, 5, 0, &none, 0));
  show("clock_nanosleep on CLOCK_MONOTONIC_COARSE", sys(NR_clock_nanosleep_, 6, 0, &none, 0));
  show("clock_nanosleep on CLOCK_BOOTTIME", sys(NR_clock_nanosleep_, 7, 0, &none, 0));
  show("clock_nanosleep on CLOCK_MONOTONIC_RAW until a time that has passed", sys(NR_clock_nanosleep_, 4, 1, &none, 0));
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  struct timespec res = { -1, -1 };
  show("clock_getres of the monotonic clock", sys(NR_clock_getres, CLOCK_MONOTONIC, &res));
  cpu_timers();
  clock_ids();
  return 0;
}

#include "worker.h"

enum { NR_rt_tgsigqueueinfo = 240, SIGNAL = 40, SENDS = 40 };
struct info { int signo, err, code, pad, pid, uid; u64 value, rest[12]; };

static void handler(int sig, struct info *info, void *context) {
  struct thread *t = current();
  check(sig == SIGNAL && info->signo == sig && info->value / 1000 == t->id);
  __atomic_add_fetch(&t->handled, 1, __ATOMIC_RELEASE);
}

static void body(struct thread *t) {
  struct info info = { .signo = SIGNAL, .code = -1, .pid = (int)sys(NR_getpid) };
  for (u32 n = 0; n < SENDS; n++) {
    u32 to = (t->id + n) % THREADS;
    info.value = to * 1000 + n;
    long r;
    while ((r = sys(NR_rt_tgsigqueueinfo, info.pid, threads[to].tid, SIGNAL, &info)) == -11) sys(NR_sched_yield);
    check(r == 0);
    if (n % 3 == 0) check(sys(NR_getppid) >= 0);
    if (n % 3 == 1) sys(NR_sched_yield);
  }
  // Each round reaches each thread once.
  while (load(&t->handled) < SENDS) sys(NR_sched_yield);
  u64 mask = 1;
  check(sys(NR_rt_sigprocmask, 0, 0, &mask, 8) == 0 && mask == 0);
}

int main(int argc, char **argv, char **envp) {
  action(SIGNAL, handler, SA_SIGINFO);
  spawn();
  join_all();
  for (int i = 0; i < THREADS; i++) check(load(&threads[i].handled) == SENDS);
  yes("each thread returned from every queued signal with its mask restored", 1);
  return 0;
}

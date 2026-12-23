// What a program sees of a signal sent by a process outside its pid namespace: the call it was waiting in, the handler's siginfo and masks, and whether
// the call was restarted. A table of eleven waits, each with a handler for SIGUSR1 (with or without SA_RESTART) and one for SIGUSR2, which ends a wait that a
// handler left restarted, and one more that is sent to the thread (tgkill). Which calls restart follows signal(7); a kernel that disagrees ends the sender with
// a message, as it reads 'c' before a call and 'h' from a handler and stops at any other byte.
// The subject runs a wait, writes one byte to the cue pipe before it and one in each handler; the sender sends a signal after the cue.
// Without an argument the program is the sender P: it unshares its pid namespace, forks an init A that only waits so that the namespace lives and forks the subject B (pid 2
// there), so B's handler sees a sender that is outside its namespace: si_pid 0 and si_uid 0. P reads /proc/PID/stat until B sleeps (the cue excludes the
// sleep of an earlier call); that polling is only here, in the one-off recording. If unshare fails the program exits non-zero: there is no fallback.
// With the argument "outside" the program is the subject itself and nothing reads its cue pipe: the embedder of the layer sends the same signals in the same
// order, one at each step that returns a wait.
#include "sys.h"

enum {
  NR_unshare = 97, NR_rt_sigsuspend = 133, NR_tgkill = 131,
  CLONE_NEWPID = 0x20000000, SIG_SETMASK = 2, LONG_WAIT_SECONDS = 1000,
};
enum call { READ, WAIT4, FUTEX, FUTEX_TIMED, PPOLL, NANOSLEEP, SIGSUSPEND };
struct scenario {
  const char *name;
  enum call call;
  u64 flags;     // those of the handler for SIGUSR1
  int signals;   // sent: two where the call restarts after the first
  int to_thread; // sent with tgkill, so that the handler sees SI_TKILL, and not with kill
};
static const struct scenario scenarios[] = {
  { "read", READ, SA_RESTART, 2, 0 },
  { "read without SA_RESTART", READ, 0, 1, 0 },
  { "wait4", WAIT4, SA_RESTART, 2, 0 },
  { "wait4 without SA_RESTART", WAIT4, 0, 1, 0 },
  { "futex", FUTEX, SA_RESTART, 2, 0 },
  { "futex without SA_RESTART", FUTEX, 0, 1, 0 },
  { "futex with a timeout", FUTEX_TIMED, SA_RESTART, 1, 0 },
  { "ppoll", PPOLL, SA_RESTART, 1, 0 },
  { "nanosleep", NANOSLEEP, SA_RESTART, 1, 0 },
  { "rt_sigsuspend", SIGSUSPEND, SA_RESTART, 1, 0 },
  { "read from tgkill", READ, 0, 1, 1 },
};
enum { SCENARIOS = sizeof scenarios / sizeof scenarios[0] };
// ppoll and rt_sigsuspend take the signal while it is blocked and the call unblocks it, so that it needs no sleeping subject.
static int sleeps_first(enum call c) { return c != PPOLL && c != SIGSUSPEND; }

struct seen {
  int signo, code, pid, uid;
  u64 mask, pending;
};
static struct seen seen[4];
static volatile int count;
static int cue_write;

static void handler(int signo, u8 *info, void *context) {
  struct seen *s = &seen[count];
  s->signo = signo;
  s->code = *(int *)(info + 8);
  s->pid = *(int *)(info + 16);
  s->uid = *(int *)(info + 20);
  sys(NR_rt_sigprocmask, 0, 0, &s->mask, 8);
  sys(NR_rt_sigpending, &s->pending, 8);
  count++;
  sys(NR_write, cue_write, "h", 1);
}

static void cue(void) { sys(NR_write, cue_write, "c", 1); }

static void show_seen(const char *name) {
  for (int i = 0; i < count; i++) {
    say(name);
    say(" handler ");
    num(i + 1);
    say(" = signo ");
    num(seen[i].signo);
    say(" code ");
    num(seen[i].code);
    say(" pid ");
    num(seen[i].pid);
    say(" uid ");
    num(seen[i].uid);
    say(" mask ");
    hex(seen[i].mask);
    say(" pending ");
    hex(seen[i].pending);
    end();
  }
}

static void run_scenario(const struct scenario *s, int hold_read, u32 *word) {
  const u64 both = bit(SIGUSR1) | bit(SIGUSR2), none = 0;
  struct timespec long_wait = { LONG_WAIT_SECONDS, 0 }, rem = { 0, 0 };
  char byte;
  long r = 0;
  count = 0;
  sigaction(SIGUSR1, handler, SA_SIGINFO | s->flags, 0);
  sigaction(SIGUSR2, handler, SA_SIGINFO, 0);
  if (!sleeps_first(s->call)) sys(NR_rt_sigprocmask, SIG_SETMASK, &both, 0, 8);
  cue();
  switch (s->call) {
    case READ: r = sys(NR_read, hold_read, &byte, 1); break;
    case WAIT4: r = sys(NR_wait4, -1, 0, 0, 0); break;
    case FUTEX: r = sys(NR_futex, word, FUTEX_WAIT, 0, 0); break;
    case FUTEX_TIMED: r = sys(NR_futex, word, FUTEX_WAIT, 0, &long_wait); break;
    case PPOLL: r = sys(NR_ppoll, 0, 0, &long_wait, &none, 8); break;
    case NANOSLEEP: r = sys(NR_nanosleep, &long_wait, &rem); break;
    case SIGSUSPEND: r = sys(NR_rt_sigsuspend, &none, 8); break;
  }
  say(s->name);
  say(" call = ");
  result(r);
  end();
  show_seen(s->name);
  if (s->call == NANOSLEEP) {
    say(s->name);
    say(" time left = ");
    say(rem.sec > 0 ? "yes" : "no");
    end();
  }
  u64 mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &mask, 8);
  say(s->name);
  say(" mask after = ");
  hex(mask);
  end();
  sys(NR_rt_sigprocmask, SIG_SETMASK, &none, 0, 8);
}

// The subject: a child blocks reading a pipe that the subject holds, so that wait4 has a child to wait for and no read of the pipe ends.
static void subject(void) {
  static u32 word;
  int hold[2];
  sys(NR_pipe2, hold, 0);
  long child = fork();
  if (child == 0) {
    char byte;
    sys(NR_read, hold[0], &byte, 1);
    quit(0);
  }
  for (int i = 0; i < SCENARIOS; i++) run_scenario(&scenarios[i], hold[0], &word);
  sys(NR_kill, child, SIGKILL);
  while (sys(NR_wait4, child, 0, 0, 0) == -4) {}
}

static int fail(const char *why) {
  say(why);
  end();
  return 1;
}

// The state letter of /proc/PID/stat after the name of the process, "" if the process is gone.
static char state_of(long pid) {
  char path[32] = "/proc/", text[256];
  u64 n = 6;
  char digit[20];
  int d = 0;
  for (long v = pid; v; v /= 10) digit[d++] = (char)('0' + v % 10);
  while (d) path[n++] = digit[--d];
  for (const char *tail = "/stat"; *tail; tail++) path[n++] = *tail;
  path[n] = 0;
  long fd = sys(NR_openat, AT_FDCWD, path, 0);
  if (fd < 0) return 0;
  long got = sys(NR_read, fd, text, sizeof text - 1);
  sys(NR_close, fd);
  for (long i = got - 1; i > 0; i--) {
    if (text[i] == ')') return text[i + 2];
  }
  return 0;
}

static int wait_until_asleep(long pid) {
  for (;;) {
    char s = state_of(pid);
    if (s == 'S') return 1;
    if (s == 0 || s == 'Z') return 0;
    sleep_ms(1);
  }
}

static int cue_is(int fd, char want) {
  char byte;
  return sys(NR_read, fd, &byte, 1) == 1 && byte == want;
}

static int sender(void) {
  int cue_pipe[2];
  sys(NR_pipe2, cue_pipe, 0);
  if (sys(NR_unshare, CLONE_NEWPID) < 0) return fail("unshare of the pid namespace failed");
  long init = fork();
  if (init == 0) {
    sys(NR_close, cue_pipe[0]);
    sys(NR_close, cue_pipe[1]);
    for (;;) sys(NR_ppoll, 0, 0, 0, 0, 0);
  }
  long subject_pid = fork();
  if (subject_pid == 0) {
    cue_write = cue_pipe[1];
    subject();
    quit(0);
  }
  sys(NR_close, cue_pipe[1]);
  int ok = 1;
  for (int i = 0; ok && i < SCENARIOS; i++) {
    ok = cue_is(cue_pipe[0], 'c');
    for (int k = 0; ok && k < scenarios[i].signals; k++) {
      long sig = k == 0 ? SIGUSR1 : SIGUSR2;
      ok = !sleeps_first(scenarios[i].call) || wait_until_asleep(subject_pid);
      ok = ok && (scenarios[i].to_thread ? sys(NR_tgkill, subject_pid, subject_pid, sig) : sys(NR_kill, subject_pid, sig)) == 0;
      ok = ok && cue_is(cue_pipe[0], 'h');
    }
  }
  int status = 0;
  sys(NR_wait4, subject_pid, &status, 0, 0);
  sys(NR_kill, init, SIGKILL);
  sys(NR_wait4, init, 0, 0, 0);
  return ok && status == 0 ? 0 : fail("the subject did not end");
}

int main(int argc, char **argv, char **envp) {
  int pipe_[2];
  if (argc > 1 && same(argv[1], "outside")) {
    sys(NR_pipe2, pipe_, 0);
    cue_write = pipe_[1];
    subject();
    return 0;
  }
  return sender();
}

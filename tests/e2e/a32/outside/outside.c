// A 32-bit Arm program that blocks in read(0) and takes a signal sent from outside. argv[1] picks the case:
//   info     handler with SA_SIGINFO and SA_RESTORER, no SA_RESTART
//   plain    handler without SA_SIGINFO and without SA_RESTORER
//   restart  handler with SA_SIGINFO, SA_RESTORER and SA_RESTART
//   bare     handler with SA_SIGINFO and no SA_RESTORER
//   term     no handler
//   self     handler with SA_SIGINFO; the program sends the signal to itself before it reads and the handler prints the sender
//   masks    no read: ppoll_time64, pselect6_time64 and epoll_pwait2 with a zero timeout and a mask that unblocks a pending SIGUSR1
//   table    a table of waits, each with a handler for SIGUSR1 and one for SIGUSR2, as tests/e2e/linux/sigoutside.c has for 64-bit; it prints what each wait and handler saw
//   sender MODE   the program that records a mode on a kernel: it unshares its pid namespace, forks an init that only waits and forks the subject (the mode),
//            so that the subject's handler sees a sender outside its namespace; it sends the signals of the mode after the cues that the subject writes to a pipe,
//            and ends with the line "exit STATUS" or "signal NUMBER" of the subject. MODE is one of the modes above but masks and self, or tkill (info with tgkill).
//            It reads /proc/PID/stat until the subject sleeps, which only the recording does. If unshare fails the program exits non-zero: there is no fallback.
//            Without sender the cues go nowhere and the embedder sends the same signals in the same order.
// The sender of the other cases is outside the pid namespace of the guest (pid_namespaces(7)), which Linux shows as pid 0 and uid 0.
// The same source is built for ARM and for Thumb state.
typedef unsigned word;

#define SA_SIGINFO 0x4u
#define SA_RESTORER 0x04000000u
#define SA_RESTART 0x10000000u
#define SIGUSR1 10

static inline int call(word nr, word a, word b, word c, word d) {
  register word r0 asm("r0") = a;
  register word r1 asm("r1") = b;
  register word r2 asm("r2") = c;
  register word r3 asm("r3") = d;
  register word r7 asm("r7") = nr;
  asm volatile("svc 0" : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3), "r"(r7) : "memory", "cc");
  return (int)r0;
}

// The two addresses are the svc of the read and the instruction after it.
extern const word svc_marks[2];

__attribute__((noinline)) static int read_one(char *buf) {
  register word r0 asm("r0") = 0;
  register word r1 asm("r1") = (word)buf;
  register word r2 asm("r2") = 1;
  register word r7 asm("r7") = 3;
  asm volatile("1: svc 0\n"
               "2:\n"
               ".pushsection .data\n.balign 4\n.globl svc_marks\nsvc_marks:\n.word 1b\n.word 2b\n.popsection"
               : "+r"(r0) : "r"(r1), "r"(r2), "r"(r7) : "memory", "cc");
  return (int)r0;
}

static inline int call6(word nr, word a, word b, word c, word d, word e, word f) {
  register word r0 asm("r0") = a;
  register word r1 asm("r1") = b;
  register word r2 asm("r2") = c;
  register word r3 asm("r3") = d;
  register word r4 asm("r4") = e;
  register word r5 asm("r5") = f;
  register word r7 asm("r7") = nr;
  asm volatile("svc 0" : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3), "r"(r4), "r"(r5), "r"(r7) : "memory", "cc");
  return (int)r0;
}

static char *put_text(char *p, const char *s) {
  while (*s) *p++ = *s++;
  return p;
}

static char *put_number(char *p, int v) {
  char digits[12];
  unsigned n = v < 0 ? 0u - (unsigned)v : (unsigned)v;
  int count = 0;
  do { digits[count++] = (char)('0' + n % 10); n /= 10; } while (n);
  if (v < 0) *p++ = '-';
  while (count) *p++ = digits[--count];
  return p;
}

static void write_line(const char *begin, const char *end) { call(4, 1, (word)begin, (word)(end - begin), 0); }

// The write end of the pipe that tells a sender in another process where the program is: 'c' before a wait and 'h' from a handler.
static int cue_fd = -1;

static void cue(char byte) {
  if (cue_fd >= 0) call(4, (word)cue_fd, (word)&byte, 1, 0);
}

static void say(const char *text) {
  char line[96];
  char *end = put_text(line, text);
  write_line(line, end);
}

static void plain_handler(int sig) {
  char line[96];
  char *p = put_text(line, "handler sig=");
  p = put_number(p, sig);
  p = put_text(p, "\n");
  write_line(line, p);
  cue('h');
}

// A ucontext has the interrupted pc at word 23 and the cpsr at word 24; a siginfo has si_signo, si_code, si_pid and si_uid at bytes 0, 8, 12 and 16.
static void info_handler(int sig, const word *info, const word *uc) {
  char line[96];
  char *p = put_text(line, "handler sig=");
  p = put_number(p, sig);
  p = put_text(p, " code=");
  p = put_number(p, (int)info[2]);
  p = put_text(p, " pid=");
  p = put_number(p, (int)info[3]);
  p = put_text(p, " uid=");
  p = put_number(p, (int)info[4]);
  p = put_text(p, " thumb=");
  p = put_number(p, (int)((uc[24] >> 5) & 1));
  p = put_text(p, " pc=svc+");
  p = put_number(p, (int)(uc[23] - (svc_marks[0] & ~1u)));
  p = put_text(p, "\n");
  write_line(line, p);
  cue('h');
}

static void self_handler(int sig, const word *info, const word *uc) {
  (void)uc;
  char line[96];
  char *p = put_text(line, "self sig=");
  p = put_number(p, sig);
  p = put_text(p, " code=");
  p = put_number(p, (int)info[2]);
  p = put_text(p, " pid=");
  p = put_number(p, (int)info[3]);
  p = put_text(p, " uid=");
  p = put_number(p, (int)info[4]);
  p = put_text(p, "\n");
  write_line(line, p);
}

__attribute__((naked)) static void restorer(void) { asm("mov r7, #173\n svc 0"); }

static void install_for(word sig, word handler, word flags) {
  word action[5] = {handler, flags, flags & SA_RESTORER ? (word)restorer : 0, 0, 0};
  call(174, sig, (word)action, 0, 8);
}

static void install(void *handler, word flags) { install_for(SIGUSR1, (word)handler, flags); }


// The program blocks SIGUSR1 and sends it to itself, so that it is pending. ppoll and pselect6 fail with EINTR and run the handler, as the mask they are given
// lets the signal through; epoll_pwait2 answers 0 and the signal stays pending. The mask after each call is the one from before it.
static void masked_call(const char *name, int which) {
  const word block[2] = {1u << 9, 0};
  const word none[2] = {0, 0};
  const word pair[2] = {(word)none, 8};
  const word timeout[4] = {0, 0, 0, 0};
  word mask[2] = {0, 0};
  int got;
  call(175, 0, (word)block, 0, 8);
  call(37, call(20, 0, 0, 0, 0), SIGUSR1, 0, 0);
  if (which == 0) got = call6(414, 0, 0, (word)timeout, (word)none, 8, 0);
  else if (which == 1) got = call6(413, 0, 0, 0, 0, (word)timeout, (word)pair);
  else {
    word events[3] = {0, 0, 0};
    got = call6(441, (word)call(357, 0, 0, 0, 0), (word)events, 1, (word)timeout, (word)none, 8);
  }
  call(175, 0, 0, (word)mask, 8);
  char line[96];
  char *p = put_text(line, name);
  p = put_text(p, " ");
  p = got == -4 ? put_text(p, "EINTR") : put_number(p, got);
  p = put_text(p, " mask=");
  p = put_number(p, (int)mask[0]);
  p = put_text(p, "\n");
  write_line(line, p);
  call(175, 1, (word)block, 0, 8);
}

static int equal(const char *a, const char *b) {
  while (*a && *a == *b) { a++; b++; }
  return *a == *b;
}

static char *put_hex(char *p, word v) {
  char digits[8];
  int count = 0;
  do { digits[count++] = "0123456789abcdef"[v & 15]; v >>= 4; } while (v);
  p = put_text(p, "0x");
  while (count) *p++ = digits[--count];
  return p;
}

// What the table of waits has: which call waits, the flags of the handler for SIGUSR1, how many signals the sender sends (SIGUSR1, then SIGUSR2 where the call restarts)
// and whether the first goes to the thread (tgkill) and not to the process (kill). A held wait has SIGUSR1 blocked, so that it stays pending until the wait ends by SIGUSR2;
// an ignored one has SIG_IGN for SIGUSR1.
enum wait_call { READ, WAIT4, FUTEX, FUTEX_TIMED, PPOLL, PSELECT, NANOSLEEP, CLOCK_NANOSLEEP, SIGSUSPEND };
enum kind { PLAIN, HELD, IGNORED };
struct scenario {
  const char *name;
  enum wait_call wait;
  word flags;
  int signals;
  int to_thread;
  enum kind kind;
};
static const struct scenario scenarios[] = {
  {"read", READ, SA_RESTART, 2, 0, PLAIN},
  {"read without SA_RESTART", READ, 0, 1, 0, PLAIN},
  {"wait4", WAIT4, SA_RESTART, 2, 0, PLAIN},
  {"wait4 without SA_RESTART", WAIT4, 0, 1, 0, PLAIN},
  {"futex", FUTEX, SA_RESTART, 2, 0, PLAIN},
  {"futex without SA_RESTART", FUTEX, 0, 1, 0, PLAIN},
  {"futex with a timeout", FUTEX_TIMED, SA_RESTART, 1, 0, PLAIN},
  {"ppoll", PPOLL, SA_RESTART, 1, 0, PLAIN},
  {"pselect6", PSELECT, SA_RESTART, 1, 0, PLAIN},
  {"nanosleep", NANOSLEEP, SA_RESTART, 1, 0, PLAIN},
  {"clock_nanosleep", CLOCK_NANOSLEEP, SA_RESTART, 1, 0, PLAIN},
  {"rt_sigsuspend", SIGSUSPEND, SA_RESTART, 1, 0, PLAIN},
  {"read from tgkill", READ, 0, 1, 1, PLAIN},
  {"read with the signal blocked", READ, 0, 2, 0, HELD},
  {"read with the signal ignored", READ, 0, 2, 0, IGNORED},
};
enum { SCENARIOS = sizeof scenarios / sizeof scenarios[0], SIGUSR2 = 12, SIG_SETMASK = 2, SIG_UNBLOCK = 1, LONG_WAIT_SECONDS = 1000 };

// ppoll, pselect6 and rt_sigsuspend take the signal while it is blocked and unblock it for the call, so that they need no sleeping subject.
static int sleeps_first(enum wait_call c) { return c != PPOLL && c != PSELECT && c != SIGSUSPEND; }

struct seen {
  int signo, code, pid, uid;
  word mask, pending;
};
static struct seen seen[4];
static volatile int count;

static void table_handler(int sig, const word *info, const word *uc) {
  (void)uc;
  struct seen *s = &seen[count];
  word mask[2] = {0, 0}, pending[2] = {0, 0};
  s->signo = sig;
  s->code = (int)info[2];
  s->pid = (int)info[3];
  s->uid = (int)info[4];
  call(175, 0, 0, (word)mask, 8);
  call(176, (word)pending, 8, 0, 0);
  s->mask = mask[0];
  s->pending = pending[0];
  count++;
  cue('h');
}

static void tell_result(const char *name, const char *what, int got) {
  char text[96];
  char *p = put_text(text, name);
  p = put_text(p, " ");
  p = put_text(p, what);
  p = put_text(p, " = ");
  p = got == -4 ? put_text(p, "EINTR") : put_number(p, got);
  p = put_text(p, "\n");
  write_line(text, p);
}

static void tell_hex(const char *name, const char *what, word value) {
  char text[96];
  char *p = put_text(text, name);
  p = put_text(p, " ");
  p = put_text(p, what);
  p = put_text(p, " = ");
  p = put_hex(p, value);
  p = put_text(p, "\n");
  write_line(text, p);
}

static void show_seen(const char *name) {
  for (int i = 0; i < count; i++) {
    char text[160];
    char *p = put_text(text, name);
    p = put_text(p, " handler ");
    p = put_number(p, i + 1);
    p = put_text(p, " = signo ");
    p = put_number(p, seen[i].signo);
    p = put_text(p, " code ");
    p = put_number(p, seen[i].code);
    p = put_text(p, " pid ");
    p = put_number(p, seen[i].pid);
    p = put_text(p, " uid ");
    p = put_number(p, seen[i].uid);
    p = put_text(p, " mask ");
    p = put_hex(p, seen[i].mask);
    p = put_text(p, " pending ");
    p = put_hex(p, seen[i].pending);
    p = put_text(p, "\n");
    write_line(text, p);
  }
}

static void run_scenario(const struct scenario *s, word hold_read, word *futex_word) {
  const word both[2] = {(1u << 9) | (1u << 11), 0};
  const word first[2] = {1u << 9, 0};
  const word none[2] = {0, 0};
  const word pair[2] = {(word)none, 8};
  const word long_wait[4] = {LONG_WAIT_SECONDS, 0, 0, 0};
  const word old_wait[2] = {LONG_WAIT_SECONDS, 0};
  word rem[4] = {0, 0, 0, 0};
  word mask[2] = {0, 0}, pending[2] = {0, 0};
  char byte;
  int got = 0;
  count = 0;
  if (s->kind == IGNORED) install_for(SIGUSR1, 1, 0);
  else install_for(SIGUSR1, (word)table_handler, SA_SIGINFO | SA_RESTORER | s->flags);
  install_for(SIGUSR2, (word)table_handler, SA_SIGINFO | SA_RESTORER);
  if (!sleeps_first(s->wait)) call(175, SIG_SETMASK, (word)both, 0, 8);
  else if (s->kind == HELD) call(175, SIG_SETMASK, (word)first, 0, 8);
  cue('c');
  switch (s->wait) {
  case READ: got = call(3, hold_read, (word)&byte, 1, 0); break;
  case WAIT4: got = call(114, (word)-1, 0, 0, 0); break;
  case FUTEX: got = call6(422, (word)futex_word, 0, 0, 0, 0, 0); break;
  case FUTEX_TIMED: got = call6(422, (word)futex_word, 0, 0, (word)long_wait, 0, 0); break;
  case PPOLL: got = call6(414, 0, 0, (word)long_wait, (word)none, 8, 0); break;
  case PSELECT: got = call6(413, 0, 0, 0, 0, (word)long_wait, (word)pair); break;
  case NANOSLEEP: got = call(162, (word)old_wait, (word)rem, 0, 0); break;
  case CLOCK_NANOSLEEP: got = call(407, 1, 0, (word)long_wait, (word)rem); break;
  case SIGSUSPEND: got = call(179, (word)none, 8, 0, 0); break;
  }
  tell_result(s->name, "call", got);
  if (s->kind == HELD) {
    call(176, (word)pending, 8, 0, 0);
    tell_hex(s->name, "pending after the call", pending[0]);
    call(175, SIG_UNBLOCK, (word)first, 0, 8);
  }
  show_seen(s->name);
  if (s->wait == NANOSLEEP || s->wait == CLOCK_NANOSLEEP) {
    char text[96];
    char *p = put_text(text, s->name);
    p = put_text(p, " time left = ");
    p = put_text(p, rem[0] > 0 ? "yes" : "no");
    p = put_text(p, "\n");
    write_line(text, p);
  }
  call(175, 0, 0, (word)mask, 8);
  tell_hex(s->name, "mask after", mask[0]);
  call(175, SIG_SETMASK, (word)none, 0, 8);
}

// A child blocks reading a pipe that the subject holds, so that wait4 has a child to wait for and no read of the pipe ends.
static int run_table(void) {
  static word futex_word;
  word hold[2] = {0, 0};
  call(359, (word)hold, 0, 0, 0);
  const int child = call(2, 0, 0, 0, 0);
  if (child == 0) {
    char byte;
    call(3, hold[0], (word)&byte, 1, 0);
    call(1, 0, 0, 0, 0);
  }
  for (int i = 0; i < SCENARIOS; i++) run_scenario(&scenarios[i], hold[0], &futex_word);
  call(37, (word)child, 9, 0, 0);
  while (call(114, (word)child, 0, 0, 0) == -4) {}
  return 0;
}

static int run(const char *mode) {
  if (equal(mode, "table")) return run_table();
  if (mode[0] == 'm') {
    install(plain_handler, 0);
    masked_call("ppoll_time64", 0);
    masked_call("pselect6_time64", 1);
    masked_call("epoll_pwait2", 2);
    return 0;
  }
  switch (mode[0]) {
  case 'i': install(info_handler, SA_SIGINFO | SA_RESTORER); break;
  case 'p': install(plain_handler, 0); break;
  case 'r': install(info_handler, SA_SIGINFO | SA_RESTORER | SA_RESTART); break;
  case 'b': install(info_handler, SA_SIGINFO); break;
  case 's': install(self_handler, SA_SIGINFO | SA_RESTORER); break;
  default: break;
  }
  say("reading\n");
  cue('c');
  if (mode[0] == 's') call(37, call(20, 0, 0, 0, 0), SIGUSR1, 0, 0);
  char byte;
  const int got = read_one(&byte);
  char line[32];
  char *p = put_text(line, "read ");
  p = got == -4 ? put_text(p, "EINTR") : put_number(p, got);
  p = put_text(p, "\n");
  write_line(line, p);
  return 0;
}

// The state letter of /proc/PID/stat after the name of the process, 0 if the process is gone.
static char state_of(int pid) {
  char path[32], text[256];
  char *p = put_number(put_text(path, "/proc/"), pid);
  p = put_text(p, "/stat");
  *p = 0;
  const int fd = call(322, (word)-100, (word)path, 0, 0);
  if (fd < 0) return 0;
  const int got = call(3, (word)fd, (word)text, sizeof text - 1, 0);
  call(6, (word)fd, 0, 0, 0);
  for (int i = got - 1; i > 0; i--) {
    if (text[i] == ')') return text[i + 2];
  }
  return 0;
}

static int wait_until_asleep(int pid) {
  const word millisecond[2] = {0, 1000000};
  for (;;) {
    const char state = state_of(pid);
    if (state == 'S') return 1;
    if (state == 0 || state == 'Z') return 0;
    call(162, (word)millisecond, 0, 0, 0);
  }
}

static int cue_is(int fd, char want) {
  char byte = 0;
  return call(3, (word)fd, (word)&byte, 1, 0) == 1 && byte == want;
}

static int deliver(int pid, int sig, int to_thread) {
  return (to_thread ? call(268, (word)pid, (word)pid, (word)sig, 0) : call(37, (word)pid, (word)sig, 0, 0)) == 0;
}

// Sends the signals of one scenario of the table and waits for the handlers that run before the call ends.
static int send_scenario(int pipe_read, int pid, const struct scenario *s) {
  int ok = cue_is(pipe_read, 'c');
  for (int k = 0; ok && k < s->signals; k++) {
    ok = !sleeps_first(s->wait) || wait_until_asleep(pid);
    ok = ok && deliver(pid, k == 0 ? SIGUSR1 : SIGUSR2, k == 0 && s->to_thread);
    ok = ok && (s->kind != PLAIN && k == 0 ? 1 : cue_is(pipe_read, 'h'));
  }
  return ok && (s->kind != HELD || cue_is(pipe_read, 'h'));
}

static int fail(const char *why) {
  say(why);
  say("\n");
  return 1;
}

// The signals of a mode, and what the subject is given to read: 'x' ends a restarted read.
static int send_mode(const char *mode, int pipe_read, int stdin_write, int pid) {
  if (equal(mode, "table")) {
    int ok = 1;
    for (int i = 0; ok && i < SCENARIOS; i++) ok = send_scenario(pipe_read, pid, &scenarios[i]);
    return ok;
  }
  int ok = cue_is(pipe_read, 'c') && wait_until_asleep(pid);
  if (equal(mode, "term")) return ok && deliver(pid, 15, 0);
  ok = ok && deliver(pid, SIGUSR1, equal(mode, "tkill")) && cue_is(pipe_read, 'h');
  if (equal(mode, "restart")) {
    const char byte = 'x';
    ok = ok && call(4, (word)stdin_write, (word)&byte, 1, 0) == 1;
  }
  return ok;
}

static int sender(const char *mode) {
  word cue_pipe[2] = {0, 0}, stdin_pipe[2] = {0, 0};
  call(359, (word)cue_pipe, 0, 0, 0);
  call(359, (word)stdin_pipe, 0, 0, 0);
  if (call(337, 0x20000000, 0, 0, 0) < 0) return fail("unshare of the pid namespace failed");
  const int init = call(2, 0, 0, 0, 0);
  if (init == 0) {
    for (;;) call6(414, 0, 0, 0, 0, 0, 0);
  }
  const int subject = call(2, 0, 0, 0, 0);
  if (subject == 0) {
    cue_fd = (int)cue_pipe[1];
    call(63, stdin_pipe[0], 0, 0, 0);
    call(6, cue_pipe[0], 0, 0, 0);
    call(1, run(equal(mode, "tkill") ? "info" : mode), 0, 0, 0);
  }
  call(6, cue_pipe[1], 0, 0, 0);
  const int sent = send_mode(mode, (int)cue_pipe[0], (int)stdin_pipe[1], subject);
  word status = 0;
  call(114, (word)subject, (word)&status, 0, 0);
  call(37, (word)init, 9, 0, 0);
  call(114, (word)init, 0, 0, 0);
  char text[32];
  char *p = (status & 0x7f) ? put_text(text, "signal ") : put_text(text, "exit ");
  p = put_number(p, (status & 0x7f) ? (int)(status & 0x7f) : (int)((status >> 8) & 0xff));
  p = put_text(p, "\n");
  write_line(text, p);
  return sent ? 0 : fail("the subject did not take the signals");
}

void entry(word *stack) {
  const char *mode = stack[0] > 1 ? (const char *)stack[2] : "";
  if (equal(mode, "sender") && stack[0] > 2) call(1, (word)sender((const char *)stack[3]), 0, 0, 0);
  call(1, (word)run(mode), 0, 0, 0);
  __builtin_unreachable();
}

asm(".text\n.arm\n.globl _start\n.type _start,%function\n_start:\n mov r0, sp\n bl entry\n");

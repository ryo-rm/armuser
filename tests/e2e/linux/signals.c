// The calls of the group signals (signals and pidfds), as the kernel answers them. This program holds the cases of crates/linux/src/calls/signals.rs.
#include "sys.h"

enum { NR_rt_sigtimedwait = 137, SIGINT = 2 };

static long handled;
static void on_signal(int sig) { handled = sig; }

// What rt_sigtimedwait writes: the struct siginfo of the kernel, 128 bytes. si_signo, si_errno, si_code, then si_pid and si_uid at 16 and 20.
struct info {
  int signo, errno_, code;
  int pad;
  int pid, uid;
  char rest[104];
};

static void block(u64 set) { sys(NR_rt_sigprocmask, 0, &set, 0, 8); }
static void unblock(u64 set) { sys(NR_rt_sigprocmask, 1, &set, 0, 8); }
static u64 pending(void) {
  u64 m = 0;
  sys(NR_rt_sigpending, &m, 8);
  return m;
}
static u64 mask_now(void) {
  u64 m = 0;
  sys(NR_rt_sigprocmask, 0, 0, &m, 8);
  return m;
}
static long wait_for(u64 set, struct info *info, struct timespec *t) { return sys(NR_rt_sigtimedwait, &set, info, t, 8); }

static void timedwait(void) {
  struct info in;
  struct timespec now = { 0, 0 }, short_wait = { 0, 5000000 };
  long me = sys(NR_getpid), tid = sys(NR_gettid);
  block(bit(SIGUSR1) | bit(SIGUSR2));

  show("nothing is pending, no wait", wait_for(bit(SIGUSR1), &in, &now));
  show("nothing is pending, 5 ms", wait_for(bit(SIGUSR1), &in, &short_wait));
  show("an empty set, 5 ms", wait_for(0, &in, &short_wait));

  sys(NR_kill, me, SIGUSR1);
  show_hex("pending before", pending());
  in.signo = in.code = in.pid = in.uid = -1;
  show("a signal from kill", wait_for(bit(SIGUSR1), &in, &now));
  show("si_signo", in.signo);
  show("si_errno", in.errno_);
  show("si_code", in.code);
  yes("si_pid is the sender", in.pid == me);
  yes("si_uid is the sender's", in.uid == (int)sys(NR_getuid));
  show_hex("pending after", pending());
  show_hex("the mask is as it was", mask_now());

  sys(NR_kill, me, SIGUSR1);
  in.signo = in.code = in.pid = -1;
  show("a signal from tgkill", ({ long r = sys(131, me, tid, SIGUSR1); (void)r; wait_for(bit(SIGUSR1), &in, &now); }));
  yes("si_code of the first is SI_TKILL", in.code == -6);
  show("the second is still there", wait_for(bit(SIGUSR1), &in, &now));
  show("si_code of the second", in.code);
  show("then none", wait_for(bit(SIGUSR1), &in, &now));

  show("no info, no timeout", ({ sys(NR_kill, me, SIGUSR2); wait_for(bit(SIGUSR2), 0, 0); }));

  // A signal that is not in the set stays pending.
  sys(NR_kill, me, SIGUSR2);
  show("another signal is not taken", wait_for(bit(SIGUSR1), &in, &now));
  show_hex("it is still pending", pending());
  show("it is taken when named", wait_for(bit(SIGUSR2), &in, &now));
  show("the lowest of the set goes first", ({ sys(NR_kill, me, SIGUSR2); sys(NR_kill, me, SIGUSR1); wait_for(bit(SIGUSR1) | bit(SIGUSR2), &in, &now); }));
  show("then the other", wait_for(bit(SIGUSR1) | bit(SIGUSR2), &in, &now));
  show("SIGKILL in the set is dropped", wait_for(bit(SIGKILL) | bit(SIGSTOP), &in, &now));

  show("a set size of 4", sys(NR_rt_sigtimedwait, &now, &in, &now, 4));
  show("a set size of 16", sys(NR_rt_sigtimedwait, &now, &in, &now, 16));
  show("a bad set", sys(NR_rt_sigtimedwait, 8, &in, &now, 8));
  show("a bad timeout", wait_for(bit(SIGUSR1), &in, (struct timespec *)8));
  {
    struct timespec t = { 0, 1000000000 };
    show("tv_nsec of a second", wait_for(bit(SIGUSR1), &in, &t));
    t.nsec = -1;
    show("a negative tv_nsec", wait_for(bit(SIGUSR1), &in, &t));
    t.sec = -1;
    t.nsec = 0;
    show("a negative tv_sec", wait_for(bit(SIGUSR1), &in, &t));
  }
  show("a bad info with a signal", ({ sys(NR_kill, me, SIGUSR1); wait_for(bit(SIGUSR1), (struct info *)8, &now); }));
  show("the signal was taken", wait_for(bit(SIGUSR1), &in, &now));
}

// A signal from another process wakes the wait.
static void from_child(void) {
  struct info in;
  struct timespec far = { 5, 0 };
  long me = sys(NR_getpid);
  long child = fork();
  if (child == 0) {
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR1);
    quit(0);
  }
  in.code = in.pid = -1;
  show("a wait that a child ends", wait_for(bit(SIGUSR1), &in, &far));
  show("si_code", in.code);
  yes("si_pid is the child", in.pid == child);
  sys(NR_wait4, child, 0, 0, 0);

  // No timeout: it waits for ever, so the child must come.
  child = fork();
  if (child == 0) {
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR2);
    quit(0);
  }
  show("a wait without a limit", wait_for(bit(SIGUSR2), &in, 0));
  sys(NR_wait4, child, 0, 0, 0);

  // A wait that nobody ends runs out its time.
  struct timespec brief = { 0, 30000000 };
  show("a wait that runs out", wait_for(bit(SIGUSR1), &in, &brief));
}

// A signal with a handler that is not in the set interrupts the wait.
static void interrupted(void) {
  struct info in;
  struct timespec far = { 5, 0 };
  sigaction(SIGINT, on_signal, 0, 0);
  long child = send_signals(SIGINT);
  show("a handler interrupts the wait", wait_for(bit(SIGUSR1), &in, &far));
  stop_signals(child);
  show("the handler ran", handled);
  show_hex("the mask is as it was", mask_now());
}

// rt_sigreturn: what it takes back from the frame of the handler, and the frames it refuses.
// The frame holds a struct ucontext, which a handler with SA_SIGINFO gets as its third argument: pstate is at 448 and the records of the reserved
// area start at 464 with the fpsimd record of 528 bytes.
enum { UC_PSTATE = 448, UC_RECORDS = 464, FPSIMD_SIZE = 528, HWCAP_DIT = 1 << 24, AT_HWCAP = 16 };
// PSTATE.DIT, on a processor that has it (HWCAP_DIT). The instructions are given by their words: mrs x0, dit; msr dit, #1; msr dit, #0.
static u64 dit(void) {
  register u64 x0 __asm__("x0");
  __asm__ volatile(".inst 0xd53b42a0" : "=r"(x0));
  return x0;
}
static void set_dit(int on) {
  if (on) __asm__ volatile(".inst 0xd503415f");
  else __asm__ volatile(".inst 0xd503405f");
}
static int frame_case;
static void on_frame(int sig, void *info, char *uc) {
  (void)sig;
  (void)info;
  if (frame_case == 0) set_dit(1);                                     // the handler's own state
  if (frame_case == 1) *(u64 *)(uc + UC_PSTATE) |= 1ul << 24;           // the state the frame gives back
  if (frame_case == 2) *(u32 *)(uc + UC_RECORDS) = 0;                   // no fpsimd record
  if (frame_case == 3) *(u32 *)(uc + UC_RECORDS + FPSIMD_SIZE) = 0x12345678;   // a record nobody knows after it
}
// A restorer that returns with sp 8 bytes off, which is no multiple of 16.
void odd_restorer(void);
__asm__(".text\n.global odd_restorer\nodd_restorer:\n  add sp, sp, #8\n  mov x8, #139\n  svc #0\n");
static void frames(char **envp) {
  long me = sys(NR_getpid);
  char **e = envp;
  while (*e) e++;
  u64 hwcap = 0;
  for (u64 *a = (u64 *)(e + 1); a[0]; a += 2)
    if (a[0] == AT_HWCAP) hwcap = a[1];
  sigaction(SIGUSR1, on_frame, SA_SIGINFO, 0);
  // A processor without the bit has nothing to show: the two lines then say yes of themselves.
  int has = (hwcap & HWCAP_DIT) != 0;
  frame_case = 0;
  if (has) sys(NR_kill, me, SIGUSR1);
  yes("DIT that a handler set is not set after it returned", !has || dit() == 0);
  frame_case = 1;
  if (has) sys(NR_kill, me, SIGUSR1);
  yes("DIT that a handler set in its frame is set after it returned", !has || dit() != 0);
  if (has) set_dit(0);
  for (int which = 2; which < 5; which++) {
    long child = fork();
    if (child == 0) {
      frame_case = which;
      if (which == 4) {
        struct ksigaction a = { on_frame, SA_SIGINFO | SA_RESTORER, odd_restorer, 0 };
        sys(NR_rt_sigaction, SIGUSR1, &a, 0, 8);
      }
      sys(NR_kill, sys(NR_getpid), SIGUSR1);
      quit(0);
    }
    int status = 0;
    sys(NR_wait4, child, &status, 0, 0);
    show(which == 2 ? "a frame without its fpsimd record ends the process by signal" : which == 3 ? "a frame with a record nobody knows ends the process by signal"
                                                                                       : "a return at an sp that is no multiple of 16 ends the process by signal",
         status & 0x7f);
  }
  sigaction(SIGUSR1, 0, 0, 0);
}

// kill names a process, and the number of a thread that is not the first is the number of its process too: the signal goes to the whole group.
static volatile long thread_tid, thread_stop;
static u32 thread_word;
static char thread_stack[16384] __attribute__((aligned(16)));
static void thread_body(void *arg) {
  (void)arg;
  thread_tid = sys(NR_gettid);
  while (!thread_stop) sleep_ms(5);
}
static void kill_by_thread_number(void) {
  block(bit(SIGUSR1));
  thread_word = 1;
  start_thread(thread_stack + sizeof thread_stack, &thread_word, thread_body, 0);
  while (!thread_tid) sleep_ms(5);
  yes("the thread has a number of its own", thread_tid != sys(NR_getpid));
  show("kill of the thread number with signal 0", sys(NR_kill, thread_tid, 0));
  show("kill of the thread number with SIGUSR1", sys(NR_kill, thread_tid, SIGUSR1));
  yes("the signal is pending for the process", (pending() & bit(SIGUSR1)) != 0);
  thread_stop = 1;
  join_thread(&thread_word);
  show("kill of the number of a thread that has gone", sys(NR_kill, thread_tid, 0));
  struct timespec none = { 0, 0 };
  struct info in;
  wait_for(bit(SIGUSR1), &in, &none);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  timedwait();
  from_child();
  interrupted();
  unblock(bit(SIGUSR1) | bit(SIGUSR2));
  frames(envp);
  kill_by_thread_number();
  return 0;
}

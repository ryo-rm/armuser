// Signals: actions, the mask, delivery to a handler on a signal frame, and what a handler does to a system call that waits.
#include "sys.h"

static long runs, last_sig;
static u64 mask_inside;
static long info_signo, info_code, info_pid, frame_ok, sp_aligned, fpsimd_magic, fpsimd_size, frame_mask;
static void handler(int sig, int *info, char *uc) {
  runs++;
  last_sig = sig;
  sys(NR_rt_sigprocmask, 0, 0, &mask_inside, 8);
  // siginfo: si_signo, si_errno, si_code, then si_pid at 16. ucontext: the signal mask at 40, sp at 184 + 31 * 8, and the fpsimd record at 464.
  info_signo = info[0];
  info_code = info[2];
  info_pid = info[4];
  frame_ok = uc == (char *)info + 128;
  frame_mask = (long)*(u64 *)(uc + 40);
  sp_aligned = *(u64 *)(uc + 184 + 31 * 8) % 16 == 0;
  fpsimd_magic = *(u32 *)(uc + 464);
  fpsimd_size = *(u32 *)(uc + 468);
}
static void plain(int sig) {
  runs++;
  last_sig = sig;
}
// Changes x0 of the interrupted code: the system call the signal arrived in returns this value instead of its own.
static void rewrite(int sig, int *info, char *uc) {
  (void)sig;
  (void)info;
  *(u64 *)(uc + 184) = 1234;
}
static u64 mask_now(void) {
  u64 m = 0;
  sys(NR_rt_sigprocmask, 0, 0, &m, 8);
  return m;
}

static void actions(void) {
  struct ksigaction old = { 0, 0, 0, 0 };
  show("rt_sigaction", sigaction(SIGUSR1, handler, SA_SIGINFO, bit(SIGUSR2)));
  show("read the action", sys(NR_rt_sigaction, SIGUSR1, 0, &old, 8));
  yes("handler", old.handler == (void *)handler);
  show_hex("flags", old.flags);
  show_hex("mask", old.mask);
  yes("restorer", old.restorer == restorer);
  show("signal 0", sys(NR_rt_sigaction, 0, 0, &old, 8));
  show("signal 65", sys(NR_rt_sigaction, 65, 0, &old, 8));
  show("signal 64", sys(NR_rt_sigaction, 64, 0, &old, 8));
  show("set SIGKILL", sigaction(SIGKILL, handler, 0, 0));
  show("set SIGSTOP", sigaction(SIGSTOP, (void *)1, 0, 0));
  show("read SIGKILL", sys(NR_rt_sigaction, SIGKILL, 0, &old, 8));
  show("a set size of 4", sys(NR_rt_sigaction, SIGUSR1, 0, &old, 4));
  show("a bad address", sys(NR_rt_sigaction, SIGUSR1, 8, 0, 8));
  show("a bad address for the old action", sys(NR_rt_sigaction, SIGUSR1, 0, 8, 8));
}

static void masks(void) {
  u64 set = bit(SIGUSR1), old = 99;
  show("SIG_BLOCK", sys(NR_rt_sigprocmask, 0, &set, &old, 8));
  show_hex("the mask before", old);
  show_hex("the mask after", mask_now());
  set = bit(SIGUSR2);
  sys(NR_rt_sigprocmask, 0, &set, 0, 8);
  show_hex("SIG_BLOCK adds", mask_now());
  set = bit(SIGUSR1);
  sys(NR_rt_sigprocmask, 1, &set, 0, 8);
  show_hex("SIG_UNBLOCK removes", mask_now());
  set = ~0ul;
  sys(NR_rt_sigprocmask, 2, &set, 0, 8);
  show_hex("SIG_SETMASK of every signal", mask_now());
  set = 0;
  sys(NR_rt_sigprocmask, 2, &set, 0, 8);
  show("how 3", sys(NR_rt_sigprocmask, 3, &set, 0, 8));
  show("how 3 without a set", sys(NR_rt_sigprocmask, 3, 0, &old, 8));
  show("a set size of 4", sys(NR_rt_sigprocmask, 0, &set, 0, 4));
  show("a bad address", sys(NR_rt_sigprocmask, 0, 8, 0, 8));
  show("a bad address for the old mask", sys(NR_rt_sigprocmask, 0, 0, 8, 8));
}

static void delivery(void) {
  long me = sys(NR_getpid);
  show("kill myself", sys(NR_kill, me, SIGUSR1));
  show("handlers run", runs);
  show("signal", last_sig);
  show("si_signo", info_signo);
  show("si_code", info_code);
  yes("si_pid is the sender", info_pid == me);
  yes("the ucontext follows the siginfo", frame_ok);
  yes("sp of the interrupted code is aligned", sp_aligned);
  show_hex("the mask saved in the frame", (u64)frame_mask);
  show_hex("fpsimd magic", (u64)fpsimd_magic);
  show("fpsimd size", fpsimd_size);
  show_hex("the mask inside the handler", mask_inside);
  show_hex("the mask after the handler", mask_now());

  show("SA_NODEFER", sigaction(SIGUSR1, handler, SA_SIGINFO | SA_NODEFER, 0));
  sys(NR_kill, me, SIGUSR1);
  show_hex("the mask inside a SA_NODEFER handler", mask_inside);

  sigaction(SIGUSR1, plain, 0, 0);
  u64 set = bit(SIGUSR1);
  runs = 0;
  sys(NR_rt_sigprocmask, 0, &set, 0, 8);
  sys(NR_kill, me, SIGUSR1);
  sys(NR_kill, me, SIGUSR1);
  show("handlers run while the signal is blocked", runs);
  sys(NR_rt_sigprocmask, 1, &set, 0, 8);
  show("handlers run after two signals are unblocked", runs);

  runs = 0;
  show("ignore", sigaction(SIGUSR1, (void *)1, 0, 0));
  show("kill myself with an ignored signal", sys(NR_kill, me, SIGUSR1));
  show("handlers run", runs);
  show("SIGCHLD by default", sys(NR_kill, me, SIGCHLD));

  // Two signals pending at once: the lower number runs first, and the other one runs when the first handler returns.
  sigaction(SIGUSR1, plain, 0, 0);
  sigaction(SIGUSR2, plain, 0, 0);
  set = bit(SIGUSR1) | bit(SIGUSR2);
  runs = 0;
  sys(NR_rt_sigprocmask, 0, &set, 0, 8);
  sys(NR_kill, me, SIGUSR2);
  sys(NR_kill, me, SIGUSR1);
  sys(NR_rt_sigprocmask, 1, &set, 0, 8);
  show("handlers run for two signals", runs);

  sigaction(SIGUSR1, rewrite, SA_SIGINFO, 0);
  show("a handler rewrites x0 of the frame", sys(NR_kill, me, SIGUSR1));
  long pid = fork();
  if (pid == 0) {
    // The stack pointer the kernel reads the frame from is outside the memory of the process.
    __asm__ volatile("mov x9, #16\n mov sp, x9\n mov x8, #139\n svc #0");
    quit(1);
  }
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  show("rt_sigreturn without a frame ends the process by signal", status & 0x7f);
}

// A handler that names no restorer returns through the trampoline the kernel keeps for it (the vDSO on AArch64), which the C library relies on.
static void without_restorer(void) {
  long me = sys(NR_getpid);
  struct ksigaction a = { plain, 0, 0, 0 }, b = { 0, 0, 0, 0 };
  show("a handler without SA_RESTORER", sys(NR_rt_sigaction, SIGUSR1, &a, 0, 8));
  runs = 0;
  show("kill myself", sys(NR_kill, me, SIGUSR1));
  show("handlers run", runs);
  show_hex("the mask after the handler", mask_now());
  show("read the action", sys(NR_rt_sigaction, SIGUSR1, 0, &b, 8));
  show_hex("flags are as set", b.flags);
  a.handler = handler;
  a.flags = SA_SIGINFO;
  sys(NR_rt_sigaction, SIGUSR1, &a, 0, 8);
  sys(NR_kill, me, SIGUSR1);
  show("the same with SA_SIGINFO", runs);
  yes("the ucontext follows the siginfo", frame_ok);
}

// A child signals its parent while the parent waits in a read, then writes the byte the read waits for.
static void interrupted(const char *what, u64 flags) {
  int fds[2];
  char c = 0;
  long me = sys(NR_getpid);
  sigaction(SIGUSR1, plain, flags, 0);
  runs = 0;
  sys(NR_pipe2, fds, 0);
  // The child signals more than once: a single signal that came before the read began would leave a read without SA_RESTART waiting for the
  // byte, which is the other answer.
  long pid = fork();
  if (pid == 0) {
    for (int i = 0; i < 20; i++) {
      sleep_ms(10);
      sys(NR_kill, me, SIGUSR1);
    }
    sys(NR_write, fds[1], "d", 1);
    quit(0);
  }
  sys(NR_close, fds[1]);
  show(what, sys(NR_read, fds[0], &c, 1));
  yes("a handler ran", runs > 0);
  sys(NR_kill, pid, SIGKILL);
  while (sys(NR_wait4, pid, 0, 0, 0) == -4) {}
  sys(NR_close, fds[0]);
}

static void child_exit(void) {
  sigaction(SIGCHLD, handler, SA_SIGINFO, 0);
  runs = 0;
  long pid = fork();
  if (pid == 0) quit(4);
  int status = 0;
  long r;
  while ((r = sys(NR_wait4, pid, &status, 0, 0)) == -4) {}   // the handler may interrupt the wait
  yes("the child is waited for", r == pid);
  show("SIGCHLD handlers run", runs);
  show("si_code", info_code);
  yes("si_pid is the child", info_pid == pid);
}

// An instruction the CPU does not execute raises the Undefined Instruction exception, which is SIGILL with si_code ILL_ILLOPC and si_addr the instruction. A handler
// that moves pc past it continues, which is how a library probes for a feature. The words are permanently undefined, unallocated, or an instruction of a feature that the
// CPU of the recording does not execute: SM3PARTW1 (OpenSSL probes with it), LD64B, an SVE add, and HLT (debug state only).
static long ill_runs, ill_signo, ill_code;
static u64 ill_addr, ill_pc;
static void on_ill(int sig, int *info, char *uc) {
  ill_runs++;
  ill_signo = info[0];
  ill_code = info[2];
  ill_addr = *(u64 *)((char *)info + 16);
  ill_pc = *(u64 *)(uc + 440);
  *(u64 *)(uc + 440) += 4;
  (void)sig;
}
#define PROBE(name, word) \
  static u64 name(void) { u64 at; __asm__ volatile("adr %0, 1f\n1: .inst " #word : "=&r"(at) : : "memory"); return at; }
PROBE(udf0, 0x00000000)
PROBE(udf_ffff, 0x0000ffff)
PROBE(udf_8000, 0x00008000)
PROBE(unallocated, 0x02000000)
PROBE(fixed_point_scale_0, 0x1e000000)
PROBE(sm3partw1, 0xce63c004)
PROBE(ld64b, 0xf83fd020)
PROBE(sve_add, 0x04200000)
PROBE(hlt, 0xd4400000)
static void probe(const char *what, u64 (*f)(void)) {
  ill_runs = ill_signo = ill_code = 0;
  ill_addr = ill_pc = 0;
  u64 at = f();
  label(what);
  say("runs ");
  num(ill_runs);
  say(", signal ");
  num(ill_signo);
  say(", si_code ");
  num(ill_code);
  say(", si_addr is the instruction ");
  say(ill_addr == at ? "yes" : "no");
  say(", pc is the instruction ");
  say(ill_pc == at ? "yes" : "no");
  end();
}
static void undefined(void) {
  show("SIGILL handler", sigaction(4, on_ill, SA_SIGINFO, 0));
  probe("udf #0", udf0);
  probe("udf #0xffff", udf_ffff);
  probe("udf #0x8000", udf_8000);
  probe("an unallocated word", unallocated);
  probe("a fixed-point conversion with a scale of 0", fixed_point_scale_0);
  probe("sm3partw1", sm3partw1);
  probe("ld64b", ld64b);
  probe("an SVE add", sve_add);
  probe("hlt #0", hlt);
  show("default action", sigaction(4, (void *)0, 0, 0));
  long pid = fork();
  if (pid == 0) {
    udf0();
    quit(3);
  }
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  show("a child that executes udf with the default action: signal", status & 0x7f);
  show_hex("its status", (u64)status);
}

int main(int argc, char **argv, char **envp) {
  actions();
  masks();
  delivery();
  interrupted("a read interrupted by a handler", 0);
  interrupted("a read interrupted by a SA_RESTART handler", SA_RESTART);
  child_exit();
  without_restorer();
  undefined();
  return 0;
}

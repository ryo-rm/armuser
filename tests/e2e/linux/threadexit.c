// The exit of a thread whose clear-child-tid word cannot be stored because its page was unmapped: the kernel does not wake the waiter on that word either.
// (A read-only page, where the store fails and the word stays, is not recorded: the layer does not enforce protections.) The waiter has a timeout of its
// own, so that a wake that does not come ends the program all the same.
#include "sys.h"

enum { PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20, SECOND = 1000000000 };
static u32 *word;
static char stack[16384] __attribute__((aligned(16)));
static long mode;

static void leave_it(void *arg) {
  (void)arg;
  sleep_ms(150);   // the waiter is parked by now
  if (mode == 1) sys(NR_munmap, word, 4096);
}

// Starts a thread whose clear-child-tid word is *word, which then unmaps the page or not, and waits on the word with a timeout.
static void attempt(const char *what, long how) {
  mode = how;
  word = (u32 *)sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  *word = 1;
  start_thread(stack + sizeof stack, word, leave_it, 0);
  struct timespec t = { 1, 0 };
  label(what);
  result(sys(NR_futex, word, FUTEX_WAIT, 1, &t));
  end();
  sleep_ms(100);   // the thread has left in every case: it was gone when the wait timed out, and the wake came from its exit
  if (how == 0) show("the word after the exit", *word);
  if (how == 0) sys(NR_munmap, word, 4096);
}

// clone3 takes the arguments of clone as a struct, and a stack as its lowest address and its size.
struct clone_args {
  u64 flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls, set_tid, set_tid_size, cgroup;
};
long start_thread3(struct clone_args *args, u64 size, void (*fn)(void *), void *arg);
__asm__(".text\n.global start_thread3\nstart_thread3:\n  mov x5, x2\n  mov x6, x3\n  mov x8, #435\n  svc #0\n  cbz x0, 1f\n  ret\n"
        "1:\n  mov x29, #0\n  mov x0, x6\n  blr x5\n  mov x0, #0\n  mov x8, #93\n  svc #0\n");
static volatile long ran3;
static void run3(void *arg) { ran3 = (long)arg; }
static void nop3(int sig) { (void)sig; }
static char stack3[16384] __attribute__((aligned(16)));
static u32 tid3;

static void clone3_calls(void) {
  struct clone_args a = { 0x250f00, 0, (u64)&tid3, 0, 0, (u64)stack3, sizeof stack3, 0, 0, 0, 0 };
  tid3 = 1;
  yes("clone3 of a thread", start_thread3(&a, 64, run3, (void *)7) > 0);
  join_thread(&tid3);
  show("the thread ran", ran3);
  show("a size of 63", sys(NR_clone3, &a, 63));
  show("a size of 0", sys(NR_clone3, &a, 0));
  show("a bad address", sys(NR_clone3, 8, 64));
  a.stack_size = 0;
  show("a stack without a size", sys(NR_clone3, &a, 64));
  struct clone_args f = { 0, 0, 0, 0, SIGCHLD, 0, 0, 0, 0, 0, 0 };
  long pid = sys(NR_clone3, &f, 64);
  if (pid == 0) quit(7);
  int status = 0;
  yes("clone3 as a fork", pid > 0 && sys(NR_wait4, pid, &status, 0, 0) == pid);
  show_hex("its status", (u64)status);
  // CLONE_CLEAR_SIGHAND: the child has the default action for every handler of its parent, and ignored signals stay ignored.
  sigaction(SIGUSR1, nop3, 0, 0);
  sigaction(SIGUSR2, (void *)1, 0, 0);
  struct clone_args c = { 1ul << 32, 0, 0, 0, SIGCHLD, 0, 0, 0, 0, 0, 0 };
  pid = sys(NR_clone3, &c, 64);
  if (pid == 0) {
    struct ksigaction o;
    sys(NR_rt_sigaction, SIGUSR1, 0, &o, 8);
    yes("the child has no handler", o.handler == 0);
    sys(NR_rt_sigaction, SIGUSR2, 0, &o, 8);
    yes("an ignored signal stays ignored", o.handler == (void *)1);
    quit(0);
  }
  yes("clone3 with CLONE_CLEAR_SIGHAND", pid > 0 && sys(NR_wait4, pid, &status, 0, 0) == pid);
  struct ksigaction mine;
  sys(NR_rt_sigaction, SIGUSR1, 0, &mine, 8);
  yes("the parent keeps its handler", mine.handler == (void *)nop3);
  c.flags = (1ul << 32) | 0x800 | 0x100;
  show("CLONE_CLEAR_SIGHAND with CLONE_SIGHAND", sys(NR_clone3, &c, 64));
  // The legacy call takes 32 bits of flags: bit 32 is ignored, and the child keeps its handler.
  pid = sys(NR_clone, (1ul << 32) | SIGCHLD, 0, 0, 0, 0);
  if (pid == 0) {
    struct ksigaction o;
    sys(NR_rt_sigaction, SIGUSR1, 0, &o, 8);
    yes("clone ignores bit 32: the child keeps the handler", o.handler == (void *)nop3);
    quit(0);
  }
  yes("clone with bit 32", pid > 0 && sys(NR_wait4, pid, &status, 0, 0) == pid);
  f.exit_signal = 0x100;
  show("an exit signal that is no signal", sys(NR_clone3, &f, 64));
  // A thread sends no signal when it exits, and clone3, which has a field for the signal, refuses one for it.
  struct clone_args t = { 0x250f00, 0, (u64)&tid3, 0, SIGCHLD, (u64)stack3, sizeof stack3, 0, 0, 0, 0 };
  show("a thread with an exit signal", sys(NR_clone3, &t, 64));
}

// FUTEX_REQUEUE moves a waiter to the end of the queue of the other word: the thread that waited there already is woken first.
enum { FUTEX_REQUEUE = 3 };
static u32 word_a, word_b, tid_a = 1, tid_b = 1;
static volatile long woken_first;
static char stack_a[16384] __attribute__((aligned(16))), stack_b[16384] __attribute__((aligned(16)));
static void wait_on(void *arg) {
  sys(NR_futex, arg, FUTEX_WAIT, 0, 0);
  if (!woken_first) woken_first = arg == &word_a ? 1 : 2;
}
static void requeue(void) {
  start_thread(stack_a + sizeof stack_a, &tid_a, wait_on, &word_a);
  sleep_ms(100);   // the first thread waits on its word
  start_thread(stack_b + sizeof stack_b, &tid_b, wait_on, &word_b);
  sleep_ms(100);   // and the second on the other
  show("requeue of one waiter, none woken", sys(NR_futex, &word_a, FUTEX_REQUEUE, 0, 1, &word_b, 0));
  show("wake of one waiter of the other word", sys(NR_futex, &word_b, FUTEX_WAKE, 1));
  sleep_ms(100);
  show("the thread that woke: the one that waited there before", woken_first);
  show("wake of the waiter that moved", sys(NR_futex, &word_b, FUTEX_WAKE, 1));
  join_thread(&tid_a);
  join_thread(&tid_b);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  attempt("wait while the page stays", 0);
  attempt("wait while the page is unmapped", 1);
  clone3_calls();
  requeue();
  show("the process goes on", sys(NR_getpid) > 0);
  return 0;
}

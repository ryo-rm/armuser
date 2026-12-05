// SIGPIPE of a write to a pipe without readers is posted to the writing thread, not to the process: of two threads, the one that blocks it keeps it
// pending and gets EPIPE, and the other is not interrupted by it.
#include "sys.h"

static volatile long runs, handler_tid;
static long main_tid;
static void on_sigpipe(int sig) {
  (void)sig;
  handler_tid = sys(NR_gettid);
  runs++;
}
static int fds[2];
static u64 pending_now(void) {
  u64 m = 0;
  sys(NR_rt_sigpending, &m, 8);
  return m;
}
static void block(void) {
  u64 set = bit(SIGPIPE);
  sys(NR_rt_sigprocmask, 0, &set, 0, 8);
}
static void unblock(void) {
  u64 set = bit(SIGPIPE);
  sys(NR_rt_sigprocmask, 1, &set, 0, 8);
}

static u32 ctid;
static char stack[16384] __attribute__((aligned(16)));
static void other(void *arg) {
  (void)arg;
  unblock();
  show("the unblocking thread writes without a reader", sys(NR_write, fds[1], "x", 1));
  show("handler runs", runs);
  yes("it ran in the writing thread", handler_tid == sys(NR_gettid));
  yes("the pending signal of this thread", (pending_now() & bit(SIGPIPE)) != 0);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  main_tid = sys(NR_gettid);
  sys(NR_pipe2, fds, 0);
  sys(NR_close, fds[0]);
  show("handle SIGPIPE", sigaction(SIGPIPE, on_sigpipe, 0, 0));
  show("a set size of 9", sys(NR_rt_sigpending, &(u64){0}, 9));
  show("a bad address", sys(NR_rt_sigpending, 8, 8));
  block();
  show("the blocking thread writes without a reader", sys(NR_write, fds[1], "x", 1));
  show("handler runs", runs);
  yes("SIGPIPE is pending", (pending_now() & bit(SIGPIPE)) != 0);
  u64 half = ~0ul;
  show("a set size of 4", sys(NR_rt_sigpending, &half, 4));
  show_hex("the bytes of the set past the size are untouched", half);
  // The new thread has the mask of its creator, and unblocks SIGPIPE itself.
  ctid = 1;
  start_thread(stack + sizeof stack, &ctid, other, 0);
  join_thread(&ctid);
  show("handler runs after the other thread", runs);
  yes("the signal of the blocking thread is still pending", (pending_now() & bit(SIGPIPE)) != 0);
  unblock();
  show("handler runs after unblocking", runs);
  yes("it ran in the blocking thread", handler_tid == main_tid);
  yes("nothing is pending", pending_now() == 0);

  // Blocked and ignored: EPIPE and, as for any signal, the ignoring of a blocked one discards it only when the action is set.
  show("ignore SIGPIPE", sigaction(SIGPIPE, (void *)1, 0, 0));
  show("write without a reader, SIGPIPE ignored", sys(NR_write, fds[1], "x", 1));
  block();
  show("write without a reader, SIGPIPE ignored and blocked", sys(NR_write, fds[1], "x", 1));
  yes("SIGPIPE is pending", (pending_now() & bit(SIGPIPE)) != 0);
  show("handle SIGPIPE again", sigaction(SIGPIPE, on_sigpipe, 0, 0));
  unblock();
  show("handler runs", runs);
  return 0;
}

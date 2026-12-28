// PR_SET_PDEATHSIG: the signal a process asks for when the thread that made it exits. What keeps the request and what clears it, the siginfo the signal
// comes with, and that the exit of the creating thread sends it while its process goes on.
#include "sys.h"

enum { NR_setregid = 143, NR_setuid = 146, NR_setresuid = 147, NR_sigtimedwait = 137, PR_SET_PDEATHSIG = 1, PR_GET_PDEATHSIG = 2, KILL = 5 };

static long ask(int sig) { return sys(NR_prctl, PR_SET_PDEATHSIG, sig, 0, 0, 0); }
static void asked(const char *what) {
  int sig = -1;
  long r = sys(NR_prctl, PR_GET_PDEATHSIG, &sig, 0, 0, 0);
  label(what);
  num(r ? r : sig);
  end();
}

static void reap(long pid) { sys(NR_wait4, pid, 0, 0, 0); }

static void request(void) {
  asked("at the start");
  show("set 65", ask(65));
  show("set 10", ask(SIGUSR1));
  asked("asked for");
  show("get into a bad address", sys(NR_prctl, PR_GET_PDEATHSIG, 8, 0, 0, 0));
  long pid = fork();
  if (pid == 0) {
    asked("in a fork child");
    quit(0);
  }
  reap(pid);
  show("set 0", ask(0));
}

static void kept_and_cleared(char **envp) {
  long pid = fork();
  if (pid == 0) {
    ask(SIGUSR1);
    char *args[] = { "/bin/pdeathsig", "kept", 0 };
    sys(NR_execve, args[0], args, envp);
    quit(1);
  }
  reap(pid);
  pid = fork();
  if (pid == 0) {
    ask(SIGUSR1);
    sys(NR_setuid, 0);
    asked("after setuid to the same user");
    sys(NR_setuid, 65534);
    asked("after setuid to another user");
    quit(0);
  }
  reap(pid);
}

static void execute(char *stage, char **envp) {
  char *args[] = { "/bin/pdeathsig", stage, 0 };
  sys(NR_execve, args[0], args, envp);
  quit(1);
}

// An execve that leaves the real and the effective ids apart, or gives back a permitted capability, takes the request back.
static void cleared_by_execve(char **envp) {
  long pid = fork();
  if (pid == 0) {
    sys(NR_setresuid, 1000, 0, 0);
    ask(SIGUSR1);
    execute("kept", envp);
  }
  reap(pid);
  pid = fork();
  if (pid == 0) {
    sys(NR_setregid, 1000, 0);
    ask(SIGUSR1);
    execute("kept", envp);
  }
  reap(pid);
  // execve makes the file-system ids the effective ones, which is a change of one that differs.
  for (int call = 151; call <= 152; call++) { // setfsuid, setfsgid
    pid = fork();
    if (pid == 0) {
      sys(call, 1000);
      ask(SIGUSR1);
      asked("before execve");
      execute("kept", envp);
    }
    reap(pid);
  }
  pid = fork();
  if (pid == 0) {
    static u32 header[2] = { 0x20080522, 0 }, data[6];
    sys(NR_capget, header, data);
    data[0] &= ~(1u << KILL);
    data[1] &= ~(1u << KILL);
    sys(NR_capset, header, data);
    ask(SIGUSR1);
    execute("kept", envp);
  }
  reap(pid);
}

static long parent;
static void orphan(int ready) {
  u64 wanted = bit(SIGUSR1);
  sys(NR_rt_sigprocmask, 0, &wanted, 0, 8);
  ask(SIGUSR1);
  sys(NR_write, ready, "r", 1);
  static int info[32];
  struct timespec hang = { 60, 0 };
  show("the signal", sys(NR_sigtimedwait, &wanted, info, &hang, 8));
  show("its code", info[2]);
  yes("sent by the parent", info[4] == parent);
  show("its uid", info[5]);
}

static void parent_exits(void) {
  int ready[2], done[2];
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, done, 0);
  long pid = fork();
  if (pid == 0) {
    parent = sys(NR_getpid);
    char c;
    if (fork() == 0) {
      sys(NR_close, done[0]);
      orphan(ready[1]);
      yes("the child has another parent", sys(NR_getppid) != parent);
      quit(0);
    }
    sys(NR_read, ready[0], &c, 1);
    quit(0);
  }
  sys(NR_close, done[1]);
  reap(pid);
  char c;
  while (sys(NR_read, done[0], &c, 1) > 0) {}
  sys(NR_close, done[0]);
  sys(NR_close, ready[0]);
  sys(NR_close, ready[1]);
}

static int ready_[2];
static long made;
static void make_and_leave(void *arg) {
  (void)arg;
  made = fork();
  if (made == 0) {
    orphan(ready_[1]);
    yes("the parent is the same process", sys(NR_getppid) == parent);
    quit(0);
  }
  char c;
  sys(NR_read, ready_[0], &c, 1);
}
static char stack[16384] __attribute__((aligned(16)));

static void thread_exits(void) {
  long pid = fork();
  if (pid == 0) {
    static u32 tid = 1;
    parent = sys(NR_getpid);
    sys(NR_pipe2, ready_, 0);
    start_thread(stack + sizeof stack, &tid, make_and_leave, 0);
    join_thread(&tid);
    reap(made);
    quit(0);
  }
  reap(pid);
}

// A child whose maker has exited belongs to the first thread that still lives, in the order the threads were made: the exit of one made after the maker
// sends nothing.
static int heir_got[2], bystander_go[2];
static void make_child_and_leave(void *arg) {
  (void)arg;
  made = fork();
  if (made == 0) {
    u64 wanted = bit(SIGUSR1) | bit(SIGUSR2);
    sys(NR_rt_sigprocmask, 0, &wanted, 0, 8);
    ask(SIGUSR1);
    sys(NR_write, ready_[1], "r", 1);
    static int info[32];
    struct timespec hang = { 60, 0 };
    show("the maker exits", sys(NR_sigtimedwait, &wanted, info, &hang, 8));
    sys(NR_write, heir_got[1], "g", 1);
    show("a thread made after it exits", sys(NR_sigtimedwait, &wanted, info, &hang, 8));
    quit(0);
  }
  char c;
  sys(NR_read, ready_[0], &c, 1);
}
static void stand_by(void *arg) {
  (void)arg;
  char c;
  sys(NR_read, bystander_go[0], &c, 1);
}
static char stack2[16384] __attribute__((aligned(16)));
static void maker_exits_then_another(void) {
  long pid = fork();
  if (pid == 0) {
    static u32 maker = 1, other = 1;
    char c;
    sys(NR_pipe2, ready_, 0);
    sys(NR_pipe2, heir_got, 0);
    sys(NR_pipe2, bystander_go, 0);
    start_thread(stack + sizeof stack, &maker, make_child_and_leave, 0);
    start_thread(stack2 + sizeof stack2, &other, stand_by, 0);
    join_thread(&maker);
    sys(NR_read, heir_got[0], &c, 1);
    sys(NR_write, bystander_go[1], "x", 1);
    join_thread(&other);
    sys(NR_kill, made, SIGUSR2);
    reap(made);
    quit(0);
  }
  reap(pid);
}

// The parent's execve ends its other threads: a child that one of them made gets the signal, and a child that the calling thread made does not.
// The new program sends each child SIGUSR2 afterwards, so a child that got no signal says 12 in place of 10.
static int children[2];
static void waiter(const char *what) {
  int ready[2];
  sys(NR_pipe2, ready, 0);
  long pid = fork();
  if (pid == 0) {
    u64 wanted = bit(SIGUSR1) | bit(SIGUSR2);
    sys(NR_rt_sigprocmask, 0, &wanted, 0, 8);
    ask(SIGUSR1);
    sys(NR_write, ready[1], "r", 1);
    static int info[32];
    struct timespec hang = { 60, 0 };
    show(what, sys(NR_sigtimedwait, &wanted, info, &hang, 8));
    quit(0);
  }
  char c;
  sys(NR_read, ready[0], &c, 1);
  sys(NR_close, ready[0]);
  sys(NR_close, ready[1]);
  sys(NR_write, children[1], &pid, sizeof pid);
}
static void execute_reaping(char **envp) {
  sys(NR_dup3, children[0], 100, 0);
  execute("reap", envp);
}
static void reap_waiters(void) {
  for (int i = 0; i < 2; i++) {
    long pid = 0;
    sys(NR_read, 100, &pid, sizeof pid);
    sys(NR_kill, pid, SIGUSR2);
    reap(pid);
  }
}

static int made_[2];
static void make_and_stay(void *arg) {
  (void)arg;
  waiter("the parent execs in another thread than the maker");
  sys(NR_write, made_[1], "m", 1);
  for (;;) sleep_ms(1000);
}
static void make_and_execute(void *arg) {
  waiter("a thread that is not the first execs, its own child");
  execute_reaping(arg);
}

static void parent_execs(char **envp) {
  static u32 tid = 1;
  long pid = fork();
  if (pid == 0) {
    char c;
    sys(NR_pipe2, children, 0);
    sys(NR_pipe2, made_, 0);
    start_thread(stack + sizeof stack, &tid, make_and_stay, 0);
    sys(NR_read, made_[0], &c, 1);
    waiter("the parent execs in the maker");
    execute_reaping(envp);
  }
  reap(pid);
  pid = fork();
  if (pid == 0) {
    sys(NR_pipe2, children, 0);
    waiter("a thread that is not the first execs, the first thread's child");
    start_thread(stack + sizeof stack, &tid, make_and_execute, envp);
    for (;;) sleep_ms(1000);
  }
  reap(pid);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1 && same(argv[1], "reap")) {
    reap_waiters();
    return 0;
  }
  if (argc > 1) {
    asked("after execve");
    return 0;
  }
  request();
  kept_and_cleared(envp);
  parent_exits();
  thread_exits();
  maker_exits_then_another();
  cleared_by_execve(envp);
  parent_execs(envp);
  return 0;
}

// The calls of the group processes (processes, threads and scheduling), as the kernel answers them. This program holds the cases of crates/linux/src/calls/processes.rs.
#include "sys.h"

enum {
  NR_ioprio_set = 30, NR_ioprio_get = 31, NR_personality = 92, NR_set_robust_list = 99, NR_get_robust_list = 100, NR_sched_setparam = 118, NR_sched_setscheduler2 = 119,
  NR_sched_setaffinity = 122, NR_sched_getaffinity = 123, NR_sched_rr_get_interval = 127, NR_getcpu = 168, NR_sched_setattr = 274, NR_sched_getattr = 275, NR_execveat = 281,
  NR_sched_yield = 124,
};
enum { SCHED_OTHER = 0, SCHED_FIFO = 1, SCHED_RR = 2, SCHED_BATCH = 3, SCHED_IDLE = 5, SCHED_DEADLINE = 6 };
enum { BAD = 8, NOPID = 99999 };
// The macro sys splits its arguments at every comma outside parentheses, so a list of strings is wrapped.
#define ARGV(...) ((char *[]){ __VA_ARGS__, 0 })

static void robust(void) {
  u64 head = 1, size = 1;
  show("get_robust_list of this thread", sys(NR_get_robust_list, 0, &head, &size));
  yes("no list is registered at first", head == 0);
  show("the size of the list head", (long)size);
  u64 list[3] = { (u64)&list[0], 0, 0 };
  show("set_robust_list", sys(NR_set_robust_list, list, 24));
  head = size = 1;
  show("get_robust_list after set_robust_list", sys(NR_get_robust_list, 0, &head, &size));
  yes("the list is the one registered", head == (u64)list);
  show("the size of the list head again", (long)size);
  head = 1;
  show("get_robust_list by the thread id", sys(NR_get_robust_list, sys(NR_gettid), &head, &size));
  yes("the same list", head == (u64)list);
  show("get_robust_list by the process id", sys(NR_get_robust_list, sys(NR_getpid), &head, &size));
  show("get_robust_list of a negative pid", sys(NR_get_robust_list, -1, &head, &size));
  show("get_robust_list into a bad head", sys(NR_get_robust_list, 0, BAD, &size));
  show("get_robust_list into a bad size", sys(NR_get_robust_list, 0, &head, BAD));
  show("get_robust_list into two bad addresses", sys(NR_get_robust_list, 0, BAD, BAD));
  show("get_robust_list with no head", sys(NR_get_robust_list, 0, 0, &size));
  show("set_robust_list of another size", sys(NR_set_robust_list, list, 16));
  head = 1;
  sys(NR_get_robust_list, 0, &head, &size);
  yes("a refused list leaves the old one", head == (u64)list);
}

static void cpu(void) {
  u32 id = 99, node = 99;
  show("getcpu", sys(NR_getcpu, &id, &node, 0));
  show("the cpu", id);
  show("the node", node);
  id = 99;
  show("getcpu without a node", sys(NR_getcpu, &id, 0, 0));
  show("the cpu again", id);
  node = 99;
  show("getcpu without a cpu", sys(NR_getcpu, 0, &node, 0));
  show("the node again", node);
  show("getcpu without either", sys(NR_getcpu, 0, 0, 0));
  show("getcpu into a bad cpu", sys(NR_getcpu, BAD, &node, 0));
  show("getcpu into a bad node", sys(NR_getcpu, &id, BAD, 0));
  show("getcpu with the old cache argument", sys(NR_getcpu, &id, &node, BAD));
}

static void affinity(void) {
  u64 mask = 0;
  show("sched_getaffinity", sys(NR_sched_getaffinity, 0, 8, &mask));
  show_hex("the mask", mask);
  mask = 1;
  show("sched_setaffinity to the cpu there is", sys(NR_sched_setaffinity, 0, 8, &mask));
  mask = 0;
  show("sched_setaffinity to no cpu", sys(NR_sched_setaffinity, 0, 8, &mask));
  mask = 2;
  show("sched_setaffinity to a cpu that is not there", sys(NR_sched_setaffinity, 0, 8, &mask));
  mask = 3;
  show("sched_setaffinity to cpus of which one is there", sys(NR_sched_setaffinity, 0, 8, &mask));
  mask = ~0ul;
  show("sched_setaffinity to every bit", sys(NR_sched_setaffinity, 0, 8, &mask));
  mask = 1;
  show("sched_setaffinity with a size of 0", sys(NR_sched_setaffinity, 0, 0, &mask));
  show("sched_setaffinity with a size of 1", sys(NR_sched_setaffinity, 0, 1, &mask));
  show("sched_setaffinity with a size of 4", sys(NR_sched_setaffinity, 0, 4, &mask));
  show("sched_setaffinity with a size of 7", sys(NR_sched_setaffinity, 0, 7, &mask));
  u64 two[2] = { 1, 0 };
  show("sched_setaffinity with a size of 16", sys(NR_sched_setaffinity, 0, 16, two));
  two[1] = 1;
  show("sched_setaffinity with a size of 16 and a bit above", sys(NR_sched_setaffinity, 0, 16, two));
  show("sched_setaffinity with a huge size", sys(NR_sched_setaffinity, 0, 1ul << 40, &mask));
  show("sched_setaffinity with a negative size", sys(NR_sched_setaffinity, 0, -1, &mask));
  show("sched_setaffinity from a bad address", sys(NR_sched_setaffinity, 0, 8, BAD));
  show("sched_setaffinity from a null address", sys(NR_sched_setaffinity, 0, 8, 0));
  show("sched_setaffinity by the process id", sys(NR_sched_setaffinity, sys(NR_getpid), 8, &mask));
  show("sched_setaffinity by the thread id", sys(NR_sched_setaffinity, sys(NR_gettid), 8, &mask));
  show("sched_setaffinity of a negative pid", sys(NR_sched_setaffinity, -1, 8, &mask));
  mask = 0;
  sys(NR_sched_getaffinity, 0, 8, &mask);
  show_hex("the mask after the changes", mask);
}

struct attr {
  u32 size, policy;
  u64 flags;
  int nice;
  u32 priority;
  u64 runtime, deadline, period;
  u32 util_min, util_max;
};

static void show_attr(const struct attr *a) {
  show("the size", a->size);
  show("the policy", a->policy);
  show_hex("the flags", a->flags);
  show("the nice value", a->nice);
  show("the priority", a->priority);
  show("the runtime", (long)a->runtime);
  show("the deadline", (long)a->deadline);
  show("the period", (long)a->period);
  show("the util_min", a->util_min);
  show("the util_max", a->util_max);
}

static void scheduler(void) {
  int prio = 0;
  show("sched_setparam of this process to 0", sys(NR_sched_setparam, 0, &prio));
  prio = 1;
  show("sched_setparam to 1 under the ordinary policy", sys(NR_sched_setparam, 0, &prio));
  prio = -1;
  show("sched_setparam to -1", sys(NR_sched_setparam, 0, &prio));
  prio = 0;
  show("sched_setparam without a buffer", sys(NR_sched_setparam, 0, 0));
  show("sched_setparam from a bad address", sys(NR_sched_setparam, 0, BAD));
  show("sched_setparam of a negative pid", sys(NR_sched_setparam, -1, &prio));
  show("sched_setparam by the process id", sys(NR_sched_setparam, sys(NR_getpid), &prio));
  show("sched_setparam by the thread id", sys(NR_sched_setparam, sys(NR_gettid), &prio));

  show("sched_setscheduler to the ordinary policy", sys(NR_sched_setscheduler2, 0, SCHED_OTHER, &prio));
  show("sched_setscheduler to the ordinary policy by the pid", sys(NR_sched_setscheduler2, sys(NR_getpid), SCHED_OTHER, &prio));
  prio = 1;
  show("sched_setscheduler to the ordinary policy with priority 1", sys(NR_sched_setscheduler2, 0, SCHED_OTHER, &prio));
  show("sched_setscheduler to FIFO with priority 0", sys(NR_sched_setscheduler2, 0, SCHED_FIFO, (int[]){ 0 }));
  show("sched_setscheduler to FIFO with priority 100", sys(NR_sched_setscheduler2, 0, SCHED_FIFO, (int[]){ 100 }));
  show("sched_setscheduler to RR with priority 100", sys(NR_sched_setscheduler2, 0, SCHED_RR, (int[]){ 100 }));
  show("sched_setscheduler to batch with priority 1", sys(NR_sched_setscheduler2, 0, SCHED_BATCH, &prio));
  show("sched_setscheduler to idle with priority 1", sys(NR_sched_setscheduler2, 0, SCHED_IDLE, &prio));
  prio = 0;
  show("sched_setscheduler to deadline", sys(NR_sched_setscheduler2, 0, SCHED_DEADLINE, &prio));
  show("sched_setscheduler to policy 4", sys(NR_sched_setscheduler2, 0, 4, &prio));
  show("sched_setscheduler to policy 8", sys(NR_sched_setscheduler2, 0, 8, &prio));
  show("sched_setscheduler to policy -1", sys(NR_sched_setscheduler2, 0, -1, &prio));
  show("sched_setscheduler to the ordinary policy without a buffer", sys(NR_sched_setscheduler2, 0, SCHED_OTHER, 0));
  show("sched_setscheduler from a bad address", sys(NR_sched_setscheduler2, 0, SCHED_OTHER, BAD));
  show("sched_setscheduler of a negative pid", sys(NR_sched_setscheduler2, -1, SCHED_OTHER, &prio));
  show("sched_getscheduler after the changes", sys(NR_sched_getscheduler, 0));

  struct attr a = { 0 };
  a.size = sizeof a;
  show("sched_getattr", sys(NR_sched_getattr, 0, &a, sizeof a, 0));
  show_attr(&a);
  struct attr small = { 0 };
  show("sched_getattr into 48 bytes", sys(NR_sched_getattr, 0, &small, 48, 0));
  show("the size of 48", small.size);
  show("sched_getattr into 47 bytes", sys(NR_sched_getattr, 0, &small, 47, 0));
  show("sched_getattr into 0 bytes", sys(NR_sched_getattr, 0, &small, 0, 0));
  struct attr big[2] = { { 0 } };
  show("sched_getattr into 112 bytes", sys(NR_sched_getattr, 0, big, 112, 0));
  show("the size of 112", big[0].size);
  show("sched_getattr with a flag", sys(NR_sched_getattr, 0, &a, sizeof a, 1));
  show("sched_getattr without a buffer", sys(NR_sched_getattr, 0, 0, sizeof a, 0));
  show("sched_getattr into a bad address", sys(NR_sched_getattr, 0, BAD, sizeof a, 0));
  show("sched_getattr of a negative pid", sys(NR_sched_getattr, -1, &a, sizeof a, 0));
  show("sched_getattr by the process id", sys(NR_sched_getattr, sys(NR_getpid), &a, sizeof a, 0));

  struct attr set = { 0 };
  set.size = sizeof set;
  show("sched_setattr to the ordinary policy", sys(NR_sched_setattr, 0, &set, 0));
  set.size = 48;
  show("sched_setattr with a size of 48", sys(NR_sched_setattr, 0, &set, 0));
  set.size = 0;
  show("sched_setattr with a size of 0", sys(NR_sched_setattr, 0, &set, 0));
  set.size = 47;
  show("sched_setattr with a size of 47", sys(NR_sched_setattr, 0, &set, 0));
  set.size = 56;
  show("the size it names for 47", set.size);
  set.size = 56;
  show("sched_setattr with a flag", sys(NR_sched_setattr, 0, &set, 1));
  show("sched_setattr with the flag bits of the kernel", sys(NR_sched_setattr, 0, &set, 0x80000000ul));
  set.policy = 4;
  show("sched_setattr to policy 4", sys(NR_sched_setattr, 0, &set, 0));
  set.policy = 99;
  show("sched_setattr to policy 99", sys(NR_sched_setattr, 0, &set, 0));
  set.policy = SCHED_OTHER;
  set.priority = 1;
  show("sched_setattr with priority 1 and the ordinary policy", sys(NR_sched_setattr, 0, &set, 0));
  set.priority = 0;
  set.nice = 20;
  set.nice = -21;
  set.nice = 0;
  set.flags = 0x80;
  show("sched_setattr with an attr flag of 0x80", sys(NR_sched_setattr, 0, &set, 0));
  set.flags = 0x7;
  set.flags = 0;
  show("sched_setattr without a buffer", sys(NR_sched_setattr, 0, 0, 0));
  show("sched_setattr from a bad address", sys(NR_sched_setattr, 0, BAD, 0));
  show("sched_setattr of a negative pid", sys(NR_sched_setattr, -1, &set, 0));
  show("sched_setattr by the process id", sys(NR_sched_setattr, sys(NR_getpid), &set, 0));
  u64 oversize[1024] = { 0 };
  oversize[0] = 5000;
  show("sched_setattr with a size over a page", sys(NR_sched_setattr, 0, oversize, 0));
  show("the size it names", (long)(oversize[0] & 0xffffffff));
  oversize[0] = 4096;
  show("sched_setattr with a size of a page", sys(NR_sched_setattr, 0, oversize, 0));
  oversize[0] = 64;
  oversize[7] = 1;
  show("sched_setattr with a size of 64 and a byte set past the known ones", sys(NR_sched_setattr, 0, oversize, 0));
  oversize[7] = 0;
  show("sched_setattr with a size of 64 and zeros past the known ones", sys(NR_sched_setattr, 0, oversize, 0));

  struct timespec ts = { -1, -1 };
  show("sched_rr_get_interval", sys(NR_sched_rr_get_interval, 0, &ts));
  show("the seconds", ts.sec);
  show("the nanoseconds", ts.nsec);
  show("sched_rr_get_interval by the process id", sys(NR_sched_rr_get_interval, sys(NR_getpid), &ts));
  show("sched_rr_get_interval of a negative pid", sys(NR_sched_rr_get_interval, -1, &ts));
  show("sched_rr_get_interval into a bad address", sys(NR_sched_rr_get_interval, 0, BAD));
  show("sched_rr_get_interval without a buffer", sys(NR_sched_rr_get_interval, 0, 0));
}

static void ioprio(void) {
  enum { WHO_PROCESS = 1, WHO_PGRP = 2, WHO_USER = 3 };
  show("ioprio_get of this process", sys(NR_ioprio_get, WHO_PROCESS, 0));
  show("ioprio_get by the process id", sys(NR_ioprio_get, WHO_PROCESS, sys(NR_getpid)));
  show("ioprio_get by the thread id", sys(NR_ioprio_get, WHO_PROCESS, sys(NR_gettid)));
  show("ioprio_get of a negative pid", sys(NR_ioprio_get, WHO_PROCESS, -1));
  show("ioprio_get of the process group", sys(NR_ioprio_get, WHO_PGRP, 0));
  show("ioprio_get of the user", sys(NR_ioprio_get, WHO_USER, 0));
  show("ioprio_get of who 0", sys(NR_ioprio_get, 0, 0));
  show("ioprio_get of who 4", sys(NR_ioprio_get, 4, 0));
  show("ioprio_get of who -1", sys(NR_ioprio_get, -1, 0));
  show("ioprio_set to the default", sys(NR_ioprio_set, WHO_PROCESS, 0, 0));
  show("ioprio_get after", sys(NR_ioprio_get, WHO_PROCESS, 0));
  show("ioprio_set to class 4", sys(NR_ioprio_set, WHO_PROCESS, 0, 4 << 13));
  show("ioprio_set to class 0 with a level", sys(NR_ioprio_set, WHO_PROCESS, 0, 3));
  show("ioprio_set of the process group to the default", sys(NR_ioprio_set, WHO_PGRP, 0, 0));
  show("ioprio_set of the user to the default", sys(NR_ioprio_set, WHO_USER, 0, 0));
  show("ioprio_set to class 7", sys(NR_ioprio_set, WHO_PROCESS, 0, 7 << 13));
  show("ioprio_set to a negative value", sys(NR_ioprio_set, WHO_PROCESS, 0, -1));
  show("ioprio_set of who 0", sys(NR_ioprio_set, 0, 0, (2 << 13) | 4));
  show("ioprio_set of a negative pid", sys(NR_ioprio_set, WHO_PROCESS, -1, (2 << 13) | 4));
  show("ioprio_set of the pid with the default", sys(NR_ioprio_set, WHO_PROCESS, sys(NR_getpid), 0));
  show("ioprio_get at the end", sys(NR_ioprio_get, WHO_PROCESS, 0));
}

static void persona(void) {
  show("personality query", sys(NR_personality, 0xffffffff));
  show("personality of the ordinary one", sys(NR_personality, 0));
  show("personality of the 32-bit one with other bits", sys(NR_personality, 0x10008));
  show("personality query after", sys(NR_personality, 0xffffffff));
  show("personality back to 0", sys(NR_personality, 0));
  show("personality query at the end", sys(NR_personality, 0xffffffff));
  show("personality of the high bits", sys(NR_personality, 0x100000000ul));
  show("personality query after the high bits", sys(NR_personality, 0xffffffff));
  sys(NR_personality, 0);
}

static char *const none[] = { 0 };
static void execs(int argc, char **argv) {
  (void)argc;
  (void)argv;
  show("execveat of a missing file", sys(NR_execveat, AT_FDCWD, "/missing", ARGV("x"), none, 0));
  show("execveat of a directory", sys(NR_execveat, AT_FDCWD, "/dir", ARGV("x"), none, 0));
  show("execveat of a file without x", sys(NR_execveat, AT_FDCWD, "/file.txt", ARGV("x"), none, 0));
  show("execveat with a flag of no meaning", sys(NR_execveat, AT_FDCWD, "/bin/processes", ARGV("x"), none, 2));
  show("execveat with a flag of no meaning and a missing file", sys(NR_execveat, AT_FDCWD, "/missing", ARGV("x"), none, 2));
  show("execveat of a relative path from a bad descriptor", sys(NR_execveat, 77, "bin/processes", ARGV("x"), none, 0));
  show("execveat of an absolute path from a bad descriptor", sys(NR_execveat, 77, "/missing", ARGV("x"), none, 0));
  show("execveat of an empty path", sys(NR_execveat, AT_FDCWD, "", ARGV("x"), none, 0));
  show("execveat of a bad path", sys(NR_execveat, AT_FDCWD, 8, ARGV("x"), none, 0));
  show("execveat of a bad argument vector", sys(NR_execveat, AT_FDCWD, "/bin/processes", 8, none, 0));
  show("execveat of a bad environment", sys(NR_execveat, AT_FDCWD, "/bin/processes", ARGV("x"), 8, 0));
  int fd = (int)sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY, 0);
  show("execveat of an absolute path from a directory", sys(NR_execveat, fd, "/missing", ARGV("x"), none, 0));
  int file = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("execveat of a path from a file", sys(NR_execveat, file, "x", ARGV("x"), none, 0));
  long pid = fork();
  if (pid == 0) {
    sys(NR_execveat, AT_FDCWD, "/bin/processes", ARGV("/bin/processes", "child"), none, 0);
    quit(99);
  }
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the child of an execveat by the working directory", (u64)status);
  pid = fork();
  if (pid == 0) {
    sys(NR_execveat, 77, "/bin/processes", ARGV("/bin/processes", "child"), none, 0);
    quit(99);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the child of an execveat of an absolute path from a bad descriptor", (u64)status);
  pid = fork();
  if (pid == 0) {
    sys(NR_execveat, fd, "/bin/processes", ARGV("/bin/processes", "child"), none, 0);
    quit(99);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the child of an execveat of an absolute path from a directory", (u64)status);
}

// vfork as the kernel makes it: the child runs on the memory of the caller, which waits until the child execs or exits. The entry has no frame of its own, so
// that the child returns from it as the parent does.
__asm__(".text\n.global raw_vfork\nraw_vfork:\n  mov x8, #220\n  mov x0, #0x4111\n  mov x1, #0\n  mov x2, #0\n  mov x3, #0\n  mov x4, #0\n  svc #0\n  ret\n");
long raw_vfork(void) __attribute__((returns_twice));
static volatile long stored;
static void vforks(char **envp) {
  int status = -1;
  int fds[2];
  stored = 0;
  long pid = raw_vfork();
  if (pid == 0) {
    stored = 7;
    quit(3);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("the word the child of a vfork stored", stored);
  show_hex("the status of that child", (u64)status);
  sys(NR_pipe2, fds, 0);
  pid = raw_vfork();
  if (pid == 0) {
    sys(NR_sched_yield);
    sys(NR_sched_yield);
    sys(NR_sched_yield);
    sys(NR_write, fds[1], "c", 1);
    quit(0);
  }
  sys(NR_write, fds[1], "p", 1);
  sys(NR_wait4, pid, 0, 0, 0);
  char order[2] = { 0, 0 };
  long n = sys(NR_read, fds[0], order, 2);
  show_text("the bytes written by the child of a vfork and then by its parent", order, n);
  stored = 0;
  pid = raw_vfork();
  if (pid == 0) {
    stored = sys(NR_execve, "/missing", ARGV("x"), envp);
    quit(127);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("the word a failed execve of the child of a vfork left", stored);
  show_hex("the status of that child", (u64)status);
  stored = 0;
  pid = raw_vfork();
  if (pid == 0) {
    stored = 5;
    sys(NR_execve, "/bin/processes", ARGV("/bin/processes", "vexec"), envp);
    quit(99);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  show("the word stored before a successful execve of the child of a vfork", stored);
  show_hex("the status of that child", (u64)status);
}

static int child(int argc, char **argv, char **envp) {
  show("argc", argc);
  for (int i = 0; i < argc; i++) show_text("argv", argv[i], (long)len(argv[i]));
  int n = 0;
  while (envp[n]) n++;
  show("envp", n);
  char name[16] = { 0 };
  sys(NR_prctl, 16, name, 0, 0, 0);
  show_text("the name of the thread", name, (long)len(name));
  for (u64 *aux = (u64 *)(envp + n + 1); aux[0]; aux += 2)
    if (aux[0] == 31) show_text("AT_EXECFN", (const char *)aux[1], (long)len((const char *)aux[1]));
  return 42;
}

int main(int argc, char **argv, char **envp) {
  if (argc == 2 && same(argv[1], "child")) return child(argc, argv, envp);
  if (argc == 2 && same(argv[1], "vexec")) return 9;
  robust();
  cpu();
  affinity();
  scheduler();
  ioprio();
  persona();
  execs(argc, argv);
  vforks(envp);
  return 0;
}

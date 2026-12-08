// A guest of packages/linux/test/jit: a loop that runs long enough to be compiled, in the process itself ("loop"), in a forked child ("fork"),
// or in a forked child that executes this program again ("exec"). The parent of a child runs nothing often: it forks, waits and prints, so
// what an engine compiles at a threshold of some hundreds is the child's. With "wait" the loop waits first for a line on standard input,
// which is where a snapshot is taken. With "two" the process also runs a second loop that is alone in its page of code. Prints the checksum of each loop and "done".
// With "fault" the process stores the checksum of its loop to address 8 instead, which kills it with SIGSEGV: the point at which a core is written.
#include "../linux/sys.h"

enum { ROUNDS = 200000 };

__attribute__((noinline)) static u64 loop(u64 seed) {
  u64 h = seed;
  for (u64 i = 0; i < ROUNDS; i++) h = (h ^ (h >> 29)) * 0x9e3779b97f4a7c15ul + i;
  return h;
}
__attribute__((noinline, aligned(4096))) static u64 loop_apart(u64 seed) {
  u64 h = seed;
  for (u64 i = 0; i < ROUNDS; i++) h = (h ^ (h << 13)) * 0xff51afd7ed558ccdul + i;
  return h;
}
static void out(u64 v) { say("loop = "); hex(v); end(); }

int main(int argc, char **argv, char **envp) {
  const char *mode = argc > 1 ? argv[1] : "loop";
  if (same(mode, "wait")) {
    char in[8];
    sys(NR_read, 0, in, sizeof in);
    mode = "loop";
  }
  if (same(mode, "loop")) {
    out(loop(7));
    say("done");
    end();
    return 0;
  }
  if (same(mode, "fault")) *(volatile u64 *) 8 = loop(7);
  if (same(mode, "two")) {
    out(loop(7));
    out(loop_apart(5));
    say("done");
    end();
    return 0;
  }
  long pid = fork();
  if (pid == 0) {
    if (same(mode, "exec")) {
      char *args[] = { argv[0], "loop", 0 };
      sys(NR_execve, argv[0], args, envp);
      quit(127);
    }
    out(loop(11));
    quit(0);
  }
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  say("child "); num(status); end();
  say("done");
  end();
  return 0;
}

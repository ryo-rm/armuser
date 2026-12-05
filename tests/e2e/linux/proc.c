// Processes: fork, the statuses wait4 and waitid report, execve and what survives it, exit codes.
#include "sys.h"

enum { NR_setresuid = 147 };

static void show_wait(const char *what, long r, long pid, int status) {
  label(what);
  if (r < 0) {
    result(r);
  } else {
    say(r == pid ? "the child" : r == 0 ? "0" : "another pid");
    say(" status ");
    hex((u64)(u32)status);
  }
  end();
}

// The program as the child of an execve: prints what it was given and exits with 42.
static int child(int argc, char **argv, char **envp) {
  show("argc", argc);
  for (int i = 0; i < argc; i++) show_text("argv", argv[i], (long)len(argv[i]));
  int n = 0;
  while (envp[n]) n++;
  for (int i = 0; i < n; i++) show_text("envp", envp[i], (long)len(envp[i]));
  // The name of the program is the file given to execve, also when that file is a script: not its interpreter.
  char name[16] = { 0 };
  sys(NR_prctl, 16, name, 0, 0, 0);  // PR_GET_NAME
  show_text("the name of the thread", name, (long)len(name));
  for (u64 *aux = (u64 *)(envp + n + 1); aux[0]; aux += 2)
    if (aux[0] == 31) show_text("AT_EXECFN", (const char *)aux[1], (long)len((const char *)aux[1]));
  show("fd 10 without close-on-exec", sys(NR_fcntl, 10, F_GETFD));
  show("fd 11 with close-on-exec", sys(NR_fcntl, 11, F_GETFD));
  char buf[4];
  show_text("the position of fd 10 survives", buf, sys(NR_read, 10, buf, 3));
  u64 mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &mask, 8);
  show_hex("the signal mask survives", mask);
  struct ksigaction old;
  sys(NR_rt_sigaction, SIGUSR1, 0, &old, 8);
  yes("a handler goes back to the default", old.handler == 0);
  sys(NR_rt_sigaction, SIGUSR2, 0, &old, 8);
  yes("an ignored signal stays ignored", old.handler == (void *)1);
  show_oct("the umask survives", (u64)sys(NR_umask, 0));
  char cwd[32];
  show_text("the working directory survives", cwd, sys(NR_getcwd, cwd, 32) - 1);
  return 42;
}
static void handler(int sig) { (void)sig; }

static void exits(void) {
  int status = -1;
  long pid = fork();
  if (pid == 0) quit(7);
  yes("fork returns a pid to the parent", pid > 0);
  show_wait("exit 7", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  show_wait("wait again", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  show("wait without a child", sys(NR_wait4, -1, &status, 0, 0));
  show("wait without a child, WNOHANG", sys(NR_wait4, -1, &status, WNOHANG, 0));
  pid = fork();
  if (pid == 0) quit(0x1203);
  show_wait("exit 0x1203", sys(NR_wait4, -1, &status, 0, 0), pid, status);
  pid = fork();
  if (pid == 0) quit(-1);
  show_wait("exit -1", sys(NR_wait4, pid, 0, 0, 0), pid, 0);
  pid = fork();
  if (pid == 0) {
    sys(NR_kill, sys(NR_getpid), SIGKILL);
    quit(1);
  }
  show_wait("killed by SIGKILL", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  pid = fork();
  if (pid == 0) {
    sys(NR_kill, sys(NR_getpid), SIGTERM);
    quit(1);
  }
  show_wait("killed by SIGTERM", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  pid = fork();
  if (pid == 0) {
    sys(NR_kill, sys(NR_getpid), SIGUSR1);
    quit(1);
  }
  show_wait("killed by SIGUSR1", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  show("wait into a bad address without a child", sys(NR_wait4, -1, 8, 0, 0));

  // A child that is still running, then killed by its parent.
  int fds[2];
  char c;
  sys(NR_pipe2, fds, 0);
  pid = fork();
  if (pid == 0) {
    sys(NR_close, fds[1]);
    sys(NR_read, fds[0], &c, 1);   // waits until the parent is gone or kills
    quit(3);
  }
  status = -1;
  show_wait("WNOHANG of a running child", sys(NR_wait4, pid, &status, WNOHANG, 0), pid, status);
  show("wait for a pid that is no child", sys(NR_wait4, sys(NR_getpid), &status, 0, 0));
  show("kill with signal 0", sys(NR_kill, pid, 0));
  show("kill with signal 65", sys(NR_kill, pid, 65));
  show("kill SIGTERM", sys(NR_kill, pid, SIGTERM));
  show_wait("the killed child", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  show("kill a pid that is gone", sys(NR_kill, pid, 0));
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);

  // Two children: wait4 for one pid leaves the other.
  long first = fork();
  if (first == 0) quit(1);
  long second = fork();
  if (second == 0) quit(2);
  show_wait("wait for the second child", sys(NR_wait4, second, &status, 0, 0), second, status);
  show_wait("wait for any child", sys(NR_wait4, -1, &status, 0, 0), first, status);

  // waitid fills a siginfo: si_signo, si_errno, si_code, then si_pid, si_uid and si_status at 16.
  int info[32];
  pid = fork();
  if (pid == 0) quit(9);
  show("waitid P_PID WEXITED", sys(NR_waitid, 1, pid, info, WEXITED, 0));
  show("si_signo", info[0]);
  show("si_code", info[2]);
  yes("si_pid is the child", info[4] == pid);
  show("si_uid", info[5]);
  show("si_status", info[6]);
  pid = fork();
  if (pid == 0) {
    sys(NR_kill, sys(NR_getpid), SIGKILL);
    quit(1);
  }
  show("waitid P_ALL WEXITED", sys(NR_waitid, 0, 0, info, WEXITED, 0));
  show("si_code of a killed child", info[2]);
  show("si_status of a killed child", info[6]);
  show("waitid without a child", sys(NR_waitid, 0, 0, info, WEXITED, 0));
  show("waitid P_PID 0", sys(NR_waitid, 1, 0, info, WEXITED, 0));
  show("waitid P_PID -1", sys(NR_waitid, 1, -1, info, WEXITED, 0));
  // si_uid is the real user of the child, which the child may have changed.
  pid = fork();
  if (pid == 0) {
    sys(NR_setresuid, 1000, 2000, 2000);
    quit(0);
  }
  sys(NR_waitid, 1, pid, info, WEXITED, 0);
  show("si_uid of a child that became user 1000", info[5]);

  // The child of a fork: its own pid, its parent, a copy of the memory.
  static int shared = 1;
  long me = sys(NR_getpid);
  sys(NR_pipe2, fds, 0);
  pid = fork();
  if (pid == 0) {
    shared = 2;
    long facts = (sys(NR_getppid) == me) | (sys(NR_getpid) != me) << 1 | (sys(NR_gettid) == sys(NR_getpid)) << 2;
    sys(NR_write, fds[1], &facts, 8);
    quit(0);
  }
  long facts = 0;
  sys(NR_read, fds[0], &facts, 8);
  sys(NR_wait4, pid, 0, 0, 0);
  yes("the child sees its parent", facts & 1);
  yes("the child has a pid of its own", facts & 2);
  yes("the child is its own thread", facts & 4);
  show("a write of the child stays in the child", shared);
}

// A 64-byte ELF header (type, machine, the offset of the program header table and how many headers) in a new executable file.
enum { NR_truncate = 45 };
static void elf_file(const char *path, u16 type, u16 machine, u64 phoff, u16 phnum) {
  u8 h[64] = { 0x7f, 'E', 'L', 'F', 2, 1, 1 };
  *(u16 *)(h + 16) = type;
  *(u16 *)(h + 18) = machine;
  *(u32 *)(h + 20) = 1;
  *(u64 *)(h + 32) = phoff;
  *(u16 *)(h + 52) = 64;
  *(u16 *)(h + 54) = 56;
  *(u16 *)(h + 56) = phnum;
  long fd = sys(NR_openat, AT_FDCWD, path, O_CREAT | O_WRONLY | O_TRUNC, 0755);
  sys(NR_write, fd, h, 64);
  sys(NR_close, fd);
}

static void execs(char *self) {
  char *argv[] = { self, "child", "two words", "", 0 };
  char *envp[] = { "K=V", "EMPTY=", 0 };
  int status = -1;
  show("execve missing", sys(NR_execve, "/missing", argv, envp));
  show("execve a file without x", sys(NR_execve, "/file.txt", argv, envp));
  show("execve a directory", sys(NR_execve, "/dir", argv, envp));
  show("execve text with x", sys(NR_execve, "/bin/text", argv, envp));
  show("execve an empty file with x", sys(NR_execve, "/bin/empty", argv, envp));
  show("execve through a file", sys(NR_execve, "/file.txt/x", argv, envp));
  // Files that start with the ELF magic and that the kernel does not take: it says so before the program is replaced, and the caller goes on.
  elf_file("/work/e-machine", 2, 62, 64, 1);        // x86-64
  show("execve an ELF file of another machine", sys(NR_execve, "/work/e-machine", argv, envp));
  elf_file("/work/e-object", 1, 183, 64, 1);        // ET_REL
  show("execve an ELF object file", sys(NR_execve, "/work/e-object", argv, envp));
  elf_file("/work/e-table", 2, 183, 100000, 1);     // the program header table is past the end of the file
  show("execve an ELF file whose header table is outside it", sys(NR_execve, "/work/e-table", argv, envp));
  elf_file("/work/e-none", 2, 183, 64, 0);          // no program header
  show("execve an ELF file with no program header", sys(NR_execve, "/work/e-none", argv, envp));
  elf_file("/work/e-short", 2, 183, 64, 1);
  sys(NR_truncate, "/work/e-short", 4);
  show("execve a file that is only the ELF magic", sys(NR_execve, "/work/e-short", argv, envp));
  show("execve with a bad path", sys(NR_execve, 8, argv, envp));
  show("execve with a bad argv", sys(NR_execve, self, 8, envp));

  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  sys(NR_dup3, fd, 10, 0);
  sys(NR_dup3, fd, 11, O_CLOEXEC);
  sys(NR_close, fd);
  char buf[4];
  sys(NR_read, 10, buf, 4);
  u64 mask = bit(SIGUSR2) | bit(SIGTERM);
  sys(NR_rt_sigprocmask, 2, &mask, 0, 8);
  sigaction(SIGUSR1, handler, 0, 0);
  sigaction(SIGUSR2, (void *)1, 0, 0);
  sys(NR_umask, 027);
  sys(NR_chdir, "/dir");
  long pid = fork();
  if (pid == 0) {
    sys(NR_execve, self, argv, envp);
    quit(1);
  }
  show_wait("the program run by execve", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  pid = fork();
  if (pid == 0) {
    sys(NR_execve, "../bin/proc", argv, 0);   // relative to the working directory, without an environment
    quit(1);
  }
  show_wait("execve by a relative path", sys(NR_wait4, pid, &status, 0, 0), pid, status);

  // A script: the interpreter it names runs with the argument it gives, the script, and the rest of the arguments.
  show("execve of a script that is no program", sys(NR_execve, "/bin/bare", argv, envp));
  show("execve of a script with a missing interpreter", sys(NR_execve, "/bin/lost", argv, envp));
  show("execve of a script that cannot be executed", sys(NR_execve, "/bin/plain", argv, envp));
  show("execve of a script that is its own interpreter", sys(NR_execve, "/bin/loop", argv, envp));
  char *scripts[] = { "/bin/script", "/bin/spaced", "/bin/nested", "bin/script" };
  for (int i = 0; i < 4; i++) {
    pid = fork();
    if (pid == 0) {
      char *args[] = { "name", "one", "two", 0 };
      sys(NR_chdir, "/");
      sys(NR_execve, scripts[i], args, envp);
      quit(1);
    }
    label(scripts[i]);
    end();
    show_wait("the script ran", sys(NR_wait4, pid, &status, 0, 0), pid, status);
  }
}

// Process groups and sessions. The program is not a group leader on the kernel (a shell started it) and is the first process on the layer, so what is
// recorded is what a forked child does, whose group is its parent's on both.
static void groups(void) {
  int fds[2];
  char c = 0;
  long me = sys(NR_getpid), group = sys(NR_getpgid, 0), session = sys(NR_getsid, 0);
  yes("getpgid of a process that does not exist is ESRCH", sys(NR_getpgid, 999999) == -3);
  show("getsid of a process that does not exist", sys(NR_getsid, 999999));
  yes("getpgid of the process itself", sys(NR_getpgid, me) == group);
  sys(NR_pipe2, fds, 0);
  long pid = fork();
  if (pid == 0) {
    yes("the child is in the group of its parent", sys(NR_getpgid, 0) == group);
    yes("the child is in the session of its parent", sys(NR_getsid, 0) == session);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  pid = fork();
  if (pid == 0) {
    sys(NR_read, fds[0], &c, 1);
    show("setpgid to a negative group", sys(NR_setpgid, 0, -1));
    show("setpgid to a group that does not exist", sys(NR_setpgid, 0, 999999));
    show("setpgid of a process that is no child", sys(NR_setpgid, me, 0));
    show("setpgid of a process that does not exist", sys(NR_setpgid, 999999, 0));
    yes("setpgid into the group it has", sys(NR_setpgid, 0, group) == 0);
    show("setpgid to a group of its own", sys(NR_setpgid, 0, 0));
    yes("it leads a group", sys(NR_getpgid, 0) == sys(NR_getpid));
    show("setsid of a group leader", sys(NR_setsid));
    quit(0);
  }
  // The parent moves the child into a group of its own before the child runs on.
  show("setpgid of a child", sys(NR_setpgid, pid, 0));
  yes("the child leads a group", sys(NR_getpgid, pid) == pid);
  yes("the parent is where it was", sys(NR_getpgid, 0) == group);
  show("setpgid of a child into a group that exists", sys(NR_setpgid, pid, pid));
  sys(NR_write, fds[1], "g", 1);
  show("wait4 for the group of the caller, the child has left it", sys(NR_wait4, 0, 0, 0, 0));
  sys(NR_wait4, pid, 0, 0, 0);
  show("setpgid of a child that is gone", sys(NR_setpgid, pid, 0));
  pid = fork();
  if (pid == 0) {
    long own = sys(NR_getpid);
    yes("setsid returns the new session", sys(NR_setsid) == own);
    yes("it is in a session of its own", sys(NR_getsid, 0) == own);
    yes("it leads the group of the session", sys(NR_getpgid, 0) == own);
    show("setsid again", sys(NR_setsid));
    show("setpgid of a session leader", sys(NR_setpgid, 0, group));
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  // A child that joins the group of a sibling.
  long first = fork();
  if (first == 0) {
    sys(NR_read, fds[0], &c, 1);
    quit(0);
  }
  sys(NR_setpgid, first, 0);
  long second = fork();
  if (second == 0) {
    sys(NR_read, fds[0], &c, 1);
    quit(0);
  }
  show("setpgid of a child into the group of its sibling", sys(NR_setpgid, second, first));
  yes("they share a group", sys(NR_getpgid, second) == first);
  sys(NR_write, fds[1], "gg", 2);
  sys(NR_wait4, first, 0, 0, 0);
  sys(NR_wait4, second, 0, 0, 0);
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1 && same(argv[1], "child")) return child(argc, argv, envp);
  show("argc", argc);
  yes("no environment", envp[0] == 0);
  exits();
  groups();
  execs("/bin/proc");
  return 5;
}

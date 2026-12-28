// Capabilities of a process without file capabilities: capget, capset, the bounding and the ambient sets, the securebits, what a change of the user ids
// and execve do to the sets, the lines of /proc/self/status, and calls that a user of id 0 is refused once it has given the capability up.
#include "sys.h"

enum {
  NR_setgid = 144, NR_setuid = 146, NR_setresuid = 147, NR_setresgid = 149, NR_setgroups = 159, NR_setrlimit_ = 164, NR_bind_ = 200, NR_setfsuid = 151, NR_setfsgid = 152,
  PR_GET_KEEPCAPS = 7, PR_SET_KEEPCAPS = 8, PR_CAPBSET_READ = 23, PR_CAPBSET_DROP = 24, PR_GET_SECUREBITS = 27, PR_SET_SECUREBITS = 28, PR_CAP_AMBIENT = 47,
  CHOWN = 0, DAC_OVERRIDE = 1, DAC_READ_SEARCH = 2, KILL = 5, SETGID = 6, SETUID = 7, SETPCAP = 8, NET_BIND = 10, SYS_RESOURCE = 24,
};

static long ctl(long option, long a, long b) { return sys(NR_prctl, option, a, b, 0, 0); }

struct sets {
  u64 effective, permitted, inheritable;
};
static u32 header[2] = { 0x20080522, 0 };
static u32 data[6];

static struct sets get(void) {
  sys(NR_capget, header, data);
  return (struct sets){ data[0] | (u64)data[3] << 32, data[1] | (u64)data[4] << 32, data[2] | (u64)data[5] << 32 };
}
static long set(u64 effective, u64 permitted, u64 inheritable) {
  data[0] = (u32)effective;
  data[3] = (u32)(effective >> 32);
  data[1] = (u32)permitted;
  data[4] = (u32)(permitted >> 32);
  data[2] = (u32)inheritable;
  data[5] = (u32)(inheritable >> 32);
  return sys(NR_capset, header, data);
}
static void report(const char *when) {
  struct sets s = get();
  say(when);
  say(": eff ");
  hex(s.effective);
  say(" prm ");
  hex(s.permitted);
  say(" inh ");
  hex(s.inheritable);
  end();
}
static u64 cap(int c) { return 1ul << c; }

// Runs what in a child, so that each part starts with every capability.
static void apart(void (*what)(char **), char **envp) {
  long pid = fork();
  if (pid == 0) {
    what(envp);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
}
static void again(char **envp, char *stage) {
  char *args[] = { "/bin/caps", stage, 0 };
  sys(NR_execve, args[0], args, envp);
  quit(1);
}

static void status_lines(void) {
  static char text[4096];
  long fd = sys(NR_openat, AT_FDCWD, "/proc/self/status", 0, 0);
  long n = sys(NR_read, fd, text, sizeof text - 1);
  sys(NR_close, fd);
  for (long i = 0; i + 3 < n; i++) {
    if ((i == 0 || text[i - 1] == '\n') && text[i] == 'C' && text[i + 1] == 'a' && text[i + 2] == 'p') {
      long e = i;
      while (e < n && text[e] != '\n') e++;
      for (long k = i; k < e; k++) bytes(text[k] == '\t' ? " " : &text[k], 1);
      end();
    }
  }
}

static void bounding(char **envp) {
  (void)envp;
  show("read CHOWN of the bounding set", ctl(PR_CAPBSET_READ, CHOWN, 0));
  show("drop it", ctl(PR_CAPBSET_DROP, CHOWN, 0));
  show("read it", ctl(PR_CAPBSET_READ, CHOWN, 0));
  show("drop 41", ctl(PR_CAPBSET_DROP, 41, 0));
  report("after the drop");
}

static void capsets(char **envp) {
  (void)envp;
  u64 all = get().permitted;
  show("lower the effective set", set(all & ~cap(CHOWN), all, 0));
  report("lowered");
  show("raise it again", set(all, all, 0));
  show("give up a permitted capability", set(all & ~cap(KILL), all & ~cap(KILL), 0));
  show("take it back", set(all, all, 0));
  show("effective beyond permitted", set(all, all & ~cap(KILL), 0));
  report("kept");
  show("bits past the last capability", set(~0ul & ~cap(KILL), ~0ul & ~cap(KILL), 0));
  report("cut");
  show("make one inheritable", set(all & ~cap(KILL), all & ~cap(KILL), cap(NET_BIND)));
  report("inheritable");
  status_lines();
  header[1] = 1;
  show("of another process", set(0, 0, 0));
  header[1] = 0;
  show("without CAP_SETPCAP, inheritable beyond permitted", (set(0, all & ~cap(KILL), cap(NET_BIND)), set(0, all & ~cap(KILL), cap(KILL))));
  show("without CAP_SETPCAP, a bounding drop", ctl(PR_CAPBSET_DROP, CHOWN, 0));
}

static void ambient(char **envp) {
  u64 all = get().permitted;
  show("raise, not inheritable", sys(NR_prctl, PR_CAP_AMBIENT, 2, NET_BIND, 0, 0));
  set(all, all, cap(NET_BIND) | cap(CHOWN));
  show("raise", sys(NR_prctl, PR_CAP_AMBIENT, 2, NET_BIND, 0, 0));
  show("is set", sys(NR_prctl, PR_CAP_AMBIENT, 1, NET_BIND, 0, 0));
  show("lower", sys(NR_prctl, PR_CAP_AMBIENT, 3, NET_BIND, 0, 0));
  show("is set", sys(NR_prctl, PR_CAP_AMBIENT, 1, NET_BIND, 0, 0));
  show("raise again", sys(NR_prctl, PR_CAP_AMBIENT, 2, NET_BIND, 0, 0));
  show("raise a second", sys(NR_prctl, PR_CAP_AMBIENT, 2, CHOWN, 0, 0));
  set(all, all, cap(NET_BIND));
  show("no longer inheritable", sys(NR_prctl, PR_CAP_AMBIENT, 1, CHOWN, 0, 0));
  status_lines();
  show("to another user", sys(NR_setresuid, 999, 999, 999));
  report("another user");
  show("the ambient set went with the change", sys(NR_prctl, PR_CAP_AMBIENT, 1, NET_BIND, 0, 0));
  (void)envp;
}

static void ambient_exec(char **envp) {
  u64 all = get().permitted;
  set(all, all, cap(NET_BIND));
  ctl(PR_SET_KEEPCAPS, 1, 0);
  sys(NR_setresuid, 999, 999, 999);
  report("kept permitted");
  show("raise", sys(NR_prctl, PR_CAP_AMBIENT, 2, NET_BIND, 0, 0));
  again(envp, "user");
}

static void kept(char **envp) {
  u64 all = get().permitted;
  show("set keepcaps", ctl(PR_SET_KEEPCAPS, 1, 0));
  show("to another user", sys(NR_setresuid, 999, 999, 999));
  report("another user");
  show("setgroups", sys(NR_setgroups, 0, 0));
  show("raise the effective set", set(all, all, 0));
  show("setgroups", sys(NR_setgroups, 0, 0));
  again(envp, "user");
}

static void lost(char **envp) {
  (void)envp;
  show("to another user", sys(NR_setresuid, 999, 999, 999));
  report("another user");
  show("raise the effective set", set(1, 1, 0));
  show("setuid back", sys(NR_setuid, 0));
}

static void saved_root(char **envp) {
  (void)envp;
  show("effective user 999", sys(NR_setresuid, -1, 999, -1));
  report("effective 999");
  show("effective user 0", sys(NR_setresuid, -1, 0, -1));
  report("effective 0");
  sys(NR_setfsuid, 999);
  report("fsuid 999");
  sys(NR_setfsuid, 0);
  report("fsuid 0");
}

// Only setfsuid moves the file capabilities with the file-system user: a call of the setuid family that gives that user back does not, and setresuid
// and setresgid that change no id leave it.
static void fsuid_given_back(char **envp) {
  (void)envp;
  long made = sys(NR_openat, AT_FDCWD, "/work/closed", O_CREAT | O_WRONLY, 0600);
  sys(NR_close, made);
  sys(54 /* fchownat */, AT_FDCWD, "/work/closed", 999, 999, 0);
  u64 all = get().permitted;
  sys(NR_setfsuid, 1000);
  sys(NR_setfsgid, 1000);
  set(0, all, 0);
  show("setresuid that changes no id", sys(NR_setresuid, 0, -1, 0));
  show("setresgid that changes no id", sys(NR_setresgid, 0, -1, 0));
  show("file-system user", sys(NR_setfsuid, -1));
  show("file-system group", sys(NR_setfsgid, -1));
  report("kept");
  show("setuid to the same user", sys(NR_setuid, 0));
  show("file-system user", sys(NR_setfsuid, -1));
  report("after setuid");
  show("open another user's file of mode 0600", sys(NR_openat, AT_FDCWD, "/work/closed", 0, 0));
  set(all, all, 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/closed", 0);
}

static void securebits(char **envp) {
  (void)envp;
  show("securebits", ctl(PR_GET_SECUREBITS, 0, 0));
  show("set keep-caps by them", ctl(PR_SET_SECUREBITS, 1 << 4, 0));
  show("keepcaps", ctl(PR_GET_KEEPCAPS, 0, 0));
  show("lock it off", ctl(PR_SET_SECUREBITS, 1 << 5, 0));
  show("keepcaps once locked", ctl(PR_SET_KEEPCAPS, 1, 0));
  show("unlock", ctl(PR_SET_SECUREBITS, 0, 0));
  show("no setuid fixup", ctl(PR_SET_SECUREBITS, 1 << 5 | 1 << 2, 0));
  sys(NR_setresuid, 999, 999, 999);
  report("another user keeps");
  show("securebits", ctl(PR_GET_SECUREBITS, 0, 0));
}

static void exec_root(char **envp) {
  u64 all = get().permitted;
  ctl(PR_CAPBSET_DROP, CHOWN, 0);
  ctl(PR_CAPBSET_DROP, KILL, 0);
  ctl(PR_SET_KEEPCAPS, 1, 0);
  set(0, all, cap(KILL));
  report("before execve");
  again(envp, "root");
}

static void refused_(char **envp) {
  (void)envp;
  long made = sys(NR_openat, AT_FDCWD, "/work/closed", O_CREAT | O_WRONLY, 0600);
  sys(NR_close, made);
  sys(54 /* fchownat */, AT_FDCWD, "/work/closed", 999, 999, 0);
  int ready[2], gate[2];
  char c;
  sys(NR_pipe2, ready, 0);
  sys(NR_pipe2, gate, 0);
  long other = fork();
  if (other == 0) {
    sys(NR_setuid, 999);
    sys(NR_write, ready[1], "r", 1);
    sys(NR_close, gate[1]);
    sys(NR_read, gate[0], &c, 1);
    quit(0);
  }
  sys(NR_read, ready[0], &c, 1);
  u64 all = get().permitted;
  set(all & ~(cap(DAC_OVERRIDE) | cap(DAC_READ_SEARCH) | cap(KILL) | cap(SETUID) | cap(SETGID) | cap(SYS_RESOURCE) | cap(NET_BIND)), all, 0);
  show("open another user's file of mode 0600", sys(NR_openat, AT_FDCWD, "/work/closed", 0, 0));
  show("signal another user's process", sys(NR_kill, other, 0));
  show("setuid", sys(NR_setuid, 999));
  show("setgid", sys(NR_setgid, 999));
  show("setgroups", sys(NR_setgroups, 0, 0));
  u64 lower[2] = { 256, 256 }, higher[2] = { 256, 512 };
  show("lower the hard limit of descriptors", sys(NR_prlimit64, 0, 7, lower, 0));
  show("raise it again", sys(NR_prlimit64, 0, 7, higher, 0));
  u16 address[8] = { 2, 80 << 8, 0x007f, 0x0100 };
  long s = sys(NR_socket, 2, 1, 0);
  show("bind port 80", sys(NR_bind_, s, address, 16));
  set(all, all, 0);
  show("with them again, open", sys(NR_openat, AT_FDCWD, "/work/closed", 0, 0) >= 0);
  show("and signal", sys(NR_kill, other, 0));
  sys(NR_close, gate[1]);
  sys(NR_wait4, other, 0, 0, 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/closed", 0);
}

// What execve makes of the ids, the sets and AT_SECURE of a process whose real and effective ids differ, or whose effective group is not the
// file-system group.
static void ids_line(char **envp) {
  char **last = envp;
  while (*last) last++;
  u64 *aux = (u64 *)(last + 1), secure = 99;
  for (; aux[0]; aux += 2) {
    if (aux[0] == 23 /* AT_SECURE */) secure = aux[1];
  }
  u32 r, e, t;
  sys(148 /* getresuid */, &r, &e, &t);
  say("uid ");
  num(r), say(","), num(e), say(","), num(t);
  sys(150 /* getresgid */, &r, &e, &t);
  say(" gid ");
  num(r), say(","), num(e), say(","), num(t);
  say(" secure ");
  num((long)secure);
  end();
  report("the sets");
  show("ambient NET_BIND", sys(NR_prctl, PR_CAP_AMBIENT, 1, NET_BIND, 0, 0));
  show("open a file of root of mode 0600", sys(NR_openat, AT_FDCWD, "/work/closed", 0, 0) >= 0);
}
static void begin(const char *what) {
  say(what);
  end();
}
static void plain_exec(char **envp) {
  begin("execve as root");
  again(envp, "ids");
}
static void real_apart(char **envp) {
  begin("execve with real user 1000 and effective user 0");
  sys(NR_setresuid, 1000, 0, 0);
  again(envp, "ids");
}
static void group_apart(char **envp) {
  begin("execve with real group 0 and effective group 5");
  sys(NR_setresgid, 0, 5, 0);
  again(envp, "ids");
}
static void no_new_privs_kept(u64 keep, char **envp) {
  set(keep, keep, 0);
  show("no_new_privs", ctl(38 /* PR_SET_NO_NEW_PRIVS */, 1, 0));
  again(envp, "ids");
}
static void refused_gain(char **envp) {
  begin("execve under no_new_privs that would give a capability back");
  sys(NR_setresuid, 1000, 0, 0);
  no_new_privs_kept(cap(KILL), envp);
}
static void refused_gain_group(char **envp) {
  begin("the same with the group apart");
  sys(NR_setresgid, 1000, 0, 0);
  sys(NR_setresuid, 1000, 0, 0);
  no_new_privs_kept(cap(KILL), envp);
}
static void refused_group(char **envp) {
  begin("execve under no_new_privs with an effective group that is not the file-system group");
  sys(NR_setresgid, 1000, 999, 1000);
  sys(NR_setfsgid, 1000);
  no_new_privs_kept(get().permitted, envp);
}
static void ambient_group(int apart_, char **envp) {
  u64 all = get().permitted;
  ctl(PR_SET_KEEPCAPS, 1, 0);
  sys(NR_setresgid, 999, 999, 1000);
  sys(NR_setgroups, 0, 0);
  sys(NR_setresuid, 1000, 1000, 1000);
  set(all, all, cap(NET_BIND));
  sys(NR_prctl, PR_CAP_AMBIENT, 2, NET_BIND, 0, 0);
  if (apart_) sys(NR_setfsgid, 1000);
  show("file-system group", sys(NR_setfsgid, -1));
  again(envp, "ids");
}
static void ambient_kept(char **envp) {
  begin("execve with an ambient capability");
  ambient_group(0, envp);
}
static void ambient_cleared(char **envp) {
  begin("execve with an ambient capability and an effective group that is not the file-system group");
  ambient_group(1, envp);
}

// access(2) walks the path as the real user too.
static void asks(const char *who) {
  begin(who);
  show("access in a closed directory", sys(NR_faccessat, AT_FDCWD, "/work/priv/x", 1, 0));
  show("access through a link into it", sys(NR_faccessat, AT_FDCWD, "/work/into", 1, 0));
  show("access of its name after ..", sys(NR_faccessat, AT_FDCWD, "/work/priv/../priv/x", 1, 0));
  show("with AT_EACCESS", sys(NR_faccessat2, AT_FDCWD, "/work/priv/x", 1, 0x200));
  show("open it afterwards", sys(NR_openat, AT_FDCWD, "/work/priv/x", 0, 0) >= 0);
}
static void real_walk(char **envp) {
  (void)envp;
  sys(NR_setresuid, 1000, 0, 0);
  asks("real user 1000, effective user 0");
}
static void effective_walk(char **envp) {
  (void)envp;
  sys(NR_setresuid, 0, 1000, 0);
  asks("real user 0, effective user 1000");
}
static void permitted_walk(char **envp) {
  (void)envp;
  set(0, get().permitted, 0);
  asks("real user 0 with an empty effective set");
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1 && same(argv[1], "ids")) {
    ids_line(envp);
    return 0;
  }
  if (argc > 1) {
    report(same(argv[1], "root") ? "root after execve" : "a user after execve");
    show("keepcaps after execve", ctl(PR_GET_KEEPCAPS, 0, 0));
    status_lines();
    return 0;
  }
  report("at the start");
  status_lines();
  apart(bounding, envp);
  apart(capsets, envp);
  apart(ambient, envp);
  apart(ambient_exec, envp);
  apart(kept, envp);
  apart(lost, envp);
  apart(saved_root, envp);
  apart(fsuid_given_back, envp);
  apart(securebits, envp);
  apart(exec_root, envp);
  apart(refused_, envp);
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/closed", O_CREAT | O_WRONLY, 0600));
  apart(plain_exec, envp);
  apart(real_apart, envp);
  apart(group_apart, envp);
  apart(refused_gain, envp);
  apart(refused_gain_group, envp);
  apart(refused_group, envp);
  apart(ambient_kept, envp);
  apart(ambient_cleared, envp);
  sys(NR_unlinkat, AT_FDCWD, "/work/closed", 0);
  sys(NR_mkdirat, AT_FDCWD, "/work/priv", 0700);
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/priv/x", O_CREAT | O_WRONLY, 0755));
  sys(36 /* symlinkat */, "priv/x", AT_FDCWD, "/work/into");
  apart(real_walk, envp);
  apart(effective_walk, envp);
  apart(permitted_walk, envp);
  sys(NR_unlinkat, AT_FDCWD, "/work/into", 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/priv/x", 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/priv", AT_REMOVEDIR);
  return 0;
}

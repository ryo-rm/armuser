// The calls of the group ipc (System V message queues, semaphores and shared memory), as the kernel answers them. This program holds the cases of crates/linux/src/calls/ipc.rs.
// A shared segment is attached by one process at a time here: the layer's processes have memories of their own.
#include "sys.h"

enum {
  NR_msgget = 186, NR_msgctl = 187, NR_msgrcv = 188, NR_msgsnd = 189, NR_semget = 190, NR_semctl = 191, NR_semtimedop = 192, NR_semop = 193, NR_shmget = 194, NR_shmctl = 195,
  NR_shmat = 196, NR_shmdt = 197,
  IPC_CREAT = 01000, IPC_EXCL = 02000, IPC_NOWAIT = 04000, MSG_NOERROR = 010000, MSG_EXCEPT = 020000, SEM_UNDO = 0x1000, SHM_RDONLY = 010000, SHM_RND = 020000,
  IPC_RMID = 0, IPC_SET = 1, IPC_STAT = 2, GETPID = 11, GETVAL = 12, GETALL = 13, GETNCNT = 14, GETZCNT = 15, SETVAL = 16, SETALL = 17,
};

// The answer of a call, with the two errors of this group that sys.h does not name.
static long res(const char *what, long r) {
  label(what);
  if (r == -42) say("ENOMSG"); else if (r == -43) say("EIDRM"); else result(r);
  end();
  return r;
}

struct perm { int key; u32 uid, gid, cuid, cgid, mode; u16 seq, pad; u64 u1, u2; };
struct msqds { struct perm p; long stime, rtime, ctime; u64 cbytes, qnum, qbytes; int lspid, lrpid; u64 u4, u5; };
struct semds { struct perm p; long otime, ctime; u64 nsems, u3, u4; };
struct shmds { struct perm p; u64 segsz; long atime, dtime, ctime; int cpid, lpid; u64 nattch, u4, u5; };
struct sembuf { u16 num; short op, flg; };
struct msgbuf { long type; char text[64]; };

static void show_perm(const char *what, struct perm *p) {
  label(what);
  say("key ");
  num(p->key);
  say(" uid ");
  num(p->uid);
  say(" gid ");
  num(p->gid);
  say(" cuid ");
  num(p->cuid);
  say(" cgid ");
  num(p->cgid);
  say(" mode ");
  oct(p->mode);
  end();
}
static struct msgbuf scratch;
static void handler(int sig) { (void)sig; }
static void reap(void) { sys(NR_wait4, -1, 0, 0, 0); }

static long msend(long id, long type, const char *s, u64 n, long flg) {
  struct msgbuf m = { type, { 0 } };
  for (u64 i = 0; i < n && i < sizeof m.text; i++) m.text[i] = s[i];
  return sys(NR_msgsnd, id, &m, n, flg);
}
static void mrecv(const char *what, long id, u64 size, long type, long flg) {
  struct msgbuf m = { 99, { 0 } };
  long r = sys(NR_msgrcv, id, &m, size, type, flg);
  label(what);
  if (r == -42) say("ENOMSG"); else if (r == -43) say("EIDRM"); else result(r);
  if (r >= 0) {
    say(" type ");
    num(m.type);
    say(" text ");
    text(m.text, (u64)r);
  }
  end();
}
static void mstat(const char *what, long id) {
  struct msqds d;
  long r = sys(NR_msgctl, id, IPC_STAT, &d);
  label(what);
  result(r);
  if (r >= 0) {
    say(" qnum ");
    num(d.qnum);
    say(" cbytes ");
    num(d.cbytes);
    say(" qbytes ");
    num(d.qbytes);
    say(" lspid ");
    say(d.lspid == sys(NR_getpid) ? "self" : "other");
    say(" lrpid ");
    say(d.lrpid == sys(NR_getpid) ? "self" : d.lrpid == 0 ? "none" : "other");
    say(" stime ");
    say(d.stime ? "set" : "0");
    say(" rtime ");
    say(d.rtime ? "set" : "0");
    say(" ctime ");
    say(d.ctime ? "set" : "0");
  }
  end();
}

static void messages(void) {
  long q = show("msgget IPC_PRIVATE", sys(NR_msgget, 0, IPC_CREAT | 0600));
  long q2 = sys(NR_msgget, 0, IPC_CREAT | 0600);
  show("a second private queue", q2);
  yes("the ids differ", q != q2);
  show("msgget of a key that is not there", sys(NR_msgget, 0x5e11e001, 0));
  long k = show("msgget with IPC_CREAT", sys(NR_msgget, 0x5e11e001, IPC_CREAT | 0644));
  show("msgget again with IPC_CREAT | IPC_EXCL", sys(NR_msgget, 0x5e11e001, IPC_CREAT | IPC_EXCL | 0644));
  yes("msgget again finds the same queue", sys(NR_msgget, 0x5e11e001, 0) == k);
  yes("msgget with IPC_CREAT finds it too", sys(NR_msgget, 0x5e11e001, IPC_CREAT | 0600) == k);
  struct msqds d;
  show("IPC_STAT", sys(NR_msgctl, k, IPC_STAT, &d));
  show_perm("perm", &d.p);
  mstat("stat of an empty queue", k);
  show("IPC_STAT into a bad address", sys(NR_msgctl, k, IPC_STAT, 8));
  show("msgctl with a command Linux does not have", sys(NR_msgctl, k, 99, &d));
  show("msgctl of an id that is not a queue", sys(NR_msgctl, 12345, IPC_STAT, &d));
  show("msgctl of a negative id", sys(NR_msgctl, -1, IPC_STAT, &d));

  show("msgsnd", msend(q, 1, "hello", 5, 0));
  show("msgsnd of an empty message", msend(q, 4, "", 0, 0));
  show("msgsnd of type 0", msend(q, 0, "x", 1, 0));
  show("msgsnd of a negative type", msend(q, -3, "x", 1, 0));
  show("msgsnd of 8193 bytes", sys(NR_msgsnd, q, (long)&scratch, 8193, 0));
  show("msgsnd of a huge size", sys(NR_msgsnd, q, (long)&scratch, -1, 0));
  show("msgsnd to an id that is not a queue", msend(12345, 1, "x", 1, 0));
  show("msgsnd to a negative id", msend(-1, 1, "x", 1, 0));
  show("msgsnd from a bad address", sys(NR_msgsnd, q, 8, 1, 0));
  show("msgsnd with a bad address and a size of 0", sys(NR_msgsnd, q, 8, 0, 0));
  mstat("stat of a queue with 2 messages", q);
  mrecv("msgrcv", q, 64, 0, 0);
  mrecv("msgrcv of the empty message", q, 64, 0, 0);
  mrecv("msgrcv of an empty queue with IPC_NOWAIT", q, 64, 0, IPC_NOWAIT);
  mstat("stat after the receives", q);
  show("msgrcv into a bad address", sys(NR_msgrcv, q, 8, 5, 0, IPC_NOWAIT));
  show("msgrcv of a negative size", sys(NR_msgrcv, q, (long)&scratch, -1, 0, IPC_NOWAIT));
  show("msgrcv of a bad id", sys(NR_msgrcv, 12345, (long)&scratch, 4, 0, IPC_NOWAIT));

  // The message a receive takes: by type, by the lowest type up to a limit, or the first of another type.
  msend(q, 3, "three", 5, 0);
  msend(q, 1, "one", 3, 0);
  msend(q, 2, "two", 3, 0);
  msend(q, 1, "uno", 3, 0);
  mrecv("msgrcv of type 2", q, 64, 2, 0);
  mrecv("msgrcv of type 5", q, 64, 5, IPC_NOWAIT);
  mrecv("msgrcv of the lowest type up to 2", q, 64, -2, 0);
  mrecv("msgrcv of the first message that is not of type 3", q, 64, 3, MSG_EXCEPT);
  mrecv("msgrcv of the first message", q, 64, 0, 0);
  mrecv("msgrcv of an empty queue", q, 64, 0, IPC_NOWAIT);

  // A message longer than the buffer.
  msend(q, 7, "abcdef", 6, 0);
  mrecv("msgrcv into 2 bytes", q, 2, 0, IPC_NOWAIT);
  mstat("stat after it", q);
  mrecv("msgrcv into 2 bytes with MSG_NOERROR", q, 2, 0, MSG_NOERROR | IPC_NOWAIT);
  mstat("stat after that", q);

  // The size of a queue.
  struct msqds s;
  sys(NR_msgctl, q, IPC_STAT, &s);
  s.qbytes = 10;
  show("IPC_SET of 10 bytes", sys(NR_msgctl, q, IPC_SET, &s));
  mstat("stat after IPC_SET", q);
  show("msgsnd of 6 bytes", msend(q, 1, "123456", 6, IPC_NOWAIT));
  show("msgsnd of 6 more", msend(q, 1, "123456", 6, IPC_NOWAIT));
  show("msgsnd of 4 more", msend(q, 1, "1234", 4, IPC_NOWAIT));
  show("msgsnd of 1 more", msend(q, 1, "1", 1, IPC_NOWAIT));
  s.qbytes = 0;
  show("IPC_SET of 0 bytes", sys(NR_msgctl, q, IPC_SET, &s));
  s.qbytes = 16384;
  s.p.mode = 0640;
  show("IPC_SET of the mode", sys(NR_msgctl, q, IPC_SET, &s));
  sys(NR_msgctl, q, IPC_STAT, &s);
  show_perm("perm after IPC_SET", &s.p);
  show("IPC_SET from a bad address", sys(NR_msgctl, q, IPC_SET, 8));

  // A receive that waits, and a send that waits.
  long w = sys(NR_msgget, 0, IPC_CREAT | 0600);
  long pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    msend(w, 5, "late", 4, 0);
    quit(0);
  }
  mrecv("msgrcv that waits for a send", w, 64, 0, 0);
  reap();
  mstat("lrpid after the wait", w);
  sys(NR_msgctl, w, IPC_STAT, &s);
  s.qbytes = 8;
  sys(NR_msgctl, w, IPC_SET, &s);
  msend(w, 1, "12345678", 8, 0);
  pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    struct msgbuf m;
    sys(NR_msgrcv, w, &m, 64, 0, 0);
    quit(0);
  }
  show("msgsnd that waits for room", msend(w, 2, "ab", 2, 0));
  reap();
  mrecv("what the send left", w, 64, 0, 0);
  pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    sys(NR_msgctl, w, IPC_RMID, 0);
    quit(0);
  }
  mrecv("msgrcv that waits for the queue to go", w, 64, 0, 0);
  reap();
  show("msgsnd to the queue that went", msend(w, 1, "x", 1, 0));
  show("IPC_RMID of it again", sys(NR_msgctl, w, IPC_RMID, 0));

  // A signal ends the wait whatever SA_RESTART says.
  sigaction(SIGUSR1, handler, SA_RESTART, 0);
  pid = send_signals(SIGUSR1);
  mrecv("msgrcv that a signal interrupts", q2, 64, 0, 0);
  stop_signals(pid);

  show("IPC_RMID", sys(NR_msgctl, q, IPC_RMID, 0));
  show("IPC_STAT of the queue that went", sys(NR_msgctl, q, IPC_STAT, &d));
  show("msgget of the key after the first queue went", sys(NR_msgget, 0x5e11e002, 0));
  show("IPC_RMID of the queue of a key", sys(NR_msgctl, k, IPC_RMID, 0));
  yes("the key is free again", sys(NR_msgget, 0x5e11e001, 0) == -2);
  long again = sys(NR_msgget, 0, IPC_CREAT | 0600);
  show("the id of a queue made after others were removed", again);
  yes("a new queue has an id the old one did not", again != q && again != k);
  sys(NR_msgctl, again, IPC_RMID, 0);
  sys(NR_msgctl, q2, IPC_RMID, 0);
}

static void sem_state(const char *what, long id, long n) {
  u16 v[8] = { 0 };
  long r = sys(NR_semctl, id, 0, GETALL, v);
  label(what);
  result(r);
  for (long i = 0; r >= 0 && i < n; i++) {
    say(i ? " " : " values ");
    num(v[i]);
  }
  end();
}

static void semaphores(void) {
  long s = show("semget IPC_PRIVATE of 3", sys(NR_semget, 0, 3, IPC_CREAT | 0600));
  show("semget of 0 semaphores to create", sys(NR_semget, 0, 0, IPC_CREAT | 0600));
  show("semget of -1 semaphores", sys(NR_semget, 0, -1, IPC_CREAT | 0600));
  show("semget of 32001 semaphores", sys(NR_semget, 0, 32001, IPC_CREAT | 0600));
  show("semget of a key that is not there", sys(NR_semget, 0x5e11e101, 2, 0));
  long k = show("semget with IPC_CREAT", sys(NR_semget, 0x5e11e101, 2, IPC_CREAT | 0644));
  show("semget with IPC_CREAT | IPC_EXCL", sys(NR_semget, 0x5e11e101, 2, IPC_CREAT | IPC_EXCL | 0644));
  yes("semget finds it", sys(NR_semget, 0x5e11e101, 2, 0) == k);
  yes("semget with 0 finds it", sys(NR_semget, 0x5e11e101, 0, 0) == k);
  show("semget with more semaphores than it has", sys(NR_semget, 0x5e11e101, 3, 0));
  show("semget with fewer", sys(NR_semget, 0x5e11e101, 1, 0));
  struct semds d;
  show("IPC_STAT", sys(NR_semctl, s, 0, IPC_STAT, &d));
  show_perm("perm", &d.p);
  label("stat");
  say("nsems ");
  num(d.nsems);
  say(" otime ");
  say(d.otime ? "set" : "0");
  say(" ctime ");
  say(d.ctime ? "set" : "0");
  end();
  sem_state("GETALL of fresh semaphores", s, 3);
  show("GETVAL", sys(NR_semctl, s, 1, GETVAL));
  show("GETVAL of a semaphore that is not there", sys(NR_semctl, s, 3, GETVAL));
  show("GETVAL of a negative number", sys(NR_semctl, s, -1, GETVAL));
  show("GETPID of a fresh one", sys(NR_semctl, s, 0, GETPID));
  show("GETNCNT", sys(NR_semctl, s, 0, GETNCNT));
  show("GETZCNT", sys(NR_semctl, s, 0, GETZCNT));
  show("SETVAL", sys(NR_semctl, s, 1, SETVAL, 5));
  show("GETVAL after SETVAL", sys(NR_semctl, s, 1, GETVAL));
  yes("GETPID after SETVAL is this process", sys(NR_semctl, s, 1, GETPID) == sys(NR_getpid));
  show("SETVAL of 32767", sys(NR_semctl, s, 2, SETVAL, 32767));
  show("SETVAL of 32768", sys(NR_semctl, s, 2, SETVAL, 32768));
  show("SETVAL of -1", sys(NR_semctl, s, 2, SETVAL, -1));
  show("SETVAL of a semaphore that is not there", sys(NR_semctl, s, 3, SETVAL, 1));
  u16 all[3] = { 1, 2, 3 };
  show("SETALL", sys(NR_semctl, s, 0, SETALL, all));
  sem_state("GETALL", s, 3);
  all[1] = 40000;
  show("SETALL with a value that is too large", sys(NR_semctl, s, 0, SETALL, all));
  sem_state("GETALL after the failure", s, 3);
  show("SETALL from a bad address", sys(NR_semctl, s, 0, SETALL, 8));
  show("GETALL into a bad address", sys(NR_semctl, s, 0, GETALL, 8));
  show("semctl with a command Linux does not have", sys(NR_semctl, s, 0, 99, 0));
  show("semctl of an id that is not a set", sys(NR_semctl, 12345, 0, GETVAL));
  struct semds m;
  sys(NR_semctl, s, 0, IPC_STAT, &m);
  m.p.mode = 0640;
  show("IPC_SET", sys(NR_semctl, s, 0, IPC_SET, &m));
  sys(NR_semctl, s, 0, IPC_STAT, &m);
  show_perm("perm after IPC_SET", &m.p);

  // semop: all or none.
  long z = sys(NR_semget, 0, 2, IPC_CREAT | 0600);
  struct sembuf up[2] = { { 0, 1, 0 }, { 1, 2, 0 } };
  show("semop of two additions", sys(NR_semop, z, up, 2));
  sem_state("values", z, 2);
  yes("sempid is this process", sys(NR_semctl, z, 0, GETPID) == sys(NR_getpid));
  struct sembuf one = { 0, -1, IPC_NOWAIT };
  show("semop of a subtraction", sys(NR_semop, z, &one, 1));
  show("semop of a subtraction that cannot go", sys(NR_semop, z, &one, 1));
  struct sembuf zero = { 1, 0, IPC_NOWAIT };
  show("semop that waits for zero of a value that is not", sys(NR_semop, z, &zero, 1));
  struct sembuf both[2] = { { 0, 1, 0 }, { 1, -3, IPC_NOWAIT } };
  show("semop of two where the second cannot go", sys(NR_semop, z, both, 2));
  sem_state("values after it", z, 2);
  struct sembuf over = { 1, 32767, 0 };
  show("semop that overflows", sys(NR_semop, z, &over, 1));
  struct sembuf bad = { 2, 1, 0 };
  show("semop of a semaphore that is not there", sys(NR_semop, z, &bad, 1));
  show("semop of no operations", sys(NR_semop, z, &one, 0));
  show("semop of 501 operations", sys(NR_semop, z, up, 501));
  show("semop from a bad address", sys(NR_semop, z, 8, 1));
  show("semop of a set that is not there", sys(NR_semop, 12345, &one, 1));
  show("semop of a negative id", sys(NR_semop, -1, &one, 1));
  struct sembuf neg = { 1, -2, 0 };
  show("semop to zero", sys(NR_semop, z, &neg, 1));
  show("semop that waits for zero of zero", sys(NR_semop, z, &zero, 1));
  struct timespec bad_time = { 0, 1000000000 };
  show("semtimedop with a bad timeout", sys(NR_semtimedop, z, &zero, 1, &bad_time));
  struct timespec negative = { -1, 0 };
  show("semtimedop with a negative timeout", sys(NR_semtimedop, z, &zero, 1, &negative));
  struct sembuf down = { 0, -1, 0 };
  struct sembuf plus = { 0, 1, 0 };
  struct timespec brief = { 0, 20000000 };
  show("semtimedop that times out", sys(NR_semtimedop, z, &down, 1, &brief));
  show("semtimedop of 0 operations", sys(NR_semtimedop, z, &down, 0, &brief));
  show("semtimedop that goes at once", sys(NR_semtimedop, z, &plus, 1, &brief));
  show("semtimedop with a bad timeout address", sys(NR_semtimedop, z, &down, 1, 8));
  show("semtimedop with no timeout", sys(NR_semtimedop, z, &down, 1, 0));

  // Waits.
  long pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    struct sembuf add = { 0, 1, 0 };
    sys(NR_semop, z, &add, 1);
    quit(0);
  }
  show("semop that waits for a value", sys(NR_semop, z, &down, 1));
  reap();
  sem_state("values after the wait", z, 2);
  struct sembuf wait_zero = { 0, 0, 0 };
  sys(NR_semctl, z, 0, SETVAL, 1);
  pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    sys(NR_semctl, z, 0, SETVAL, 0);
    quit(0);
  }
  show("semop that waits for zero", sys(NR_semop, z, &wait_zero, 1));
  reap();
  struct sembuf block = { 1, -1, 0 };
  pid = fork();
  if (pid == 0) {
    sleep_ms(30);
    sys(NR_semctl, z, 0, IPC_RMID);
    quit(0);
  }
  show("semop that waits for the set to go", sys(NR_semop, z, &block, 1));
  reap();
  show("IPC_RMID again", sys(NR_semctl, z, 0, IPC_RMID));
  show("semctl of the set that went", sys(NR_semctl, z, 0, GETVAL));

  struct sembuf five = { 0, -5, 0 };
  sigaction(SIGUSR1, handler, SA_RESTART, 0);
  pid = send_signals(SIGUSR1);
  show("semop that a signal interrupts", sys(NR_semop, s, &five, 1));
  stop_signals(pid);
  show("IPC_RMID", sys(NR_semctl, s, 0, IPC_RMID));
  show("the id of a set made after others were removed", sys(NR_semget, 0, 1, IPC_CREAT | 0600));
  show("IPC_RMID of the set of a key", sys(NR_semctl, k, 0, IPC_RMID));
}

static void memory(void) {
  long s = show("shmget IPC_PRIVATE", sys(NR_shmget, 0, 5000, IPC_CREAT | 0600));
  show("shmget of 0 bytes", sys(NR_shmget, 0, 0, IPC_CREAT | 0600));
  show("shmget of a size that is too large", sys(NR_shmget, 0, -1, IPC_CREAT | 0600));
  show("shmget of a key that is not there", sys(NR_shmget, 0x5e11e201, 4096, 0));
  long k = show("shmget with IPC_CREAT", sys(NR_shmget, 0x5e11e201, 4096, IPC_CREAT | 0644));
  show("shmget with IPC_CREAT | IPC_EXCL", sys(NR_shmget, 0x5e11e201, 4096, IPC_CREAT | IPC_EXCL | 0644));
  yes("shmget finds it", sys(NR_shmget, 0x5e11e201, 4096, 0) == k);
  yes("shmget of a smaller size finds it", sys(NR_shmget, 0x5e11e201, 1, 0) == k);
  show("shmget of a larger size", sys(NR_shmget, 0x5e11e201, 4097, 0));
  struct shmds d;
  show("IPC_STAT", sys(NR_shmctl, s, IPC_STAT, &d));
  show_perm("perm", &d.p);
  label("stat");
  say("segsz ");
  num(d.segsz);
  say(" nattch ");
  num(d.nattch);
  say(" cpid ");
  say(d.cpid == sys(NR_getpid) ? "self" : "other");
  say(" lpid ");
  num(d.lpid);
  say(" atime ");
  say(d.atime ? "set" : "0");
  say(" ctime ");
  say(d.ctime ? "set" : "0");
  end();
  show("shmctl with a command Linux does not have", sys(NR_shmctl, s, 99, &d));
  show("shmctl of an id that is not a segment", sys(NR_shmctl, 12345, IPC_STAT, &d));
  show("IPC_STAT into a bad address", sys(NR_shmctl, s, IPC_STAT, 8));

  show("shmat of an id that is not a segment", sys(NR_shmat, 12345, 0, 0));
  show("shmat of a negative id", sys(NR_shmat, -1, 0, 0));
  show("shmat at an address that is not aligned", sys(NR_shmat, s, 0x20000001, 0));
  long at = sys(NR_shmat, s, 0, 0);
  yes("shmat gives an address", at > 0 && (at & 4095) == 0);
  char *p = (char *)at;
  yes("the segment is zeroed", p[0] == 0 && p[4999] == 0);
  p[0] = 'a';
  p[4999] = 'z';
  sys(NR_shmctl, s, IPC_STAT, &d);
  label("stat attached");
  say("nattch ");
  num(d.nattch);
  say(" lpid ");
  say(d.lpid == sys(NR_getpid) ? "self" : "other");
  say(" atime ");
  say(d.atime ? "set" : "0");
  end();
  show("shmdt of an address that is not attached", sys(NR_shmdt, at + 4096));
  show("shmdt of 0", sys(NR_shmdt, 0));
  show("shmdt", sys(NR_shmdt, at));
  show("shmdt again", sys(NR_shmdt, at));
  sys(NR_shmctl, s, IPC_STAT, &d);
  label("stat detached");
  say("nattch ");
  num(d.nattch);
  say(" dtime ");
  say(d.dtime ? "set" : "0");
  end();
  at = sys(NR_shmat, s, 0, SHM_RDONLY);
  yes("shmat read-only gives an address", at > 0);
  p = (char *)at;
  yes("what was written is there", p[0] == 'a' && p[4999] == 'z');
  show("shmdt of the read-only attach", sys(NR_shmdt, at));
  at = sys(NR_shmat, s, 0, 0);
  yes("the segment is the same after a detach", ((char *)at)[0] == 'a');

  // The id of a segment that is removed while it is attached stays until the last detach.
  show("IPC_RMID while attached", sys(NR_shmctl, s, IPC_RMID, 0));
  sys(NR_shmctl, s, IPC_STAT, &d);
  label("stat of the segment to be removed");
  say("nattch ");
  num(d.nattch);
  say(" key ");
  num(d.p.key);
  say(" destroyed ");
  say(d.p.mode & 01000 ? "yes" : "no");
  end();
  yes("its memory is still there", ((char *)at)[4999] == 'z');
  show("shmdt of the last attach", sys(NR_shmdt, at));
  show("IPC_STAT after the last detach", sys(NR_shmctl, s, IPC_STAT, &d));
  show("shmat after the last detach", sys(NR_shmat, s, 0, 0));
  show("IPC_RMID of the segment of a key", sys(NR_shmctl, k, IPC_RMID, 0));
  yes("the key is free again", sys(NR_shmget, 0x5e11e201, 4096, 0) == -2);

  long t = sys(NR_shmget, 0, 8192, IPC_CREAT | 0600);
  struct shmds m;
  sys(NR_shmctl, t, IPC_STAT, &m);
  m.p.mode = 0640;
  show("IPC_SET", sys(NR_shmctl, t, IPC_SET, &m));
  sys(NR_shmctl, t, IPC_STAT, &m);
  show_perm("perm after IPC_SET", &m.p);
  at = sys(NR_shmat, t, 0, 0);
  ((char *)at)[8191] = 'q';
  show("shmdt", sys(NR_shmdt, at));
  sys(NR_shmctl, t, IPC_RMID, 0);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  messages();
  semaphores();
  memory();
  return 0;
}

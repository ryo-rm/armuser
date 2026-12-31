#include "sys.h"

enum { NR_msgget = 186, NR_msgctl = 187, NR_msgrcv = 188, NR_msgsnd = 189, NR_shmget = 194, NR_shmctl = 195,
       IPC_INFO = 3, MSG_INFO = 12, SHM_INFO = 14, MSG_COPY = 040000, IPC_NOWAIT = 04000 };

static void counts(int zero) {
  enum { NR_semget = 190, NR_semctl = 191, NR_semop = 193 };
  long sem = sys(NR_semget, 0, 1, 0600);
  if (sem < 0 || sys(NR_semctl, sem, 0, 16, zero)) quit(2);
  long pid = fork();
  if (pid < 0) quit(3);
  if (!pid) {
    short op[] = { 0, zero ? 0 : -1, 0 };
    quit(sys(NR_semop, sem, op, 1) == -43 ? 0 : 1);
  }
  for (int i = 0; i < 100 && sys(NR_semctl, sem, 0, 14 + zero) == 0; i++) sleep_ms(1);
  show("negative", sys(NR_semctl, sem, 0, 14));
  show("zero", sys(NR_semctl, sem, 0, 15));
  sys(NR_semctl, sem, 0, 0);
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  show("removed", status);
}

int main(int argc, char **argv, char **envp) {
  counts(0);
  counts(1);
  int msg[8] = { 0 };
  u64 shm[9] = { 0 };
  long id = sys(NR_msgget, 0, 0600), seg = sys(NR_shmget, 0, 4097, 0600);
  if (id < 0 || seg < 0) return 1;
  long data[] = { 7, 12 };
  show("send", sys(NR_msgsnd, id, data, 8, 0));
  show("blocking copy", sys(NR_msgrcv, id, data, 8, 0, MSG_COPY));
  show("copy past end", sys(NR_msgrcv, id, data, 8, 1, MSG_COPY | IPC_NOWAIT));
  show("short copy", sys(NR_msgrcv, id, data, 7, 0, MSG_COPY | IPC_NOWAIT | 010000));
  show("copy", sys(NR_msgrcv, id, data, 8, 0, MSG_COPY | IPC_NOWAIT));
  for (int i = 0; i < 2; i++) {
    yes("msg info", sys(NR_msgctl, 0, i ? MSG_INFO : IPC_INFO, msg) >= 0);
    for (int j = 0; j < 8; j++) show("msg field", msg[j]);
    memset(shm, 0, sizeof shm);
    yes("shm info", sys(NR_shmctl, 0, i ? SHM_INFO : IPC_INFO, shm) >= 0);
    for (int j = 0; j < 6; j++) { hex(shm[j]); end(); }
  }
  show("receive", sys(NR_msgrcv, id, data, 8, 7, IPC_NOWAIT));
  sys(NR_msgctl, id, 0);
  sys(NR_shmctl, seg, 0);
  return 0;
}

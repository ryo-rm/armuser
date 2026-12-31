#include "worker.h"

enum { ROUNDS = 25 };
static int pipes[THREADS][2];

static void advance(u32 *word, u32 value) {
  store(word, value);
  sys(NR_futex, word, WAKE_PRIVATE, 1);
}

static void await(u32 *word, u32 value) {
  u32 old;
  while ((old = load(word)) < value) {
    long r = sys(NR_futex, word, WAIT_PRIVATE, old, 0);
    check(r == 0 || r == -11);
  }
}

static void handler(int sig) {
  struct thread *t = current();
  u32 round = load(&t->handled) + 1;
  advance(&t->entered, round);
  await(&t->resume, round);
  advance(&t->handled, round);
}

static void body(struct thread *t) {
  for (u32 r = 1; r <= ROUNDS; r++) {
    if (t->id % 2) {
      u8 byte;
      check(sys(NR_read, pipes[t->id][0], &byte, 1) == 1 && byte == r);
    } else {
      await(&t->word, r);
    }
    check(load(&t->handled) == r);
    advance(&t->done, r);
  }
}

int main(int argc, char **argv, char **envp) {
  for (int i = 1; i < THREADS; i += 2) check(sys(NR_pipe2, pipes[i], 0) == 0);
  action(SIGUSR1, handler, SA_RESTART);
  spawn();
  for (u8 r = 1; r <= ROUNDS; r++) {
    for (int i = 0; i < THREADS; i++) check(sys(NR_tgkill, sys(NR_getpid), threads[i].tid, SIGUSR1) == 0);
    for (int i = 0; i < THREADS; i++) await(&threads[i].entered, r);
    for (int i = THREADS - 1; i >= 0; i--) advance(&threads[i].resume, r);
    // The handler itself waits. Only after it resumes can the interrupted call finish.
    for (int i = 0; i < THREADS; i++) await(&threads[i].handled, r);
    for (int i = 0; i < THREADS; i++) {
      if (i % 2) check(sys(NR_write, pipes[i][1], &r, 1) == 1);
      else advance(&threads[i].word, r);
    }
    for (int i = 0; i < THREADS; i++) await(&threads[i].done, r);
  }
  join_all();
  yes("reads and futex waits completed across handlers that wait", 1);
  return 0;
}

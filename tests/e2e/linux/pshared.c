#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CHILDREN 3
#define ROUNDS 50

static struct shared {
  pthread_mutex_t lock, robust;
  pthread_cond_t changed, started;
  pthread_barrier_t barrier;
  sem_t ready, release;
  int counter, waiting, go, done;
} *s;

static const char *name(int e) {
  return e == 0 ? "0" : e == EOWNERDEAD ? "EOWNERDEAD" : e == ENOTRECOVERABLE ? "ENOTRECOVERABLE" : e == ETIMEDOUT ? "ETIMEDOUT" : "another error";
}
static void said(const char *what, int e) { printf("%s = %s\n", what, name(e)); }
static void reap(const char *what, pid_t pid) {
  int status = 0;
  waitpid(pid, &status, 0);
  printf("%s = %d\n", what, status);
}
static struct timespec later(long ms) {
  struct timespec t;
  clock_gettime(CLOCK_REALTIME, &t);
  t.tv_nsec += ms * 1000000;
  t.tv_sec += t.tv_nsec / 1000000000;
  t.tv_nsec %= 1000000000;
  return t;
}

static void mutex_and_condition(void) {
  pid_t pid[CHILDREN];
  for (int i = 0; i < CHILDREN; i++) {
    pid[i] = fork();
    if (pid[i] == 0) {
      for (int n = 0; n < ROUNDS; n++) {
        pthread_mutex_lock(&s->lock);
        int was = s->counter;
        sched_yield();
        s->counter = was + 1;
        pthread_mutex_unlock(&s->lock);
      }
      pthread_mutex_lock(&s->lock);
      s->waiting++;
      pthread_cond_signal(&s->started);
      while (!s->go) pthread_cond_wait(&s->changed, &s->lock);
      s->done++;
      pthread_mutex_unlock(&s->lock);
      _exit(0);
    }
  }
  pthread_mutex_lock(&s->lock);
  while (s->waiting < CHILDREN) pthread_cond_wait(&s->started, &s->lock);
  printf("counter = %d\n", s->counter);
  s->go = 1;
  pthread_cond_broadcast(&s->changed);
  pthread_mutex_unlock(&s->lock);
  for (int i = 0; i < CHILDREN; i++) reap("status", pid[i]);
  printf("woken = %d\n", s->done);
}

static void named_semaphores(void) {
  mkdir("/dev", 0755);
  mkdir("/dev/shm", 01777);
  sem_t *ping = sem_open("/armuser-ping", O_CREAT | O_EXCL, 0600, 0);
  sem_t *pong = sem_open("/armuser-pong", O_CREAT | O_EXCL, 0600, 0);
  printf("sem_open = %s\n", ping != SEM_FAILED && pong != SEM_FAILED ? "yes" : "no");
  pid_t pid = fork();
  if (pid == 0) {
    sem_close(ping);
    sem_close(pong);
    sem_t *in = sem_open("/armuser-ping", 0), *out = sem_open("/armuser-pong", 0);
    for (int i = 0; i < 3; i++) {
      sem_wait(in);
      printf("ping %d\n", i);
      sem_post(out);
    }
    _exit(0);
  }
  for (int i = 0; i < 3; i++) {
    sem_post(ping);
    sem_wait(pong);
    printf("pong %d\n", i);
  }
  reap("status", pid);
  struct timespec t = later(100);
  said("a semaphore nobody posts", sem_timedwait(ping, &t) == 0 ? 0 : errno);
  sem_close(ping);
  sem_close(pong);
  sem_unlink("/armuser-ping");
  sem_unlink("/armuser-pong");
}

static void a_barrier(void) {
  pid_t pid[CHILDREN - 1];
  for (int i = 0; i < CHILDREN - 1; i++) {
    pid[i] = fork();
    if (pid[i] == 0) {
      pthread_barrier_wait(&s->barrier);
      _exit(0);
    }
  }
  int r = pthread_barrier_wait(&s->barrier);
  printf("barrier passed = %s\n", r == 0 || r == PTHREAD_BARRIER_SERIAL_THREAD ? "yes" : "no");
  for (int i = 0; i < CHILDREN - 1; i++) reap("status", pid[i]);
}

static void owner_dies(const char *how, int way, int consistent) {
  puts(how);
  pid_t pid = fork();
  if (pid == 0) {
    pthread_mutex_lock(&s->robust);
    sem_post(&s->ready);
    usleep(100000);
    if (way == 0) kill(getpid(), SIGKILL);
    if (way == 1) _exit(0);
    execl("/bin/pshared", "/bin/pshared", "child", (char *)0);
    _exit(9);
  }
  sem_wait(&s->ready);
  said("lock", pthread_mutex_lock(&s->robust));
  if (consistent) said("consistent", pthread_mutex_consistent(&s->robust));
  said("unlock", pthread_mutex_unlock(&s->robust));
  reap("status", pid);
}

static void robust_mutexes(void) {
  owner_dies("the owner is killed", 0, 1);
  said("lock again", pthread_mutex_lock(&s->robust));
  pthread_mutex_unlock(&s->robust);
  owner_dies("the owner exits", 1, 1);
  owner_dies("the owner execs", 2, 1);
  pid_t pid = fork();
  if (pid == 0) {
    pthread_mutex_lock(&s->robust);
    sem_post(&s->ready);
    sem_wait(&s->release);
    pthread_mutex_unlock(&s->robust);
    _exit(0);
  }
  sem_wait(&s->ready);
  struct timespec t = later(100);
  said("a timed lock of a held mutex", pthread_mutex_timedlock(&s->robust, &t));
  sem_post(&s->release);
  reap("status", pid);
  owner_dies("the state is not made consistent", 0, 0);
  said("lock again", pthread_mutex_lock(&s->robust));
}

static void a_timed_condition(void) {
  pthread_mutex_lock(&s->lock);
  struct timespec t = later(100);
  said("a condition nobody signals", pthread_cond_timedwait(&s->changed, &s->lock, &t));
  pthread_mutex_unlock(&s->lock);
}

int main(int argc, char **argv) {
  (void)argv;
  if (argc > 1) return 0;
  setvbuf(stdout, 0, _IONBF, 0);
  s = mmap(0, sizeof *s, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  pthread_mutexattr_t m;
  pthread_mutexattr_init(&m);
  pthread_mutexattr_setpshared(&m, PTHREAD_PROCESS_SHARED);
  pthread_mutex_init(&s->lock, &m);
  printf("robust = %s\n", name(pthread_mutexattr_setrobust(&m, PTHREAD_MUTEX_ROBUST)));
  pthread_mutex_init(&s->robust, &m);
  pthread_condattr_t c;
  pthread_condattr_init(&c);
  pthread_condattr_setpshared(&c, PTHREAD_PROCESS_SHARED);
  pthread_cond_init(&s->changed, &c);
  pthread_cond_init(&s->started, &c);
  pthread_barrierattr_t b;
  pthread_barrierattr_init(&b);
  pthread_barrierattr_setpshared(&b, PTHREAD_PROCESS_SHARED);
  pthread_barrier_init(&s->barrier, &b, CHILDREN);
  sem_init(&s->ready, 1, 0);
  sem_init(&s->release, 1, 0);
  mutex_and_condition();
  named_semaphores();
  a_barrier();
  robust_mutexes();
  a_timed_condition();
  return 0;
}

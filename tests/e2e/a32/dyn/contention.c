#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

enum { workers = 4, rounds = 64 };
static pthread_mutex_t gate = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t robust;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static unsigned ready, turn, total;

static void check(int rc) {
    if (rc) exit(1);
}

static void *worker(void *arg) {
    unsigned id = *(unsigned *)arg;
    // Main holds lock until all four workers observe contention.
    if (pthread_mutex_trylock(&lock) != EBUSY) exit(2);
    check(pthread_mutex_lock(&gate));
    ++ready;
    check(pthread_cond_signal(&changed));
    check(pthread_mutex_unlock(&gate));
    check(pthread_mutex_lock(&lock));
    for (unsigned i = 0; i < rounds; ++i) {
        while (turn != id) check(pthread_cond_wait(&changed, &lock));
        ++total;
        turn = (turn + 1) % workers;
        check(pthread_cond_broadcast(&changed));
    }
    check(pthread_mutex_unlock(&lock));
    if (id == 0) check(pthread_mutex_lock(&robust)); // Exit while owning it.
    return arg;
}

int main(void) {
    pthread_mutexattr_t attr;
    pthread_t threads[workers];
    unsigned ids[workers];
    check(pthread_mutexattr_init(&attr));
    check(pthread_mutexattr_setrobust(&attr, PTHREAD_MUTEX_ROBUST));
    check(pthread_mutex_init(&robust, &attr));
    check(pthread_mutexattr_destroy(&attr));
    check(pthread_mutex_lock(&lock));
    check(pthread_mutex_lock(&gate));
    for (unsigned i = 0; i < workers; ++i) {
        ids[i] = i;
        check(pthread_create(&threads[i], NULL, worker, &ids[i]));
    }
    while (ready != workers) check(pthread_cond_wait(&changed, &gate));
    check(pthread_mutex_unlock(&gate));
    check(pthread_mutex_unlock(&lock));
    for (unsigned i = 0; i < workers; ++i) {
        void *result;
        check(pthread_join(threads[i], &result));
        if (result != &ids[i]) return 3;
    }
    if (pthread_mutex_lock(&robust) != EOWNERDEAD) return 4;
    check(pthread_mutex_consistent(&robust));
    check(pthread_mutex_unlock(&robust));
    check(pthread_mutex_lock(&robust));
    check(pthread_mutex_unlock(&robust));
    printf("contenders=%u turns=%u owner-dead recovered\n", ready, total);
    return total != workers * rounds || turn != 0;
}

#include <pthread.h>
#include <stdio.h>

static _Thread_local volatile int local = 7;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t condition = PTHREAD_COND_INITIALIZER;
static int ready;

static void *worker(void *arg) {
    pthread_mutex_lock(&lock);
    local += 35;
    *(int *)arg = local;
    ready = 1;
    pthread_cond_signal(&condition);
    pthread_mutex_unlock(&lock);
    return arg;
}

int main(void) {
    int result = 0;
    void *joined = NULL;
    pthread_t thread;
    local = 11;
    if (pthread_mutex_lock(&lock) || pthread_create(&thread, NULL, worker, &result)) return 1;
    while (!ready)
        if (pthread_cond_wait(&condition, &lock)) return 2;
    if (pthread_mutex_unlock(&lock) || pthread_join(thread, &joined)) return 3;
    printf("tls main=%d worker=%d joined=%d\n", local, result, joined == &result);
    return local != 11 || result != 42 || joined != &result;
}

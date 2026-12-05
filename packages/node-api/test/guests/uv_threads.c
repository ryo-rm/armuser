// The thread, mutex and clock functions of libuv that some of Node's own test add-ons call (they include uv.h), on POSIX threads, from the documented
// interface of libuv. A libuv event loop is not here: an add-on that needs one is not built.
#include <pthread.h>
#include <stdint.h>
#include <time.h>

int uv_thread_create(pthread_t* tid, void (*entry)(void* arg), void* arg) {
  typedef void* (*start)(void*);
  union { void (*in)(void*); start out; } cast = { .in = entry };
  return -pthread_create(tid, 0, cast.out, arg);
}
int uv_thread_join(pthread_t* tid) { return -pthread_join(*tid, 0); }
int uv_mutex_init(pthread_mutex_t* mutex) { return -pthread_mutex_init(mutex, 0); }
void uv_mutex_destroy(pthread_mutex_t* mutex) { pthread_mutex_destroy(mutex); }
void uv_mutex_lock(pthread_mutex_t* mutex) { pthread_mutex_lock(mutex); }
void uv_mutex_unlock(pthread_mutex_t* mutex) { pthread_mutex_unlock(mutex); }
void uv_sleep(unsigned int msec) {
  struct timespec t = { msec / 1000, (long)(msec % 1000) * 1000000L };
  while (nanosleep(&t, &t) != 0) {}
}
uint64_t uv_hrtime(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}

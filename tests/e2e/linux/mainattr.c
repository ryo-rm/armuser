#define _GNU_SOURCE
#include <pthread.h>
#include <stdio.h>
int main(void) {
  pthread_attr_t attr;
  void *base; size_t size;
  if (pthread_getattr_np(pthread_self(), &attr) || pthread_attr_getstack(&attr, &base, &size)) return 1;
  puts((unsigned long)&attr - (unsigned long)base < size ? "on stack" : "outside");
  return pthread_attr_destroy(&attr);
}

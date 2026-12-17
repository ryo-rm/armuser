#include <pthread.h>
#include <stdatomic.h>

struct shared {
    _Atomic unsigned long count;
    _Atomic unsigned refs;
    _Atomic unsigned ready;
};

__attribute__((section(".text.entry"))) void locks(pthread_mutex_t *mutex, struct shared *s, unsigned long n) {
    for (; n; --n) {
        pthread_mutex_lock(mutex);
        atomic_fetch_add_explicit(&s->count, 1, memory_order_relaxed);
        atomic_fetch_add_explicit(&s->refs, 1, memory_order_relaxed);
        pthread_mutex_unlock(mutex);
        unsigned expected = 0;
        atomic_compare_exchange_strong(&s->ready, &expected, 1);
        if (atomic_fetch_sub_explicit(&s->refs, 1, memory_order_acq_rel) == 1)
            __builtin_trap();
    }
    __asm__ volatile("brk #0");
}

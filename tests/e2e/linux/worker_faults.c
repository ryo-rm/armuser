#include "worker.h"

enum { PAGE = 4096, SIZE = 2 << 20, ROUNDS = 12, SEGV = 11, NR_sigaltstack = 132, SA_ONSTACK = 0x08000000 };

static void segv(int sig, void *info, void *context) {
  u64 addr = *(u64 *)((char *)info + 16);
  check(sys(NR_mprotect, addr & ~(u64)(PAGE - 1), PAGE, 3) == 0);
  __atomic_add_fetch(&current()->handled, 1, __ATOMIC_RELEASE);
}

static void interrupt(int sig) {}

__attribute__((used)) u64 deep(int n, u64 x) {
  volatile u64 pad[256];
  for (int i = 0; i < 256; i += 32) pad[i] = x + i;
  u64 r = n ? deep(n - 1, x * 31 + 1) : x;
  for (int i = 0; i < 256; i += 32) check(pad[i] == x + i);
  return r + pad[32];
}

u64 on_stack(void *top, int n, u64 x);
__asm__(".text\n.global on_stack\non_stack:\n stp x29, x30, [sp, #-32]!\n str x19, [sp, #16]\n mov x19, sp\n mov sp, x0\n"
        " mov x0, x1\n mov x1, x2\n bl deep\n mov sp, x19\n ldr x19, [sp, #16]\n ldp x29, x30, [sp], #32\n ret\n");

static void body(struct thread *t) {
  struct { void *sp; int flags; u64 size; } stack = { stacks[t->id], 0, STACK / 2 };
  check(sys(NR_sigaltstack, &stack, 0) == 0);
  for (int r = 0; r < ROUNDS; r++) {
    volatile u8 *m = (void *)sys(NR_mmap, 0, SIZE, 3, 0x22, -1, 0);
    check((long)m > 0);
    for (int i = 0; i < 16; i++) m[i * PAGE] = (u8)(t->id + r + i);
    check(sys(NR_mprotect, m, 16 * PAGE, 1) == 0);
    for (int i = 0; i < 16; i += 2) m[i * PAGE + 1] = 7;
    sys(NR_tgkill, sys(NR_getpid), threads[(t->id + 1) % THREADS].tid, SIGUSR1);
    for (int i = 0; i < 16; i++) {
      check(m[i * PAGE] == (u8)(t->id + r + i));
      check(m[i * PAGE + 1] == (i % 2 ? 0 : 7));
    }
    check(sys(NR_munmap, m, SIZE) == 0);
    char *area = (void *)sys(NR_mmap, 0, SIZE, 3, 0x22, -1, 0);
    check((long)area > 0);
    check(on_stack(area + SIZE, 40, 5) == on_stack(area + SIZE, 40, 5));
    check(sys(NR_munmap, area, SIZE) == 0);
  }
  check(load(&t->handled) == ROUNDS * 8);
}

int main(int argc, char **argv, char **envp) {
  action(SEGV, segv, SA_SIGINFO | SA_ONSTACK);
  action(SIGUSR1, interrupt, SA_RESTART | SA_ONSTACK);
  spawn();
  for (int n = 20; n <= 1500; n += 20) check(deep(n, 9) == deep(n, 9));
  join_all();
  yes("faults retried and stacks intact across mapping changes", 1);
  return 0;
}

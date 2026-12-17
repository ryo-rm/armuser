// What the tests of linux/threads.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

constexpr uint64_t kThreadFlags = 0x3d0f00;   // pthread_create: CLONE_VM | FS | FILES | SIGHAND | THREAD | SYSVSEM | SETTLS | PARENT_SETTID | CHILD_CLEARTID
constexpr uint64_t kPlainThread = 0x10f00;    // CLONE_VM | FS | FILES | SIGHAND | THREAD
constexpr uint64_t kStacks = 0x900000;        // thread i of a test gets the 64 KiB below kStacks + i * 0x10000
constexpr uint64_t kFutexWait = 0, kFutexWake = 1, kFutexRequeue = 3, kFutexCmpRequeue = 4, kFutexWaitBitset = 9, kFutexWakeBitset = 10;
constexpr uint64_t kSaSiginfo = 4, kSaOnstack = 0x08000000, kSaResethand = 0x80000000;
constexpr uint64_t kRec = kBuf + 0x300;       // where the handlers of these tests store what they saw
constexpr uint32_t kRet = 0xd65f03c0u, kMovX19X0 = 0xaa0003f3u;
inline uint32_t ldr(unsigned rt, unsigned rn, unsigned off) { return 0xf9400000u | (off / 8) << 10 | rn << 5 | rt; }    // ldr x(rt), [x(rn), #off]
inline uint32_t ldrw(unsigned rt, unsigned rn, unsigned off) { return 0xb9400000u | (off / 4) << 10 | rn << 5 | rt; }   // ldr w(rt), [x(rn), #off]
inline uint32_t str(unsigned rt, unsigned rn, unsigned off) { return 0xf9000000u | (off / 8) << 10 | rn << 5 | rt; }    // str x(rt), [x(rn), #off]
// Stores x(reg) at addr, through x9.
inline void store(Guest &c, unsigned reg, uint64_t addr) {
  c.mov(9, addr);
  c.raw({str(reg, 9, 0)});
}
// clone of a thread, then a branch the creating thread takes: what follows runs in the new thread, up to parent(). With tid_addr the kernel
// stores the tid there and clears it when the thread exits, as pthread_create asks; the creating thread keeps the tid in x(save).
inline Guest &thread(Guest &c, unsigned save, uint64_t stack, uint64_t tid_addr = 0, uint64_t tls = 0) {
  c.sys(NR_clone, {tid_addr ? kThreadFlags : kPlainThread, stack, tid_addr, tls, tid_addr}, save);
  c.forks.push_back(c.code.size());
  c.code.push_back(0xb5000000u);    // cbnz x0, parent
  return c;
}
// A thread that exits stores its clear-child-tid word only where memory is mapped, so a test that keeps such words at kBuf starts its program with a
// zero-filled tail that reaches them.
constexpr uint64_t kWords = 0x500000;
// A branch back to the instruction at index to.
inline void back(Guest &c, size_t to) { c.code.push_back(0x14000000u | ((uint32_t) (to - c.code.size()) & 0x3ffffffu)); }
// Appends the restorer of a handler that starts at handler and returns the kernel sigaction: handler, flags, restorer, mask.
inline std::vector<uint64_t> action(Guest &c, uint64_t handler, uint64_t flags) {
  const uint64_t restorer = c.here();
  c.sys(NR_rt_sigreturn, {});
  return {handler, flags | 0x04000000, restorer, 0};   // SA_RESTORER
}
// Appends a three-argument handler that copies what a fault handler reads to kRec: the signal, si_code, si_addr; from the ucontext the fault address,
// pc, the two words of the esr record; its own sp; uc_stack.ss_sp. It then moves the saved pc past the faulting instruction and sets the saved x0 to 0x77.
inline std::vector<uint64_t> add_fault_handler(Guest &c, uint64_t flags) {
  const uint64_t handler = c.here();
  c.mov(9, kRec);
  c.raw({str(0, 9, 0),
         ldrw(10, 1, 8), str(10, 9, 8),
         ldr(10, 1, 16), str(10, 9, 16),
         ldr(10, 2, 176), str(10, 9, 24),      // sigcontext.fault_address
         ldr(10, 2, 440), str(10, 9, 32),      // sigcontext.pc
         ldr(10, 2, 992), str(10, 9, 40),      // the record after the fpsimd record: magic and size
         ldr(10, 2, 1000), str(10, 9, 48),     // its syndrome
         0x910003eau, str(10, 9, 56),          // mov x10, sp
         ldr(10, 2, 16), str(10, 9, 64),       // uc_stack.ss_sp
         ldr(10, 2, 440), 0x9100114au, str(10, 2, 440)});   // add x10, x10, #4
  c.mov(10, 0x77);
  c.raw({str(10, 2, 184), kRet});
  return action(c, handler, flags | kSaSiginfo);
}
// A list head: the first entry, the offset from an entry to its lock word, and the entry of a lock operation under way.
inline void robust_head(Proc &g, uint64_t at, uint64_t first, uint64_t offset, uint64_t pending) {
  const uint64_t head[3] = {first, offset, pending};
  g.put(at, head, 24);
}
inline void put_u64(Proc &g, uint64_t at, uint64_t v) { g.put(at, &v, 8); }
inline void put_u32(Proc &g, uint64_t at, uint32_t v) { g.put(at, &v, 4); }

inline void build_turns(Guest &c) {
  constexpr uint64_t kRounds = 1000, kRound = 2500, kIdx = kBuf + 0x100, kOut = kBuf + 0x1000;
  const auto work = [&](uint64_t id) {
    c.mov(19, kRounds);
    const size_t round = c.code.size();
    c.mov(0, kRound);
    c.raw({0xf1000400u, 0x54000001u | (((uint32_t) -1) & 0x7ffffu) << 5});   // subs x0, x0, #1; b.ne .-4
    c.mov(9, kIdx);
    c.raw({ldr(10, 9, 0)});
    c.mov(11, kOut);
    c.mov(12, '0' + id);
    c.raw({0x8b0a016bu, 0x3900016cu, 0x9100054au, str(10, 9, 0)});   // add x11, x11, x10; strb w12, [x11]; add x10, x10, #1; str x10, [x9]
    c.raw({0xf1000673u});                                             // subs x19, x19, #1
    c.code.push_back(0x54000001u | ((uint32_t) (round - c.code.size()) & 0x7ffffu) << 5);   // b.ne round
  };
  for (uint64_t i = 1; i < 3; i++) {
    thread(c, 0, kStacks - (i - 1) * 0x10000, kBuf + 8 * i);
    work(i);
    c.sys(NR_exit, {0});
    c.parent();
  }
  work(0);
  for (uint64_t i = 1; i < 3; i++) {
    const size_t top = c.code.size();
    c.mov(9, kBuf + 8 * i);
    c.raw({0xb9400122u, 0x34000002u | 7u << 5, 0xaa0903e0u, 0xd2800001u, 0xd2800003u, 0xd2800c48u, 0xd4000001u});
    back(c, top);
  }
  c.mov(9, kIdx);
  c.raw({ldr(2, 9, 0)});
  c.sys(NR_write, {1, kOut});
  c.finish();
}

// An embedder of the core alone delivers a signal to a guest thread, as an OS layer of its own does: armu_cpu_request_stop from the
// thread that sends it, then, outside the run of the target, the AArch64 Linux signal frame on the guest stack, the handler's registers and
// armu_cpu_clear_exclusive; at the rt_sigreturn of the handler, the state back from the frame. The interrupted code goes on as if nothing came.
#include <string.h>
#include <atomic>
#include <chrono>
#include <thread>
#include "core_fixture.h"
#include "thread_wait.h"

namespace {

// Encodings of the instructions the guests below use. d, n, m, t are register numbers.
uint32_t movz(int d, uint32_t imm) { return 0xd2800000 | (imm << 5) | d; }
uint32_t movn(int d) { return 0x92800000 | d; }                                   // movn xd, #0: all ones
uint32_t movi_ones(int d) { return 0x6f07e7e0 | d; }                              // movi vd.2d, #0xffffffffffffffff
uint32_t add_imm(int d, int n, uint32_t imm) { return 0x91000000 | (imm << 10) | (n << 5) | d; }
uint32_t sub_imm(int d, int n, uint32_t imm) { return 0xd1000000 | (imm << 10) | (n << 5) | d; }
uint32_t adds(int d, int n, int m) { return 0xab000000 | (m << 16) | (n << 5) | d; }
uint32_t adc(int d, int n, int m) { return 0x9a000000 | (m << 16) | (n << 5) | d; }
uint32_t cmp(int n, int m) { return 0xeb00001f | (m << 16) | (n << 5); }           // subs xzr, xn, xm
uint32_t add_2d(int d, int n, int m) { return 0x4ee08400 | (m << 16) | (n << 5) | d; }
uint32_t fadd_d(int d, int n, int m) { return 0x1e602800 | (m << 16) | (n << 5) | d; }
uint32_t ldr(int t, int n, uint32_t off) { return 0xf9400000 | ((off / 8) << 10) | (n << 5) | t; }
uint32_t str(int t, int n, uint32_t off) { return 0xf9000000 | ((off / 8) << 10) | (n << 5) | t; }
uint32_t ldxr(int t, int n) { return 0xc85f7c00 | (n << 5) | t; }
uint32_t stxr(int s, int t, int n) { return 0xc8007c00 | (s << 16) | (n << 5) | t; }
uint32_t rel19(int64_t bytes) { return ((uint32_t) (bytes / 4) & 0x7ffff) << 5; }
uint32_t cbz(int t, int64_t bytes) { return 0xb4000000 | rel19(bytes) | t; }
uint32_t cbnz(int t, int64_t bytes) { return 0xb5000000 | rel19(bytes) | t; }
uint32_t cbnz_w(int t, int64_t bytes) { return 0x35000000 | rel19(bytes) | t; }
uint32_t b_ne(int64_t bytes) { return 0x54000001 | rel19(bytes); }
uint32_t adr(int d, int64_t bytes) { return 0x10000000 | (((uint32_t) bytes & 3) << 29) | ((((uint32_t) (bytes >> 2)) & 0x7ffff) << 5) | d; }
uint32_t msr_nzcv(int t) { return 0xd51b4200 | t; }
uint32_t msr_fpcr(int t) { return 0xd51b4400 | t; }
uint32_t msr_fpsr(int t) { return 0xd51b4420 | t; }
const uint32_t kStpFpLr = 0xa9bf7bfd;   // stp x29, x30, [sp, #-16]!
const uint32_t kLdpFpLr = 0xa8c17bfd;   // ldp x29, x30, [sp], #16
const uint32_t kMovX3Sp = 0x910003e3;   // mov x3, sp
const uint32_t kRet = 0xd65f03c0, kSvc0 = 0xd4000001;
const uint64_t kNrTgkill = 131, kNrRtSigreturn = 139, kNrExit = 93, kSigPwr = 30;

// The guest's addresses: the interrupted code, the handler, the restorer (mov x8, #139; svc #0), the words the handler and the
// sender share, the sender's code, and the top of the stack of the interrupted thread.
const uint64_t kHandler = kBase + 0x400, kRestorer = kBase + 0x700, kRec = kBase + 0x800, kSender = kBase + 0x1000, kStackTop = kBase + 0xf000;
const uint64_t kAck = kRec + 32, kDone = kRec + 40;

// struct rt_sigframe of AArch64 Linux: siginfo (128 bytes), then the ucontext: uc_stack at 16, uc_sigmask at 40, and at 176 the sigcontext
// (fault_address, x0 to x30, sp, pc, pstate) whose reserved area at 288 begins with the fpsimd record (magic, size, fpsr, fpcr, v0 to v31) and
// ends with a zero record. The frame record (x29, x30) is above the frame, which is 16-byte aligned.
const uint64_t kFrameSize = 4688, kUc = 128, kRegs = kUc + 184, kFpsimd = kUc + 464;
const uint32_t kFpsimdMagic = 0x46508001;

void put_words(armu_engine *e, uint64_t at, const uint32_t *w, size_t n) { REQUIRE_EQ(armu_mem_write(e, at, w, 4 * n), ARMU_OK); }

// The thread state the embedder keeps beside its cpu: the mask and the signals waiting for it.
struct Thread {
  armu_cpu *c;
  std::atomic<uint64_t> pending{0};
  uint64_t mask = 0;
};

// Writes the frame of signal sig for the state of t at the top of its stack and enters the handler, which returns to the restorer.
// Returns the frame.
uint64_t enter_handler(armu_engine *e, Thread *t, uint64_t sig) {
  armu_cpu_state *s = armu_cpu_state_ptr(t->c);
  const uint64_t record = (s->sp - 16) & ~15ULL, frame = record - kFrameSize;
  uint8_t f[kFrameSize + 16] = {};
  auto put32 = [&f](uint64_t at, uint32_t v) { memcpy(f + at, &v, 4); };
  auto put64 = [&f](uint64_t at, uint64_t v) { memcpy(f + at, &v, 8); };
  put32(0, (uint32_t) sig);
  put32(8, (uint32_t) -6);   // si_code SI_TKILL
  put64(kUc + 24, 2);        // uc_stack.ss_flags SS_DISABLE
  put64(kUc + 40, t->mask);
  for (int i = 0; i < 31; i++) put64(kRegs + 8 * i, s->x[i]);
  put64(kRegs + 248, s->sp);
  put64(kRegs + 256, s->pc);
  put64(kRegs + 264, s->pstate);
  put32(kFpsimd, kFpsimdMagic);
  put32(kFpsimd + 4, 528);
  put32(kFpsimd + 8, s->fpsr);
  put32(kFpsimd + 12, s->fpcr);
  memcpy(f + kFpsimd + 16, s->v, sizeof s->v);
  put64(kFrameSize, s->x[29]);
  put64(kFrameSize + 8, s->x[30]);
  REQUIRE_EQ(armu_mem_write(e, frame, f, sizeof f), ARMU_OK);
  s->x[0] = sig;
  s->x[1] = frame;
  s->x[2] = frame + kUc;
  s->x[29] = record;
  s->x[30] = kRestorer;
  s->sp = frame;
  s->pc = kHandler;
  t->mask |= 1ULL << (sig - 1);
  armu_cpu_clear_exclusive(t->c);
  return frame;
}

// rt_sigreturn: the state and the mask back from the frame at sp, which the handler may have changed. tpidr_el0 is not in the frame.
void return_from_handler(armu_engine *e, Thread *t) {
  armu_cpu_state *s = armu_cpu_state_ptr(t->c);
  uint8_t f[kFrameSize] = {};
  REQUIRE_EQ(armu_mem_read(e, s->sp, f, sizeof f), ARMU_OK);
  auto get32 = [&f](uint64_t at) { uint32_t v; memcpy(&v, f + at, 4); return v; };
  auto get64 = [&f](uint64_t at) { uint64_t v; memcpy(&v, f + at, 8); return v; };
  REQUIRE_EQ(get32(kFpsimd), kFpsimdMagic);
  for (int i = 0; i < 31; i++) s->x[i] = get64(kRegs + 8 * i);
  s->sp = get64(kRegs + 248);
  s->pc = get64(kRegs + 256);
  s->pstate = (s->pstate & ~0xf0000000u) | ((uint32_t) get64(kRegs + 264) & 0xf0000000u);
  s->fpsr = get32(kFpsimd + 8) & 0x0800009fu;
  s->fpcr = get32(kFpsimd + 12) & 0x07c80000u;
  memcpy(s->v, f + kFpsimd + 16, sizeof s->v);
  t->mask = get64(kUc + 40);
  armu_cpu_clear_exclusive(t->c);
}

// The first signal that is pending and not blocked, or 0.
uint64_t next_signal(Thread *t) {
  const uint64_t ready = t->pending.load() & ~t->mask;
  if (ready == 0) return 0;
  const uint64_t sig = (uint64_t) __builtin_ctzll(ready) + 1;
  t->pending.fetch_and(~(1ULL << (sig - 1)));
  return sig;
}

// The handler: records its arguments and sp, adds one to the acknowledgement word, writes all ones over every general register, every vector
// register, NZCV, FPCR and FPSR, and returns.
void put_handler(armu_engine *e) {
  uint32_t h[96];
  size_t n = 0;
  h[n++] = kStpFpLr;
  h[n++] = adr(9, (int64_t) (kRec - (kHandler + 4)));   // the second instruction
  h[n++] = str(0, 9, 0);
  h[n++] = str(1, 9, 8);
  h[n++] = str(2, 9, 16);
  h[n++] = kMovX3Sp;
  h[n++] = str(3, 9, 24);
  h[n++] = ldr(4, 9, 32);
  h[n++] = add_imm(4, 4, 1);
  h[n++] = str(4, 9, 32);
  for (int r = 0; r < 30; r++) h[n++] = movn(r);
  for (int r = 0; r < 32; r++) h[n++] = movi_ones(r);
  h[n++] = msr_nzcv(0);
  h[n++] = msr_fpcr(0);
  h[n++] = msr_fpsr(0);
  h[n++] = kLdpFpLr;
  h[n++] = kRet;
  REQUIRE_LE(n, sizeof h / sizeof h[0]);
  put_words(e, kHandler, h, n);
  const uint32_t restorer[2] = {movz(8, (uint32_t) kNrRtSigreturn), kSvc0};
  put_words(e, kRestorer, restorer, 2);
}

// The interrupted thread: a loop whose carry flag, vector and floating-point accumulators and FPCR rounding mode live across its back edge,
// which is where a stop request takes it; then a wait for the done word, then exit. Registers the loop does not write are constants that a
// lost register would change.
const uint32_t kLoop[] = {
    adc(3, 3, 31),        // 0: x3 += C of the adds of the iteration before
    add_2d(0, 0, 1),      // v0 += v1
    fadd_d(31, 31, 30),   // d31 += d30, inexact under the rounding mode of FPCR
    adds(2, 2, 9),
    sub_imm(10, 10, 1),
    cbnz(10, -20),        // 5: back to 0, flags live
    adr(12, (int64_t) (kDone - (kBase + 24))),
    ldr(13, 12, 0),       // 7
    cbz(13, -4),
    movz(8, (uint32_t) kNrExit),
    kSvc0,
};
const uint64_t kLoopEnd = kBase + 24;

void start_state(armu_cpu_state *s, uint64_t iterations) {
  memset(s, 0, sizeof *s);
  for (int i = 0; i < 31; i++) s->x[i] = 0x1111111111111111ULL * (uint64_t) (i % 15 + 1) + (uint64_t) i;
  s->x[2] = 0;
  s->x[3] = 0;
  s->x[9] = 0x9000000000000001ULL;
  s->x[10] = iterations;
  s->sp = kStackTop;
  s->pc = kBase;
  s->tpidr_el0 = 0x7000123400ULL;
  s->fpcr = 0x00400000;   // RMode +inf
  for (int r = 0; r < 32; r++)
    for (int b = 0; b < 16; b++) s->v[r][b] = (uint8_t) (r * 16 + b + 1);
  const double tenth = 0.1, zero = 0;
  memset(s->v[30], 0, 16);
  memcpy(s->v[30], &tenth, 8);
  memset(s->v[31], 0, 16);
  memcpy(s->v[31], &zero, 8);
}

// The sender: N times tgkill(_, _, SIGPWR), then a wait until the handler has acknowledged it; then the done word, and exit.
void put_sender(armu_engine *e) {
  const uint32_t w[] = {
      movz(8, (uint32_t) kNrTgkill),   // 0
      kSvc0,
      add_imm(21, 21, 1),
      ldr(22, 20, 32),                 // 3
      cmp(22, 21),
      b_ne(-8),
      cmp(21, 19),
      b_ne(-28),
      movz(22, 1),
      str(22, 20, 40),
      movz(8, (uint32_t) kNrExit),
      kSvc0,
  };
  put_words(e, kSender, w, sizeof w / sizeof w[0]);
}

// What the thread of a cpu saw; checked on the test's thread.
struct Seen {
  int delivered = 0, in_loop = 0, returns = 0, not_clobbered = 0, other = 0;
  bool exited = false, late = false;
};

const auto kLimit = std::chrono::seconds(20);

// The embedder's thread of the interrupted cpu.
void run_target(armu_engine *e, Thread *t, Seen *seen, armu_cpu_state *final_state, const std::atomic<bool> &expired) {
  armu_cpu_state *s = armu_cpu_state_ptr(t->c);
  armu_event ev;
  for (;;) {
    if (expired.load()) { seen->late = true; return; }
    if (armu_cpu_run(t->c, 1u << 24, 0, &ev) != ARMU_OK) { seen->other++; return; }
    if (ev.kind == ARMU_EV_SYSCALL && s->x[8] == kNrRtSigreturn) {
      // The handler wrote all ones everywhere: check that it did, so that the state that follows comes from the frame alone.
      for (int i = 0; i < 29; i++) if (i != 8 && s->x[i] != ~0ULL) seen->not_clobbered++;
      for (int r = 0; r < 32; r++) for (int b = 0; b < 16; b++) if (s->v[r][b] != 0xff) seen->not_clobbered++;
      if ((s->pstate >> 28) != 0xf || s->fpcr != 0x07c80000u || s->fpsr != 0x0800009fu) seen->not_clobbered++;
      return_from_handler(e, t);
      seen->returns++;
    } else if (ev.kind == ARMU_EV_SYSCALL && s->x[8] == kNrExit) {
      *final_state = *s;
      seen->exited = true;
      return;
    } else if (!(ev.kind == ARMU_EV_YIELD)) {
      seen->other++;
      return;
    }
    if (const uint64_t sig = next_signal(t)) {
      if (s->pc >= kBase && s->pc < kLoopEnd) seen->in_loop++;
      enter_handler(e, t, sig);
      seen->delivered++;
    }
  }
}

// The embedder's thread of the sender: tgkill marks the signal pending on the target and asks it to stop.
void run_sender(armu_cpu *c, Thread *target, Seen *seen, const std::atomic<bool> &expired) {
  armu_cpu_state *s = armu_cpu_state_ptr(c);
  armu_event ev;
  for (;;) {
    if (expired.load()) { seen->late = true; return; }
    if (armu_cpu_run(c, 1u << 20, 0, &ev) != ARMU_OK) { seen->other++; return; }
    if (ev.kind == ARMU_EV_YIELD) continue;
    if (ev.kind != ARMU_EV_SYSCALL) { seen->other++; return; }
    if (s->x[8] == kNrExit) { seen->exited = true; return; }
    if (s->x[8] != kNrTgkill || s->x[2] != kSigPwr) { seen->other++; return; }
    target->pending.fetch_or(1ULL << (kSigPwr - 1));
    armu_cpu_request_stop(target->c);
    s->x[0] = 0;
    seen->delivered++;
  }
}

}  // namespace

TEST_CASE("test_a_signal_sent_from_another_thread_runs_its_handler_and_the_interrupted_loop_ends_as_without_it" * doctest::skip(kNoHostThreads)) {
  const uint64_t iterations = 1u << 22, sends = 40;
  // The same loop without signals, its done word already set.
  Fx ref; fx_new(&ref);
  put_words(ref.e, kBase, kLoop, sizeof kLoop / sizeof kLoop[0]);
  put64(&ref, kDone, 1);
  start_state(ref.st, iterations);
  REQUIRE_EQ(armu_cpu_run(ref.c, 0, 0, &ref.ev), ARMU_OK);
  REQUIRE_EQ(ref.ev.kind, ARMU_EV_SYSCALL);
  REQUIRE_EQ(ref.st->x[8], kNrExit);
  CHECK_EQ(ref.st->fpsr, 0x10u);   // IXC: the sum is inexact
  // Two cpus of one engine, each on a host thread of its own.
  Fx f; fx_new(&f);
  put_words(f.e, kBase, kLoop, sizeof kLoop / sizeof kLoop[0]);
  put_handler(f.e);
  put_sender(f.e);
  start_state(f.st, iterations);
  armu_cpu *sender;
  REQUIRE_EQ(armu_cpu_new(f.e, &sender), ARMU_OK);
  armu_cpu_state *ss = armu_cpu_state_ptr(sender);
  ss->pc = kSender;
  ss->x[2] = kSigPwr;
  ss->x[19] = sends;
  ss->x[20] = kRec;
  Thread target;
  target.c = f.c;
  Seen at_target, at_sender;
  armu_cpu_state final_state;
  Progress done;
  std::atomic<bool> expired{false};
  std::thread t1([&] {
    run_target(f.e, &target, &at_target, &final_state, expired);
    done.advance();
  });
  std::thread t2([&] {
    run_sender(sender, &target, &at_sender, expired);
    done.advance();
  });
  done.wait_until(2, std::chrono::steady_clock::now() + kLimit);
  expired.store(true);
  t1.join();
  t2.join();
  REQUIRE_FALSE(at_target.late);
  REQUIRE_FALSE(at_sender.late);
  CHECK_EQ(at_target.other, 0);
  CHECK_EQ(at_sender.other, 0);
  CHECK(at_sender.exited);
  REQUIRE(at_target.exited);
  CHECK_EQ(at_sender.delivered, sends);
  CHECK_EQ(at_target.delivered, sends);
  CHECK_EQ(at_target.returns, sends);
  CHECK_EQ(at_target.not_clobbered, 0);
  CHECK_EQ(mem64(&f, kAck), sends);
  MESSAGE("deliveries inside the loop: ", at_target.in_loop, " of ", sends);
  // The handler saw its signal, the siginfo, the ucontext and the stack the frame was written on.
  const uint64_t last_frame = ((kStackTop - 16) & ~15ULL) - kFrameSize;
  CHECK_EQ(mem64(&f, kRec), kSigPwr);
  CHECK_EQ(mem64(&f, kRec + 8), last_frame);
  CHECK_EQ(mem64(&f, kRec + 16), last_frame + kUc);
  CHECK_EQ(mem64(&f, kRec + 24), last_frame - 16);
  // Every register, the flags, FPCR, FPSR and tpidr_el0 end as in the run without signals.
  CHECK_EQ(memcmp(final_state.x, ref.st->x, sizeof final_state.x), 0);
  CHECK_EQ(final_state.x[3], ref.st->x[3]);
  CHECK_EQ(final_state.sp, ref.st->sp);
  CHECK_EQ(final_state.pc, ref.st->pc);
  CHECK_EQ(final_state.pstate, ref.st->pstate);
  CHECK_EQ(final_state.fpcr, ref.st->fpcr);
  CHECK_EQ(final_state.fpsr, ref.st->fpsr);
  CHECK_EQ(final_state.tpidr_el0, ref.st->tpidr_el0);
  CHECK_EQ(memcmp(final_state.v, ref.st->v, sizeof final_state.v), 0);
  CHECK_EQ(memcmp(&final_state, ref.st, sizeof final_state), 0);
  armu_cpu_free(sender);
  fx_free(&f);
  fx_free(&ref);
}

// A stop between a load-exclusive and its store-exclusive: the handler changes the word, and the interrupted store-exclusive fails and its
// loop runs again, so that the word has both increments. The request comes while the cpu is not running: the next run yields before any instruction.
TEST_CASE("test_a_signal_between_a_load_exclusive_and_its_store_makes_the_store_fail") {
  Fx f; fx_new(&f);
  const uint64_t word = kRec + 64;
  const uint32_t code[] = {ldxr(0, 1), add_imm(0, 0, 1), stxr(2, 0, 1), cbnz_w(2, -12), movz(8, (uint32_t) kNrExit), kSvc0};
  put_words(f.e, kBase, code, sizeof code / sizeof code[0]);
  const uint32_t handler[] = {adr(4, (int64_t) (word - kHandler)), ldr(3, 4, 0), add_imm(3, 3, 1), str(3, 4, 0), kRet};
  put_words(f.e, kHandler, handler, sizeof handler / sizeof handler[0]);
  const uint32_t restorer[2] = {movz(8, (uint32_t) kNrRtSigreturn), kSvc0};
  put_words(f.e, kRestorer, restorer, 2);
  put64(&f, word, 100);
  f.st->x[1] = word;
  f.st->sp = kStackTop;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);   // the ldxr
  REQUIRE_EQ(f.st->pc, kBase + 4);
  armu_cpu_request_stop(f.c);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_YIELD);
  CHECK_EQ(f.ev.code, ARMU_YIELD_STOP_REQUEST);
  CHECK_EQ(f.st->pc, kBase + 4);
  Thread t;
  t.c = f.c;
  enter_handler(f.e, &t, kSigPwr);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  REQUIRE_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  REQUIRE_EQ(f.st->x[8], kNrRtSigreturn);
  return_from_handler(f.e, &t);
  CHECK_EQ(f.st->pc, kBase + 4);
  CHECK_EQ(t.mask, 0);
  CHECK_EQ(armu_cpu_run(f.c, 0, 0, &f.ev), ARMU_OK);
  REQUIRE_EQ(f.ev.kind, ARMU_EV_SYSCALL);
  CHECK_EQ(f.st->x[8], kNrExit);
  CHECK_EQ(mem64(&f, word), 102);
  fx_free(&f);
}

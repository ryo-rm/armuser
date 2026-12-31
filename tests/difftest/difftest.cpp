// Difftest runner (risu method). Oracle = the AArch64 CPU of the host, under macOS or Linux (oracle_host.h holds what differs between them). For each case (one instruction word, or a short straight-line sequence)
// it generates random register/memory states, runs the code natively in a JIT stub and in the interpreter, and compares x0-x30 (x18 against the native result;
// x26/x27, which the native stub uses, against the inputs), sp, NZCV, v0-v31 and a 256 KiB scratch buffer (all memory the test can reach).
// Interpreter under test: the armuser core (crates/core) linked into this binary and driven through include/armuser/ (harness.h).
// FPCR and FPSR are compared after every case (harness.h differs). x18 (platform), x26/x27 (harness) and x30 are never used by tested code; the interpreter must leave x26/x27 as given.
// The oracle is whatever CPU runs this program. A corpus line names the optional architecture features its words belong to; a line whose features the host
// does not report (oracle_host.h) is not run on either side, and its form is reported as not comparable on this host (never as passed).
// corpus line: kind \t form \t source \t text \t hex words (space separated) \t hex inputs for x0,x1,x2 (space separated, may be empty) [\t features (space separated, may be empty)]
#include <atomic>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <csetjmp>
#include <csignal>
#include <map>
#include <set>
#include <string>
#include <vector>
#include <sys/mman.h>

#include "harness.h"
#include "oracle_host.h"
static sigjmp_buf g_jb;
using armu::Insn;
using armu::decode;

#define LDP_X(a, b, off) "ldp x" #a ", x" #b ", [x27, #" #off "]\n"
#define STP_X(a, b, off) "stp x" #a ", x" #b ", [x27, #" #off "]\n"
#define LDP_Q(a, b, off) "ldp q" #a ", q" #b ", [x27, #" #off "]\n"
#define STP_Q(a, b, off) "stp q" #a ", q" #b ", [x27, #" #off "]\n"
asm(R"(
.text
.p2align 4
.globl armu_stub_begin
armu_stub_begin:
  sub sp, sp, #176
  stp x19, x20, [sp, #0]
  stp x21, x22, [sp, #16]
  stp x23, x24, [sp, #32]
  stp x25, x26, [sp, #48]
  stp x27, x28, [sp, #64]
  stp x29, x30, [sp, #80]
  stp d8, d9, [sp, #96]
  stp d10, d11, [sp, #112]
  stp d12, d13, [sp, #128]
  stp d14, d15, [sp, #144]
  mrs x1, fpcr
  mrs x2, fpsr
  stp x1, x2, [sp, #160]
  mov x27, x0
  mov x26, sp
  ldr x1, [x27, #256]
  msr nzcv, x1
.globl armu_stub_write_dit
armu_stub_write_dit:
  msr s3_3_c4_c2_5, x1
  ldr w1, [x27, #264]
  ldr w2, [x27, #268]
  msr fpcr, x1
  msr fpsr, x2
)"
  LDP_Q(0, 1, 272) LDP_Q(2, 3, 304) LDP_Q(4, 5, 336) LDP_Q(6, 7, 368) LDP_Q(8, 9, 400) LDP_Q(10, 11, 432)
  LDP_Q(12, 13, 464) LDP_Q(14, 15, 496) LDP_Q(16, 17, 528) LDP_Q(18, 19, 560) LDP_Q(20, 21, 592) LDP_Q(22, 23, 624)
  LDP_Q(24, 25, 656) LDP_Q(26, 27, 688) LDP_Q(28, 29, 720) LDP_Q(30, 31, 752)
R"(
  ldr x1, [x27, #248]
  mov sp, x1
)"
  LDP_X(0, 1, 0) LDP_X(2, 3, 16) LDP_X(4, 5, 32) LDP_X(6, 7, 48) LDP_X(8, 9, 64) LDP_X(10, 11, 80) LDP_X(12, 13, 96)
  LDP_X(14, 15, 112) LDP_X(16, 17, 128) LDP_X(18, 19, 144) LDP_X(20, 21, 160) LDP_X(22, 23, 176) LDP_X(24, 25, 192)
  LDP_X(28, 29, 224)
R"(
  ldr x30, [x27, #240]
.globl armu_stub_slot
armu_stub_slot:
  nop
  add x27, x27, #1024
)"
  STP_X(0, 1, 0) STP_X(2, 3, 16) STP_X(4, 5, 32) STP_X(6, 7, 48) STP_X(8, 9, 64) STP_X(10, 11, 80) STP_X(12, 13, 96)
  STP_X(14, 15, 112) STP_X(16, 17, 128) STP_X(18, 19, 144) STP_X(20, 21, 160) STP_X(22, 23, 176) STP_X(24, 25, 192)
  STP_X(28, 29, 224)
R"(
  str x30, [x27, #240]
  mov x0, sp
  str x0, [x27, #248]
  mrs x0, nzcv
.globl armu_stub_read_dit
armu_stub_read_dit:
  mrs x1, s3_3_c4_c2_5
  orr x0, x0, x1
  str x0, [x27, #256]
  mrs x0, fpcr
  mrs x1, fpsr
  str w0, [x27, #264]
  str w1, [x27, #268]
)"
  STP_Q(0, 1, 272) STP_Q(2, 3, 304) STP_Q(4, 5, 336) STP_Q(6, 7, 368) STP_Q(8, 9, 400) STP_Q(10, 11, 432)
  STP_Q(12, 13, 464) STP_Q(14, 15, 496) STP_Q(16, 17, 528) STP_Q(18, 19, 560) STP_Q(20, 21, 592) STP_Q(22, 23, 624)
  STP_Q(24, 25, 656) STP_Q(26, 27, 688) STP_Q(28, 29, 720) STP_Q(30, 31, 752)
R"(
  mov sp, x26
  ldp x1, x2, [sp, #160]
  msr fpcr, x1
  msr fpsr, x2
  ldp x19, x20, [sp, #0]
  ldp x21, x22, [sp, #16]
  ldp x23, x24, [sp, #32]
  ldp x25, x26, [sp, #48]
  ldp x27, x28, [sp, #64]
  ldp x29, x30, [sp, #80]
  ldp d8, d9, [sp, #96]
  ldp d10, d11, [sp, #112]
  ldp d12, d13, [sp, #128]
  ldp d14, d15, [sp, #144]
  add sp, sp, #176
  ret
.globl armu_stub_end
armu_stub_end:
  nop
)");
// The labels are named here as the assembly spells them, so the stub is one text for Mach-O (which would prefix a C name with an underscore) and ELF.
// The stub names DIT by its encoding (S3_3_C4_C2_5): an assembler that targets ARMv8.0, the default on Linux, does not know the name.
extern "C" char armu_stub_begin[] asm("armu_stub_begin"), armu_stub_slot[] asm("armu_stub_slot"), armu_stub_end[] asm("armu_stub_end");
extern "C" char armu_stub_write_dit[] asm("armu_stub_write_dit"), armu_stub_read_dit[] asm("armu_stub_read_dit");

static uint64_t rng = 0x9e3779b97f4a7c15ULL;
static inline uint64_t rnd() { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; return rng; }
static uint8_t *g_scr, *g_snap, *g_nat;
// A page of the harness that no trial may change, at a fixed address below the scratch window and outside what is compared. It stands for all the memory of
// this process that the oracle can reach and the comparison does not see: a corpus line can aim a store at it (smoke.tsv, form guard:), and a store that
// arrives ends the run by name.
static const uint64_t kCanary = kScr - 0x10000; static const size_t kCanarySize = 0x10000;
static bool canary_intact() { for (size_t i = 0; i < kCanarySize; i++) if (((const uint8_t *) kCanary)[i] != 0xa5) return false; return true; }
static uint64_t g_tp;  // this thread's TPIDR_EL0, copied into the interpreter state (mrs TPIDR_EL0 is excluded from the corpus by name)

// A fault is an outcome only while a trial's code runs (g_armed). Anywhere else it is a defect of the harness, or damage a trial did to it, and must end
// the process by that signal: taken for a fault of the oracle, it would be counted as a trial without an oracle and the run would go on.
static volatile sig_atomic_t g_armed;
static volatile sig_atomic_t g_guard;   // the handlers of main() are installed
static int host_run_guarded(void (*body)()) {
  if (!g_guard) return -1;
  g_armed = 1;
  const int rc = sigsetjmp(g_jb, 1);
  if (rc == 0) body();
  g_armed = 0;
  return rc == 0 ? 0 : rc - 10;
}
static_assert(std::atomic<uint64_t>::is_always_lock_free);
static std::atomic<uint64_t> g_fault_pc;
static void on_sig(int sig, siginfo_t *, void *context) {
  if (!g_armed) { signal(sig, SIG_DFL); return; }   // the instruction faults again and the default action ends the process
  if (sig == SIGILL) g_fault_pc.store(host_fault_pc(context), std::memory_order_relaxed);
  g_armed = 0; siglongjmp(g_jb, 10 + sig);
}

// What keeps the oracle's instruction from the harness's own memory. The stub runs it natively in this process, so a store whose address lies outside the
// two windows and happens to be mapped writable (heap, allocator metadata, stack, library data: a 32-bit index added to a small base reaches all of them
// under macOS) would be done, and done again by the core on the oracle's memory; both sides would agree and the damage would show later, or never.
// So every trial first runs in the sandbox replica, which has the two windows and nothing else. A read it cannot do is given the oracle's page, read-only,
// when this process can read it (the oracle will read the same bytes). A write it cannot do names the address the oracle would write: if this process can
// write there, the trial has no oracle and is not run. The core under test computes that address, so a wrong one could hide a trial, but only a trial
// whose wrong address is writable memory of this process; every other trial of the form runs and shows the difference.
static bool in_windows(uint64_t a) { return (a >= kScr && a - kScr < kReg) || (a >= kJit && a - kJit < kJitSize); }
// Whether this process can read, or write, the byte at a: tried natively, as the oracle would (the write stores the byte it has just read).
static bool native_can(uint64_t a, bool write) {
  g_armed = 1;
  if (sigsetjmp(g_jb, 1)) return false;
  if (write) asm volatile("ldrb w9, [%0]\nstrb w9, [%0]" : : "r"(a) : "w9", "memory");
  else asm volatile("ldrb w9, [%0]" : : "r"(a) : "w9", "memory");
  g_armed = 0;
  return true;
}
// The cache maintenance instructions by address that EL0 may run: IC IVAU, DC CVAC, DC CVAU, DC CVAP, DC CVADP and DC CIVAC. CPUs differ in whether these
// fault on an address that EL0 cannot read: one that treats the operation as a NOP does not translate the address (Arm ARM, DDI 0487, D7.5.9 and D8.15.3).
static bool may_ignore_address(uint32_t w) {
  switch (w & ~31u) { case 0xd50b7520: case 0xd50b7a20: case 0xd50b7b20: case 0xd50b7c20: case 0xd50b7d20: case 0xd50b7e20: return true; }
  return false;
}

static bool oracle_would_write_outside(Interp &S, const Ctx &in, uint64_t pc0, uint64_t end) {
  memcpy(host_scr(), g_snap, kReg);
  armu_cpu_state *st = interp_state(S, in, g_tp);
  st->pc = pc0;
  std::vector<uint64_t> lent;   // pages of this process lent to the replica for this trial
  bool would = false;
  for (int i = 0; i < 100000 && st->pc >= pc0 && st->pc < end; i++) {   // a body that does not end is left to the deadline of the comparison
    armu_event ev;
    if (armu_cpu_run(S.c, 1, ARMU_RUN_EXACT, &ev) != ARMU_OK) break;
    if (ev.kind == ARMU_EV_YIELD && ev.code == ARMU_YIELD_BUDGET) continue;
    if (ev.kind != ARMU_EV_FAULT) break;
    const uint64_t ends[2] = {ev.addr, ev.addr + (ev.size ? ev.size - 1 : 0)};
    if ((ev.code & 0xff) == ARMU_FAULT_WRITE) { for (uint64_t a : ends) would = would || (!in_windows(a) && native_can(a, true)); break; }
    if (ev.code != ARMU_FAULT_READ) break;
    // Where the identity region is the windows alone (Linux), the canary page is mapped for this process and not for the core: lending it would make the
    // oracle read it while the core faults. The oracle has no usable answer there, so the trial is not run.
    if (kIdLo == kScr) for (uint64_t a : ends) if (a >= kCanary && a - kCanary < kCanarySize) would = true;
    if (would) break;
    size_t before = lent.size();
    for (uint64_t a : ends) {
      const uint64_t page = (a & (1ULL << 55) ? a : a & 0x00ffffffffffffffULL) & ~4095ULL;   // the core ignores the top byte of such an address, as the oracle does
      if (!lent.empty() && lent.back() == page) continue;
      if (!native_can(a, false) || armu_mem_map(S.e, page, 4096, ARMU_PROT_R, (void *) (uintptr_t) page) != ARMU_OK) { before = lent.size(); break; }
      lent.push_back(page);
    }
    if (lent.size() == before) break;   // the oracle faults there too, or the read cannot be given: nothing more to learn
  }
  for (uint64_t page : lent) armu_mem_unmap(S.e, page, 4096);
  return would;
}

static std::vector<std::string> split(const std::string &s, char c) {
  std::vector<std::string> v; size_t i = 0;
  while (true) { size_t j = s.find(c, i); if (j == std::string::npos) { v.push_back(s.substr(i)); break; } v.push_back(s.substr(i, j - i)); i = j + 1; }
  return v;
}
struct Agg { std::string kind, features, missing; int sigill = 0, timeouts = 0, cases = 0, trials = 0, pass = 0, fail = 0, skipped = 0, reject = 0; std::string firstfail, rejectwhy; int shown = 0; };

// The first feature of a space-separated list that the host does not report, or the empty string.
static std::string missing_feature(const std::string &features) {
  static std::map<std::string, bool> has;
  for (const std::string &f : split(features, ' ')) {
    if (f.empty()) continue;
    if (!has.count(f)) has[f] = host_has_feature(f);
    if (!has[f]) return f;
  }
  return "";
}

static std::vector<uint64_t> hexlist(const std::string &s) {
  std::vector<uint64_t> v; size_t i = 0;
  while (i < s.size()) { while (i < s.size() && s[i] == ' ') i++; if (i >= s.size()) break; char *e; v.push_back(strtoull(s.c_str() + i, &e, 16)); i = e - s.c_str(); }
  return v;
}

static constexpr uint32_t kFpsrNzcv = 0xf0000000u;

static bool host_stores_fpsr_nzcv() {
  uint64_t saved, readback;
  asm volatile("mrs %0, fpsr\n"
               "msr fpsr, %2\n"
               "mrs %1, fpsr\n"
               "msr fpsr, %0"
               : "=&r"(saved), "=r"(readback) : "r"((uint64_t) kFpsrNzcv));
  return (readback & kFpsrNzcv) == kFpsrNzcv;
}

static int report_features(const char *corpus, const char *output, bool stores_fpsr_nzcv) {
  FILE *cf = fopen(corpus, "r");
  if (!cf) { perror(corpus); return 2; }
  std::set<std::string> names;
  char line[1 << 16];
  while (fgets(line, sizeof line, cf)) {
    std::string row(line);
    while (!row.empty() && (row.back() == '\n' || row.back() == '\r')) row.pop_back();
    auto fields = split(row, '\t');
    if (fields.size() <= 6) continue;
    for (const auto &name : split(fields[6], ' ')) if (!name.empty()) names.insert(name);
  }
  const bool read_error = ferror(cf);
  if (fclose(cf) || read_error) { perror(corpus); return 2; }
  FILE *out = fopen(output, "w");
  if (!out) { perror(output); return 2; }
  for (const auto &name : names) fprintf(out, "%s\t%d\n", name.c_str(), host_has_feature(name));
  fprintf(out, "FPSR_NZCV_WRITABLE\t%d\n", stores_fpsr_nzcv);
  const bool write_error = ferror(out);
  if (fclose(out) || write_error) { perror(output); return 2; }
  return 0;
}

static uint8_t *map_window(const char *name, uint64_t address, size_t size) {
  void *want = (void *) address;
  void *got = mmap(want, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  if (got == MAP_FAILED) fprintf(stderr, "mmap %s at %p failed: %s\n", name, want, strerror(errno));
  else if (got != want) fprintf(stderr, "mmap %s at %p unavailable: kernel returned %p\n", name, want, got);
  else return (uint8_t *) got;
  exit(2);
}

int main(int argc, char **argv) {
  if (argc < 4) { fprintf(stderr, "usage: difftest --host-features corpus.tsv host.tsv\n       difftest corpus.tsv results.tsv fail.txt [trials_single trials_seq seed [vectors.bin cases_per_form [vectors_per_case]]]\n"); return 2; }
  static uint8_t altstack[65536];
  stack_t ss = {}; ss.ss_sp = altstack; ss.ss_size = sizeof altstack;
  if (sigaltstack(&ss, nullptr)) { perror("sigaltstack"); return 2; }
  struct sigaction sa = {}; sa.sa_sigaction = on_sig; sa.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_NODEFER; sigemptyset(&sa.sa_mask);
  for (int s : {SIGSEGV, SIGBUS, SIGILL, SIGTRAP, SIGFPE}) sigaction(s, &sa, nullptr);
  g_guard = 1;

  const bool stores_fpsr_nzcv = host_stores_fpsr_nzcv();
  if (std::string(argv[1]) == "--host-features") return report_features(argv[2], argv[3], stores_fpsr_nzcv);
  int tsingle = argc > 4 ? atoi(argv[4]) : 32, tseq = argc > 5 ? atoi(argv[5]) : 200;
  const bool has_dit = host_has_feature("FEAT_DIT");
  const int trial_flags = host_has_feature("FEAT_FP16") ? 0 : kNoFz16;
  if (!has_dit) fprintf(stderr, "Oracle: FEAT_DIT unavailable; DIT forms are not comparable on this host.\n");
  if (trial_flags & kNoFz16) fprintf(stderr, "Oracle: FEAT_FP16 unavailable; FPCR inputs use the reserved value 0 for FZ16.\n");
  if (argc > 6) rng ^= strtoull(argv[6], nullptr, 0) * 0x2545F4914F6CDD1DULL;
  for (int i = 0; i < 8; i++) rnd();

  {
    g_scr = map_window("scratch", kScr, kReg);
    void *canary = map_window("canary", kCanary, kCanarySize);
    memset(canary, 0xa5, kCanarySize);
    g_snap = (uint8_t *) malloc(kReg); g_nat = (uint8_t *) malloc(kReg);
    fill_outer(g_snap);
  }
  asm volatile("mrs %0, tpidr_el0" : "=r"(g_tp));
  const size_t stub_len = armu_stub_end - armu_stub_begin, slot_off = armu_stub_slot - armu_stub_begin;
  std::vector<uint8_t> stub(armu_stub_begin, armu_stub_end);
  if (!has_dit) {
    // Keep the guest PC and literal-load offsets identical. NZCV is already in x0 on return.
    // Replace the harness's MSR DIT and MRS DIT + ORR with the slot's NOP.
    memcpy(stub.data() + (armu_stub_write_dit - armu_stub_begin), armu_stub_slot, 4);
    auto *read_dit = stub.data() + (armu_stub_read_dit - armu_stub_begin);
    memcpy(read_dit, armu_stub_slot, 4);
    memcpy(read_dit + 4, armu_stub_slot, 4);
  }
  uint8_t *jit = map_window("stub", kJit, kJitSize);
  alignas(16) static uint8_t buf[2048];
  Ctx *ctx = (Ctx *) buf, *res = (Ctx *) (buf + 1024);

  if (!host_alloc()) { perror("calloc interpreter memory"); return 2; }
  // vector recording (replay.cpp reads this file): per case the first trial that ran natively, for the first R distinct cases of a form (vectors_per_case trials each)
  FILE *vf = nullptr; int vper = 0, vpc = 1; std::map<std::string, int> vcount; std::set<std::string> vseen; std::map<std::string, int> dropped, outside; uint32_t vcase = 0, vvect = 0;
  if (argc > 8) {
    vf = fopen(argv[7], "wb"); vper = atoi(argv[8]); if (argc > 9) vpc = atoi(argv[9]);
    if (!vf) { perror(argv[7]); return 2; }
    uint32_t hd[4] = {0x31434556u, (uint32_t) slot_off, (uint32_t) stub_len, (uint32_t) kReg};   // "VEC1"
    uint64_t ad[3] = {kScr, kJit, g_tp};
    fwrite(hd, 4, 4, vf); fwrite(ad, 8, 3, vf); fwrite(stub.data(), 1, stub_len, vf);
  }
  FILE *cf = fopen(argv[1], "r");
  if (!cf) { perror(argv[1]); return 2; }
  FILE *ff = fopen(argv[3], "w");
  if (!ff) { perror(argv[3]); return 2; }
  // A write the system refuses (a full disk) drops a part of a file and the stream goes on: the vectors would lose cases and the results forms, in silence.
  // Every output file is closed through this, and the run has a result only if all of them were written whole.
  bool written = true;
  auto close_out = [&](FILE *f, const char *name) { if (ferror(f) | fclose(f)) { written = false; fprintf(stderr, "RED: %s is incomplete: a write to it failed\n", name); } };
  std::map<std::string, Agg> agg;
  std::vector<std::string> order;
  static char line[1 << 16];
  while (fgets(line, sizeof line, cf)) {
    std::string L(line); while (!L.empty() && (L.back() == '\n' || L.back() == '\r')) L.pop_back();
    auto c = split(L, '\t');
    if (c.size() == 5) c.emplace_back();
    if (c.size() < 6) { fprintf(stderr, "Malformed corpus row\n"); return 2; }
    const std::string &kind = c[0], &form = c[1], &text = c[3];
    std::vector<uint64_t> wv = hexlist(c[4]), inputs = hexlist(c[5]);
    if (!agg.count(form)) order.push_back(form);
    Agg &A = agg[form]; A.kind = kind; A.cases++;
    A.features = c.size() > 6 ? c[6] : "";
    // A feature the host does not report has no native oracle on this host.
    auto missing = missing_feature(A.features);
    // Older corpora leave the feature column empty for the generic MRS/MSR encodings of DIT.
    if (!has_dit) for (uint32_t w : wv) {
      if ((w & 0xfffff0ff) == 0xd503405f || (w & 0xffdfffe0) == 0xd51b42a0) { missing = "FEAT_DIT"; break; }
    }
    if (A.cases == 1 || missing.empty()) A.missing = missing;
    if (!missing.empty()) continue;
    const uint64_t pc0 = kJit + slot_off;
    size_t refused = wv.size();
    Insn probe;
    for (size_t i = 0; i < wv.size(); i++) {
      const char *why = decode(&probe, (uint32_t) wv[i], pc0 + 4 * i);
      if (why) { refused = i; if (A.rejectwhy.empty()) A.rejectwhy = why; break; }
    }
    const bool unallocated = form == "unallocated";
    const size_t n = wv.size();
    if (slot_off + 4 * n + (stub_len - slot_off) > 65536) continue;
    mprotect(jit, 65536, PROT_READ | PROT_WRITE);
    memset(jit, 0, kJitSize);   // literal loads past the stub read zeros, not a previous case
    memcpy(jit, stub.data(), slot_off);
    for (size_t i = 0; i < n; i++) { uint32_t w = (uint32_t) wv[i]; memcpy(jit + slot_off + 4 * i, &w, 4); }
    memcpy(jit + slot_off + 4 * n, stub.data() + slot_off + 4, stub_len - slot_off - 4);
    __builtin___clear_cache((char *) jit, (char *) jit + 65536);
    if (mprotect(jit, 65536, PROT_READ | PROT_EXEC)) { perror("mprotect rx"); return 2; }
    const bool rej = refused < n;
    const uint64_t body_end = pc0 + 4 * n;
    Interp I, S;   // I: the core on the oracle's memory; S: the sandbox replica
    if (!interp_open(I, kIdLo, kIdHi)) { fprintf(stderr, "interp_open failed\n"); return 2; }
    memcpy(host_jit(), jit, kJitSize); if (!interp_open(S, 0)) { fprintf(stderr, "interp_open failed\n"); return 2; }
    // sequences whose first store-exclusive is expected to succeed: gen.ts excl: lines (ok, twice, loop) and the remill ldxr/stlxr tests. exc_rs = the status register of that store-exclusive (the first STXR/STLXR/STXP/STLXP: bits 29:21 = 00100000x)
    const bool excl_ok = (form.compare(0, 5, "excl:") == 0 && form.size() >= 6 && form.compare(form.size() - 6, 6, " clrex") != 0) || (form.compare(0, 7, "remill:") == 0 && form.find("LDSTEXCL") != std::string::npos);
    int exc_rs = -1;
    for (uint64_t w : wv) if ((w & 0x3fe00000) == 0x08000000 || (w & 0x3fe00000) == 0x08200000) { exc_rs = (int) ((w >> 16) & 31); break; }
    const bool isnan_case = kind == "nan";   // inputs[0] = number of NaN-carrying source operands: all fixed NaN trials (trial.h), all recorded
    const int ncomb = isnan_case ? nan_count((int) inputs.at(0)) : 0;   // every combination, at least 3 rounds (other seed: other registers and memory) so that a form has >= 50 trials
    // an FPCR line (kind "fpcr"): every FPCR value of trial.h, four rounds (a form with one word then has 56 trials). The lines of a form start at different values, so that the first trial of each
    // line, which is the one recorded as a vector, runs under another value.
    const bool isfpcr_case = kind == "fpcr";
    int T = isnan_case ? ncomb * (ncomb >= 150 ? 1 : (150 + ncomb - 1) / ncomb) : isfpcr_case ? 4 * kFpcrN : kind == "single" ? tsingle : tseq;
    int nrec = 0; bool case_written = false;
    for (int tt = 0; tt < T; tt++) {
      const int t = trial_flags | (isnan_case ? kNanT + tt % ncomb : isfpcr_case ? kFpcrT + tt + A.cases : tt);
      memset(buf, 0, sizeof buf);
      const uint64_t tseed = rnd();
      gen_trial(ctx, g_snap, tseed, inputs.data(), inputs.size(), t, n == 1 ? (uint32_t) wv[0] : 0);
      memcpy(g_scr, g_snap, kReg);
      Ctx in = *ctx;
      if (oracle_would_write_outside(S, in, pc0, body_end)) { A.skipped++; outside[form]++; continue; }   // not run natively: no oracle
      g_armed = 1;
      int rc = sigsetjmp(g_jb, 1);
      if (rc == 0) { ((void (*)(Ctx *)) jit)(ctx); g_armed = 0; }
      if (rej) {
        if (rc != 10 + SIGILL || g_fault_pc.load(std::memory_order_relaxed) != pc0 + 4 * refused) {
          A.reject++; break;
        }
        A.trials++; A.pass++; A.sigill++;
        continue;
      }
      if (rc && rc != 10 + SIGILL && !unallocated) {
        A.skipped++; continue;
      }
      if (rc || unallocated) {
        A.trials++; A.fail++;
        if (A.firstfail.empty()) {
          A.firstfail = "oracle " + (rc ? "signal " + std::to_string(rc - 10) : std::string("executed")) +
                        ", decoder accepted";
          fprintf(ff, "FAIL %s words=%s seed=%llu trial=%d %s\n", form.c_str(), c[4].c_str(), (unsigned long long) tseed, t, A.firstfail.c_str());
        }
        break;
      }
      // a store-exclusive may fail spuriously on the oracle (measured here: 1-3 of 200 trials of the success sequences); the interpreter's strong behaviour is a valid implementation, so a trial whose oracle
      // status register is 1 in a sequence that is expected to succeed is "no oracle" (counted with the native-fault skips). The clrex sequences expect 1 and stay compared; a retry loop ends only with 0.
      if (excl_ok && exc_rs >= 0 && exc_rs < 31 && res->x[exc_rs] == 1) { A.skipped++; continue; }
      // FPSR.NZCV is RES0 on the AArch64-only core. Use that value for both comparisons and the recorded vector.
      if (stores_fpsr_nzcv) res->fpsr &= ~kFpsrNzcv;
      memcpy(g_nat, g_scr, kReg);
      memcpy(g_scr, g_snap, kReg);   // the interpreter runs on the oracle's scratch memory itself
      armu_cpu_state *st = interp_state(I, in, g_tp);
      std::string diff; char tmp[200]; bool bad = false, timed_out = false; armu_event stop = {};
      g_armed = 1;
      rc = sigsetjmp(g_jb, 1);
      if (rc == 0) { if (!interp_run(I, pc0, body_end, &diff, &timed_out, &stop)) bad = true; g_armed = 0; }
      else { bad = true; snprintf(tmp, sizeof tmp, " interp signal %d%s", rc - 10, rc == 10 + SIGSEGV ? " (SIGSEGV, native did not fault)" : ""); diff += tmp; }
      if (!bad) bad = differs(in, *res, st, g_scr, g_nat, &diff);
      else if (n == 1 && may_ignore_address((uint32_t) wv[0]) && stop.kind == ARMU_EV_FAULT && stop.code == ARMU_FAULT_READ) {
        // Counted as on a CPU that faults there. Any other difference is still a failure.
        const uint32_t rt = wv[0] & 31;
        const uint64_t address = rt == 31 ? 0 : in.x[rt];
        if (stop.addr == address && !native_can(address, false) && !differs(in, *res, st, g_scr, g_nat, &diff)) { A.skipped++; continue; }
      }
      bool record = vf && (nrec < vpc || isnan_case) && (nrec > 0 || (vcount[form] < vper && !vseen.count(form + c[4])));
      if (record) {   // a vector must reproduce in a process that has only the two windows: the sandbox replica has to match the oracle too
        memcpy(host_scr(), g_snap, kReg);
        std::string d2; bool t2 = false;
        armu_cpu_state *s2 = interp_state(S, in, g_tp);
        if (!interp_run(S, pc0, body_end, &d2, &t2) || differs(in, *res, s2, host_scr(), g_nat, &d2)) { record = false; dropped[form]++; }
      }
      if (record) {
        // oracle vector: seed (the input is regenerated), result registers, result memory as runs of changed bytes
        if (!nrec++) { vcount[form]++; vseen.insert(form + c[4]); }
        if (!case_written) {
          case_written = true;
          uint32_t cd[4] = {0x45534143u, (uint32_t) wv.size(), (uint32_t) inputs.size(), (uint32_t) form.size()};   // "CASE"
          fwrite(cd, 4, 4, vf); fwrite(wv.data(), 8, wv.size(), vf); fwrite(inputs.data(), 8, inputs.size(), vf); fwrite(form.data(), 1, form.size(), vf);
          vcase++;
        }
        std::vector<uint32_t> runs;  // off,len pairs
        for (size_t o = 0; o < kReg;) {
          if (g_nat[o] == g_snap[o]) { o++; continue; }
          size_t e = o + 1, last = o;
          while (e < kReg && e - last <= 16) { if (g_nat[e] != g_snap[e]) last = e; e++; }
          runs.push_back((uint32_t) o); runs.push_back((uint32_t) (last + 1 - o)); o = last + 1;
        }
        uint32_t vd[4] = {0x54434556u, vcase - 1, (uint32_t) t, (uint32_t) (runs.size() / 2)};   // "VECT"
        vvect++;
        fwrite(vd, 4, 4, vf); fwrite(&tseed, 8, 1, vf); fwrite(res, sizeof(Ctx), 1, vf);
        for (size_t r = 0; r < runs.size(); r += 2) { fwrite(&runs[r], 4, 2, vf); fwrite(g_nat + runs[r], 1, runs[r + 1], vf); }
      }
      A.trials++;
      if (timed_out && ++A.timeouts >= 3) { A.fail++; if (A.firstfail.empty()) A.firstfail = diff.substr(0, 160); fprintf(ff, "FAIL %s | %s | words=%s | trial %d |%s\n", form.c_str(), text.c_str(), c[4].c_str(), t, diff.c_str()); break; }   // a body that never ends: three deadlines are enough, the form is RED

      if (bad) {
        A.fail++;
        if (A.firstfail.empty()) { A.firstfail = diff.substr(0, 160); }
        if (A.shown++ < 3) {
          fprintf(ff, "FAIL %s | %s | words=%s | trial %d |%s\n  in: nzcv=%llx sp=%llx x:", form.c_str(), text.c_str(), c[4].c_str(), t, diff.c_str(), (unsigned long long) in.nzcv >> 28, (unsigned long long) in.sp);
          for (int i = 0; i < 31; i++) fprintf(ff, " %llx", (unsigned long long) in.x[i]);
          if (isnan_case) for (int r = 1; r <= 3; r++) { uint64_t q[2]; memcpy(q, in.v[r], 16); fprintf(ff, " v%d=%016llx_%016llx", r, (unsigned long long) q[1], (unsigned long long) q[0]); }
          fprintf(ff, "\n");
        }
      } else A.pass++;
    }
    interp_close(I); interp_close(S);
    if (!canary_intact()) { fprintf(stderr, "RED: a trial wrote to the harness's own memory, outside the two windows (the canary page at %llx): %s | %s | words=%s\n", (unsigned long long) kCanary, form.c_str(), text.c_str(), c[4].c_str()); return 2; }
  }
  close_out(ff, argv[3]);
  if (vf) {
    // The trailer carries the counts, so that a file cut at a record boundary is not mistaken for a shorter recording (replay.cpp requires it).
    const uint32_t tr[4] = {0x56444e45u, vcase, vvect, 0};   // "ENDV"
    fwrite(tr, 4, 4, vf);
    close_out(vf, argv[7]);
    long nd = 0; for (auto &kv : dropped) nd += kv.second;
    fprintf(stderr, "vectors not recorded because the sandbox replica differs from the oracle (the oracle touched memory outside the two windows): %ld (forms: %zu)\n", nd, dropped.size());
  }
  long no = 0; for (auto &kv : outside) no += kv.second;
  fprintf(stderr, "trials not run because the oracle would write to memory of this process outside the two windows (counted with the trials without an oracle): %ld (forms: %zu)\n", no, outside.size());
  FILE *rf = fopen(argv[2], "w");
  if (!rf) { perror(argv[2]); return 2; }
  // features: the optional features of the form's words; host_lacks: the one of them the host does not report, when the form was not run for that reason
  fprintf(rf, "form\tkind\tcases\ttrials\tpass\tfail\tskipped_native_fault\treject\tfirst_fail_or_reject_reason\tfeatures\thost_lacks\tmatched_sigill\n");
  for (auto &f : order) {
    Agg &A = agg[f];
    fprintf(rf, "%s\t%s\t%d\t%d\t%d\t%d\t%d\t%d\t%s\t%s\t%s\t%d\n", f.c_str(), A.kind.c_str(), A.cases, A.trials, A.pass, A.fail, A.skipped, A.reject, A.fail ? A.firstfail.c_str() : A.reject ? A.rejectwhy.c_str() : "",
            A.features.c_str(), A.missing.c_str(), A.sigill);
  }
  close_out(rf, argv[2]);
  return written ? 0 : 2;
}

// The oracle's host: the part of difftest.cpp that differs between the operating systems the oracle runs on, macOS and Linux, both on an AArch64 CPU.
// The rest is the same source on both: the two windows are anonymous mappings at fixed addresses that both leave free (trial.h), a fault of the oracle is
// left with siglongjmp, so no signal frame is read, and the stub is made executable with mprotect after the compiler's cache flush.
// What an operating system decides, and where it shows:
//  - which features a process may use. macOS names each one in sysctl hw.optional.arm.<name>. Linux gives AT_HWCAP and AT_HWCAP2 (asm/hwcap.h of the arm64
//    uapi), which hold a feature only when the kernel knows it, every CPU of the machine has it and the hypervisor shows it. A form of a feature the host does
//    not report is not run (NOTCOMPARABLE, report.ts), though the CPU under a hypervisor may well execute it: what the kernel hides has no promised behaviour.
//  - the system registers a process may read. Linux answers an mrs of the ID registers itself, with its own view of the CPU; macOS kills the instruction.
//    Neither is compared: gen.ts drops them by name (NONDET), with the registers whose value is the kernel's (TPIDR_EL0, the counters).
//  - features that neither lists: FEAT_LOR and FEAT_XS have an instruction that EL0 runs, and no sysctl and no hwcap. The probes below run one of
//    their instructions under the harness's signal guard on both systems: an instruction that does not trap means the CPU has the feature. A probe that cannot
//    run (the guard is not installed, or a signal other than the trap of an absent instruction) ends the run as RED, so an unknown is never a pass.
#pragma once
#if !defined(__aarch64__)
#error "difftest: the oracle is the host CPU, so difftest builds on an AArch64 host only (macOS or Linux). Other hosts replay recorded vectors: tests/difftest/replay.sh"
#endif
#include <string>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include "trial.h"

// Runs body under the harness's signal guard (difftest.cpp): 0 when it returned, the number of the signal that ended it, or -1 when the guard is not installed.
static int host_run_guarded(void (*body)());
// One instruction of each feature that the operating system does not list, as .inst words (the assembler of an ARMv8.0 target does not know the names).
static void probe_lor() { uint64_t cell = 0; asm volatile("mov x1, %0\n .inst 0xc8df7c20" : : "r"(&cell) : "x0", "x1", "memory"); }   // ldlar x0, [x1]
static void probe_xs() { asm volatile(".inst 0xd503323f" : : : "memory"); }                                                              // dsb oshnxs
static const struct { const char *name; void (*run)(); } kProbes[] = {{"FEAT_LOR", probe_lor}, {"FEAT_XS", probe_xs}};
// Whether a feature of kProbes is present (SIGILL: absent), or nothing when the name is not one of them.
static bool host_probed(const std::string &feature, bool *has) {
  for (const auto &p : kProbes) {
    if (feature != p.name) continue;
    const int sig = host_run_guarded(p.run);
    if (sig != 0 && sig != SIGILL) {
      fprintf(stderr, "RED: the probe of %s ended with %s, so the host's answer is unknown\n", p.name, sig < 0 ? "no signal guard" : ("signal " + std::to_string(sig)).c_str());
      exit(2);
    }
    *has = sig == 0;
    return true;
  }
  return false;
}

#if defined(__APPLE__)
#include <sys/sysctl.h>
#define ORACLE_HOST "macos-arm64"
// Where the identity region starts. macOS maps nothing below 4 GiB (PAGEZERO) and puts the heap and the shared cache between there and the windows, so the
// region starts at 4 GiB and holds them. Its slot table is address space that is touched only where code runs.
static const uint64_t kIdLo = 0x100000000ULL;
// Whether the host reports an architecture feature (an Arm name of the core's feature table, FEAT_LSE). A name the host does not know is a feature it lacks.
static bool host_has_feature(const std::string &feature) {
  bool probed;
  if (host_probed(feature, &probed)) return probed;
  if (feature == "FEAT_CLRBHB") return true;   // a hint: a NOP on a CPU without the feature, so its one form is comparable on any host
  int v = 0; size_t n = sizeof v;
  return sysctlbyname(("hw.optional.arm." + feature).c_str(), &v, &n, nullptr, 0) == 0 && v == 1;
}
#elif defined(__linux__)
#include <sys/auxv.h>
#define ORACLE_HOST "linux-arm64"
// Where the identity region starts. Linux loads a position-independent program, its libraries, heap and stack above the windows (two thirds of the address
// space and up), so nothing of the process lies below them and the region is the windows alone. A larger one would also ask calloc for a slot table of
// 128 GiB, which Linux refuses under its default overcommit rule. A trial in which the oracle touches other memory then faults in the core and is RED.
static const uint64_t kIdLo = kScr;
// The bits of AT_HWCAP (word 0) and AT_HWCAP2 (word 1) that Linux sets for a feature: the features of crates/core/src/features.rs, with the same values.
// A feature that is not in this list is one the host lacks, so a feature added to the core is not compared on Linux until it has a line here.
static bool host_has_feature(const std::string &feature) {
  bool probed;
  if (host_probed(feature, &probed)) return probed;
  if (feature == "FEAT_CLRBHB") return true;   // a hint: a NOP on a CPU without the feature, so its one form is comparable on any host
  static const struct { const char *name; int word; uint64_t bits; } caps[] = {
    {"FEAT_FP", 0, 1u << 0}, {"FEAT_AdvSIMD", 0, 1u << 1}, {"FEAT_LSE", 0, 1u << 8}, {"FEAT_CRC32", 0, 1u << 7}, {"FEAT_AES", 0, 1u << 3},
    {"FEAT_PMULL", 0, 1u << 4}, {"FEAT_SHA1", 0, 1u << 5}, {"FEAT_SHA256", 0, 1u << 6}, {"FEAT_SHA512", 0, 1u << 21}, {"FEAT_SHA3", 0, 1u << 17},
    {"FEAT_RDM", 0, 1u << 12}, {"FEAT_DotProd", 0, 1u << 20}, {"FEAT_FP16", 0, 1u << 9 | 1u << 10}, {"FEAT_FHM", 0, 1u << 23}, {"FEAT_JSCVT", 0, 1u << 13},
    {"FEAT_FCMA", 0, 1u << 14}, {"FEAT_LRCPC", 0, 1u << 15}, {"FEAT_LRCPC2", 0, 1u << 26}, {"FEAT_FlagM", 0, 1u << 27}, {"FEAT_FlagM2", 1, 1u << 7},
    {"FEAT_FRINTTS", 1, 1u << 8}, {"FEAT_BF16", 1, 1u << 14}, {"FEAT_I8MM", 1, 1u << 13}, {"FEAT_DIT", 0, 1u << 24}, {"FEAT_SB", 0, 1u << 29}};
  const uint64_t have[2] = {getauxval(AT_HWCAP), getauxval(AT_HWCAP2)};
  for (const auto &c : caps) if (feature == c.name) return (have[c.word] & c.bits) == c.bits;
  return false;
}
#else
#error "difftest: the oracle runs on macOS or Linux"
#endif

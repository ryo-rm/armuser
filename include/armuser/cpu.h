/* armuser core: engine, cpu, run loop.

   Model. One armu_engine is one guest address space plus its code cache and feature set. One armu_cpu is one guest thread. armu_cpu_run executes guest code
   until an event and returns it. The core never calls user code from inside armu_cpu_run, except the memory hook of a run with ARMU_RUN_MEM_HOOK (mem.h).
   To handle an event, the caller changes the state outside the run and calls armu_cpu_run again. Calling armu_cpu_run from inside a handler is the caller's loop nesting, not reentrancy.

   Threads. One armu_cpu runs on one thread at a time, and any thread may run it. The armu_engine functions, armu_cpu_new and armu_cpu_request_stop may be called from any thread.
   Reading the state of a running cpu from another thread is undefined. A fork needs a new armu_engine. A thread or vfork child needs a new armu_cpu on the same armu_engine.

   Features. The core implements a list of architecture features on top of ARMv8.0-A with FP and AdvSIMD (armu_feature_name lists them). It can report a feature
   to the guest only when all the instructions of the feature are implemented and have been compared with hardware. An engine has a set of those features, all of
   them unless armu_config.features names fewer: its ID_AA64* registers report exactly that set (and so do armu_engine_hwcaps and the Linux layer's AT_HWCAP and
   AT_HWCAP2), and it executes exactly the instructions of that set. An instruction of a feature the engine leaves out gives ARMU_FAULT_UNDEFINED, and armu_event_text
   says "FEAT_X is disabled for this engine". An instruction that is not implemented gives ARMU_FAULT_UNDEFINED too, and armu_event_text names its form, or says that
   its feature is outside the list.

   Guest-visible behaviour. For data accesses, an address with bit 55 clear ignores its top 8 bits (as Linux TBI0 does). Instruction fetch and armu_code_invalidate use
   the full address; a guest's ic ivau ignores the top byte of its address as a data access does. A guest mrs or msr works on NZCV, DIT (with FEAT_DIT), FPCR, FPSR, TPIDR_EL0 (read and write), TPIDRRO_EL0, CTR_EL0 (DIC = 0), DCZID_EL0, and MIDR, MPIDR, REVIDR and
   ID_AA64* (read only). Any other register gives ARMU_FAULT_SYSREG.
   An AArch32 mrc of CNTFRQ and mrrc of CNTVCT give ARMU_FAULT_SYSREG with pc at the instruction; the host answers them and advances pc by the length in reserved[1].
   FP control: the implemented bits of FPCR are AHP (26), DN (25), FZ (24), RMode (23:22) and FZ16 (19), mask 0x07c80000, and every floating-point instruction
   honours them as ARMv8.0 with FEAT_FP16 defines: the rounding mode of the arithmetic and of the conversions that do not name their own, flush-to-zero of
   denormal operands and of tiny results (FZ16 for half-precision arithmetic), the default NaN, and the alternative half-precision format of the conversions to
   and from a half. Every other bit is RES0: msr FPCR stores zero there. That
   includes the trap enables IOE, DZE, OFE, UFE, IXE and IDE (8 to 12 and 15): the core does not trap floating-point exceptions, which the architecture allows,
   so a guest that sets one reads it back as zero and no instruction ever stops for a flag. (A CPU that implements the traps keeps those bits; the hardware the
   core is compared with does.) FZ16 is RES0 in an engine without FEAT_FP16. mrs FPCR reads the state.
   FP status: the implemented bits of FPSR are QC (27), IDC (7), IXC (4), UFC (3), OFC (2), DZC (1) and IOC (0), mask 0x0800009f. Every floating-point instruction ORs into
   IOC, DZC, OFC, UFC, IXC and IDC the exceptions ARMv8.0 defines for it under the FPCR of the state: underflow is detected before rounding and UFC needs an inexact result
   too, except under FZ, where a flushed result raises UFC alone; IDC is raised for a denormal single or double operand that FZ reads as zero. Every saturating
   AdvSIMD instruction sets QC when a result saturates. mrs FPSR reads these bits. msr FPSR writes
   them and ignores the others, which are RES0 (N, Z, C and V belong to AArch32). armu_cpu_run returns ARMU_ERR_ARG when the state has an fpcr or fpsr bit outside its mask.
   DCZID_EL0 reads 0x14: DZP = 1, so guests do not use dc zva.
   Alignment (no FEAT_LSE2): LDXR, LDAXR, STXR, STLXR, LDAR, STLR and the atomic instructions of FEAT_LSE (CAS, SWP, LDADD and the like) must be aligned to their size, and LDXP,
   LDAXP, STXP, STLXP and CASP to the size of the pair. Otherwise they give ARMU_FAULT_ALIGN, before the exclusive monitor is looked at. Exclusive and atomic accesses are host
   atomic operations. A pair of doublewords has no 128-bit atomic on WebAssembly: the engine serializes the pairs among themselves with one lock, and a store of
   another cpu into one half of the pair (plain, exclusive or atomic) is not excluded. An atomic instruction needs memory that is readable and writable, also when its compare fails.
   LDTR and STTR access memory as LDR and STR do (EL0 has no other privilege). PRFM and the hints (YIELD, WFE, WFI, SEV, SEVL, CSDB) change nothing, and no address faults a prefetch.
   The alignment of SP is not checked: a load or store whose base is an SP that is not a multiple of 16 is made, where Linux, which enables the check for EL0, sends SIGBUS.

   Errors. The int32_t functions return ARMU_OK or a negative ARMU_ERR_* code, never a guest event: the code is a misuse of the caller or a failure of the
   host (ARMU_ERR_NOMEM). armu_strerror names the code.
   A NULL handle is a misuse code where the function returns one; armu_cpu_state_ptr returns NULL for it, armu_event_text 0 and the empty text, and the void functions do nothing.
   Versions. From 1.0.0 on, a release of the same major version may add to this header, mem.h, elf.h, so.h, profile.h, linux.h, host.h, paging.h and diagnostics.h,
   and removes or changes nothing: no function, structure member, constant or value of them is removed or changes its meaning (compat/unicorn.h follows
   its own Versions). A set of values the library returns (the kinds of an event, of a yield and of a fault, the ARMU_ERR_*
   codes) is open: a later release adds members, and a caller gives one it does not know to its default branch. A kind of event comes only to a caller
   that asked for it, by a run flag, a member of a configuration or a function it called, as ARMU_EV_BLOCK and ARMU_EV_NO_FRAME do. A structure the caller
   fills grows at its end, and one the library fills has a size that never changes (armu_config says how). A text (armu_event_text, armu_strerror, the err
   of armu_elf_load, armu_so_message) is for people: it may change in any release, and a program tests the codes and the kinds.
   What a guest observes follows the architecture: a release may correct a wrong result and implement what an earlier one refused, and an embedder relies on neither.
   The costs this header and mem.h give in bytes and in instructions, along with the compile policy in jit.h, are those of this version.
   A release may change these costs and hold code in another form, and keeps every function, option and value.
   Widths. Guest addresses, sizes and budgets are uint64_t. Host pointers and size_t have the width of the build (32 bits on wasm32, 64 on wasm64).
   WebAssembly builds need WASM_BIGINT because of the 64-bit arguments. A armu_mem_hook_fn must be a C function linked into the module.
   Allocator. The core has none of its own: it calls calloc and free, those of the C library it is linked with, or the embedder's where there is none
   (the freestanding static library; the two imports of armuser_core.wasm). calloc(n, size) returns a block of n * size zeroed bytes aligned to 8 bytes,
   or NULL when memory is short or the product overflows; free(NULL) does nothing. */
#ifndef ARMUSER_CPU_H
#define ARMUSER_CPU_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/version.h"

#ifdef __cplusplus
extern "C" {
#endif
/* The layouts below are checked where the language can: C11 and C++11. The header itself is C99 and C++98. */
#if defined(__cplusplus) && __cplusplus >= 201103L
#define ARMU_STATIC_ASSERT(c, m) static_assert(c, m)
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define ARMU_STATIC_ASSERT(c, m) _Static_assert(c, m)
#else
#define ARMU_STATIC_ASSERT(c, m) struct armu_engine
#endif

typedef struct armu_engine armu_engine;  /* address space, code cache, feature set; shared by all threads */
typedef struct armu_cpu armu_cpu;        /* one guest thread */

/* The configuration of an engine. A structure the caller fills begins with its size and grows only at its end: set size to sizeof(armu_config) as the
   caller compiled it (ARMU_CONFIG_INIT does, and zeroes the rest). armu_engine_new reads size first and nothing behind it before it has looked at it: it
   takes the members the caller's structure holds, reads the members it lacks as 0, and refuses a structure longer than its own unless every byte past its
   own members is 0 (ARMU_ERR_SIZE: the caller asks for what this library cannot do). A size below sizeof(uint32_t), above 65536 or one that ends inside a member is ARMU_ERR_SIZE too. So a caller built
   against older headers keeps working, and a newer one fails the call, never the program. A structure the library fills (armu_cpu_state, armu_event)
   has a size that never changes, with a reserved tail written as 0, where a later member reads 0 as the behaviour of the version that left it reserved.
   code_chunk_insns does not select the form of decoded pages on AArch32. On AArch64 it chooses between the speed of calls and the memory of decoded code (mem.h, armu_code_cache_bytes, has the numbers). The engine decodes a
   4 KiB page of code into records of 32 bytes a word, and keeps them
     1024 (or 0, the default)   whole (ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE): the 1024 records of a page in one block, taken when the first instruction of the page runs. Nothing is looked
                                up between two instructions of a page: a call to another function of the page and its return cost what any other
                                instruction costs.
     32, 64, 128, 256 or 512    in chunks of that many instructions, each taken when the first instruction of the chunk runs. A page of which little
                                runs, which is most pages of a large program, costs a fraction of the block; an instruction that leaves its
                                chunk, by a branch or by running on, costs a lookup, about as much as one more instruction.
   Any other number is ARMU_ERR_ARG. The choice changes nothing a guest can observe. The Linux layer has a field of the same name and unit whose 0
   is its own default, ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT (linux.h): 0 is "the default of this structure" in both, and the defaults differ.
   features, when it is not NULL, points to feature_words 64-bit words, the set of the engine (the features below); a word the caller does not give is 0.
   NULL is every feature the core reports (armu_features_default): a set that grows from one version to the next, as -cpu max does; a set the caller
   stores does not change. reserved is 0, else ARMU_ERR_ARG. */
#define ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE 1024
typedef struct {
  uint32_t size;                     /* sizeof(armu_config) as the caller compiled it: the first member in every version */
  uint32_t code_chunk_insns;         /* the instructions of a chunk of decoded code; 0 = ARMU_CODE_CHUNK_INSNS_WHOLE_PAGE */
  const uint64_t *features;          /* NULL = every feature the core reports; else the set of the engine, feature_words words */
  uint32_t feature_words;            /* the words features points to */
  uint32_t reserved;                 /* 0 */
} armu_config;
/* The initializer of an armu_config: its size and every other member 0, so the defaults. C++ has no designated initializers before C++20, and -Wextra
   warns of a member left out, so there it lists them. */
#ifdef __cplusplus
#define ARMU_CONFIG_INIT { sizeof(armu_config), 0, 0, 0, 0 }
#else
#define ARMU_CONFIG_INIT { .size = sizeof(armu_config) }
#endif

/* The features and their sets. A set is an array of 64-bit words, and feature k has the bit armu_feature_bit(k) of the whole array: the bit bit % 64 of
   the word bit / 64. The bit of a feature is found by its name and never changes from one version to the next, whatever the order of the list: a feature
   added later takes a bit no feature had. So a set an embedder stores stays valid, an engine made from it does not gain the features added since (they
   are in no stored set), and an embedder that passes NULL gets them. A set has as many words as armu_feature_words() says now, and a later version may
   say more: a caller passes the words it has, as sched_setaffinity takes the size of its mask.
   A function that fills a set writes the words it has and zeroes the rest of the words it is given, and returns ARMU_ERR_SIZE, writing nothing, when a
   feature of the result lies in a word beyond them. A function that reads a set (armu_config.features) takes the words it is not given as 0, and
   ARMU_ERR_UNIMPL names a bit of a feature this version does not report, whatever its word. A NULL set is ARMU_ERR_ARG.
   armu_engine_new takes a set that holds armu_features_base (ARMv8.0 FP and AdvSIMD: no engine is without them) and, for each of its features, the features
   armu_feature_requires names (the ID registers cannot express FEAT_PMULL without FEAT_AES); otherwise it returns ARMU_ERR_ARG. A set with a bit that is not in
   armu_features_default (a feature this version does not report) is ARMU_ERR_UNIMPL. The core does not check the dependencies between features that the
   architecture states outside the ID register fields (FEAT_FHM needs FEAT_FP16): a set without them is the caller's CPU model. */
uint32_t armu_feature_count(void);
const char *armu_feature_name(uint32_t k);       /* the Arm name of feature k < armu_feature_count(), "FEAT_LSE"; NULL for any other k */
uint32_t armu_feature_bit(uint32_t k);           /* the bit of feature k in a set; UINT32_MAX for any other k */
size_t armu_feature_words(void);                 /* the words of a set of this version: every armu_feature_bit(k) lies below 64 times it */
int32_t armu_feature_mask(uint32_t k, uint64_t *set, size_t words);       /* the set of the one feature k; ARMU_ERR_ARG for any other k */
int32_t armu_feature_requires(uint32_t k, uint64_t *set, size_t words);   /* the set of the features it cannot be selected without; ARMU_ERR_ARG for any other k */
int32_t armu_features_default(uint64_t *set, size_t words);               /* the set of every feature the core reports */
int32_t armu_features_base(uint64_t *set, size_t words);                  /* the set every engine has */
int32_t armu_engine_features(const armu_engine *e, uint64_t *set, size_t words);   /* the set of the engine */
/* Levels of the Arm architecture: "v8.0" to "v8.9" and "v9.0" to "v9.5" (armu_level_name lists them; a v9.n level holds the v8 level it implies, v9.0 v8.5).
   armu_level_features stores in set the features that an implementation with FP and AdvSIMD must have at that level and that the core reports: the features
   of the architecture's feature description that it makes mandatory, cumulative, on top of armu_features_base. "v8.0" is armu_features_base. Optional features
   are not in the set (the cryptographic ones, FEAT_FP16 and FEAT_FHM below v9.0): CPUs of one level differ in them, so the caller ORs them in. A feature that
   is mandatory only with an optional one (FEAT_FHM with FEAT_FP16 from v8.4) is not in the set of a v8 level. Features that only EL1 and above can see are
   not listed. The set is accepted by armu_engine_new, and it is the set of this version: a later one that has more of the features of a level returns them, so a
   caller that wants one set for good stores the words. It stores in *missing, unless that is NULL, the number of features the level makes mandatory that no
   engine of this core has (pointer authentication from v8.3, FEAT_BTI from v8.5, ...), and armu_level_missing names the i-th of them, or returns NULL when i is out
   of range. The set is then the mandatory features the core has, smaller than what the level requires: the caller decides whether to use it. An unknown name or a
   NULL name or set is ARMU_ERR_ARG; the words are filled as above. */
uint32_t armu_level_count(void);
const char *armu_level_name(uint32_t k);                                  /* "v8.0"; NULL for k >= armu_level_count() */
int32_t armu_level_features(const char *level, uint64_t *set, size_t words, uint32_t *missing);
const char *armu_level_missing(const char *level, uint32_t i);            /* "FEAT_BTI" */
/* What Linux on arm64 puts in AT_HWCAP, AT_HWCAP2, AT_HWCAP3 and on, in the words in this order, for a CPU with the features of the engine: the HWCAP_* and
   HWCAP2_* bits of the Linux arm64 uapi (asm/hwcap.h), HWCAP_CPUID included, because an mrs of the ID registers answers at EL0 as Linux emulates it. A word
   past the ones this version has is 0, and the words are filled as a set is (n words; ARMU_ERR_SIZE when a nonzero word lies beyond them). The Linux layer's
   auxiliary vector holds these values. An embedder that presents another operating system builds its own report from armu_engine_features and the names. */
int32_t armu_engine_hwcaps(const armu_engine *e, uint64_t *words, size_t n);

/* Guest register state, 1024 bytes with a fixed layout and no pointers. The layout is part of the ABI and never changes: state that does not fit the
   reserved area comes through an accessor of its own. The state is valid whenever armu_cpu_run is not executing, and the caller may read and write
   it there directly. armu_cpu_run reads it again on every call. Inside a run the core may keep registers in another form; the memory hook (mem.h) finds them in the state, to read. Copy all 1024 bytes when saving
   or restoring a state, so that fields added later travel with old callers. Keep DIT (bit 24 of pstate), which is the guest's, when writing the flags: do not
   write pstate = flags << 28. What the state does not define is zero: armu_cpu_run returns ARMU_ERR_ARG for a pstate bit other than N, Z, C, V and DIT (DIT too in an
   engine without FEAT_DIT), and for a pad or reserved word that is not 0, so that a later version can define them. */
typedef struct {
  uint64_t x[31], sp, pc;            /* offsets 0, 248, 256 */
  uint64_t tpidr_el0, tpidrro_el0;   /* 264, 272 */
  uint32_t pstate, fpcr, fpsr, pad[3]; /* 280, 284, 288; pstate uses the SPSR_EL1 bit layout, only N/Z/C/V (31:28) and DIT (24) defined, the others and pad are 0 */
  uint8_t v[32][16];                 /* 304; little-endian bytes of V0..V31 */
  uint64_t reserved[26];             /* 816; zero */
} armu_cpu_state;

/* Result of armu_cpu_run (64 bytes for good: the library writes the members below and reserved as 0, the place of members a later version adds, so a caller
   that ignores them is not disturbed). kind is an ARMU_EV_* value. When the event happens, state.pc is the next instruction to execute, except for ARMU_EV_FAULT,
   where it is the failing instruction. ARMU_EV_SYSCALL, ARMU_EV_HOSTCALL, ARMU_EV_FAULT, ARMU_EV_BREAKPOINT and ARMU_EV_NO_FRAME are exact to the instruction in every run.
   ARMU_EV_YIELD     code = ARMU_YIELD_BUDGET or ARMU_YIELD_STOP_REQUEST.
   ARMU_EV_SYSCALL   an svc instruction. code = imm16, pc = the instruction after the svc. Read x8 and x0..x5, write x0, and run again.
   ARMU_EV_HOSTCALL  pc entered the hostcall region (armu_engine_set_hostcall_region). addr = the address entered, pc = x30 (AArch32 returns through LR as BX LR).
   ARMU_EV_FAULT     code = an ARMU_FAULT_* kind. The failing instruction has not updated any register, and results of earlier instructions stay.
                   A store may have written part of its data before it faulted. The caller can fix the cause and run again to repeat the instruction.
                   addr = the first address of the failing access (for a pair, the failing element; for a page-crossing access, its first address;
                   for a load or store of vector structures, LD1 to LD4 and ST1 to ST4 in all their forms, which is made in pieces of at most 16
                   bytes from the lowest address, the failing piece).
                   size = the access size in bytes (of the element, of the piece), insn = the instruction word. armu_event_text names the instruction class or register.
                   A read or write that is not mapped has code = ARMU_FAULT_READ or ARMU_FAULT_WRITE. A permission failure adds ARMU_FAULT_PROT.
                   code & ARMU_FAULT_KIND_MASK is the kind, and the bits above it are modifiers: a later version may add one, and a caller compares the kind.
                   A fetch that fails has code = ARMU_FAULT_FETCH and addr = pc: size = 4 for a pc that is not mapped, with ARMU_FAULT_PROT for one that is
                   mapped and not executable; size = 0 for a pc that is not a multiple of 4. When the allocator has no memory for the decoded code of a
                   mapped, executable pc, the failure is the host's and no event of the guest: armu_cpu_run returns ARMU_ERR_NOMEM with the state unchanged
                   (pc at the instruction, the exclusive monitor kept) and armu_event_text as it was; the same run succeeds when the allocator has memory again.
                   Instructions and system registers the core does not know give ARMU_FAULT_UNDEFINED and ARMU_FAULT_SYSREG. insn and the text are
                   then those of the word that was decoded: a guest that has stored over the word since, without ic ivau, finds the old one there.
   ARMU_EV_BREAKPOINT  pc reached an address of armu_engine_set_breakpoints, before the fetch.
   ARMU_EV_BLOCK     only with ARMU_RUN_BLOCK_EVENTS: before a block runs. size = its size in bytes, code = 0, addr = pc. A block ends at a branch, an instruction that can fault,
                   a 4 KiB page boundary or an implementation limit. It is not reported again at the same pc until an instruction ran or pc changed.
   ARMU_EV_NO_FRAME  only in an engine with a frame region (mem.h, armu_mem_map_frames): the instruction at pc needs a page of the region that has no frame.
                   code = the access: ARMU_FAULT_FETCH, ARMU_FAULT_READ or ARMU_FAULT_WRITE. addr = the first byte the access needs in that page, with
                   the top byte cleared where it is ignored: (addr - lo) / 4096 is the index of the page in the table; pc for a fetch. size = the
                   access size in bytes, 4 for a fetch. insn = the instruction word, 0 for a fetch. It is not a fault of the guest: pc is the
                   instruction, no register is updated, the exclusive monitor is kept and armu_event_text is left as it was, so a guest takes the same
                   path whether or not its pages had frames. A store of a pair or of several registers may have written the elements before the one
                   that needs the page. The caller gives the page its frame and runs again, which executes the instruction from its start; run again
                   without the frame, it returns the same event. An access in two pages that both lack a frame gives the event for the first, then
                   for the second. A breakpoint at pc comes first. */
/* ran: the instructions the run executed. It counts the svc of ARMU_EV_SYSCALL and the branch into the region of ARMU_EV_HOSTCALL, and not the
   instruction at pc of ARMU_EV_FAULT (a fault of memory, brk, an undefined instruction, a trapped system register) or of ARMU_EV_NO_FRAME. With
   ARMU_RUN_EXACT it is exact. Without it, it is exact for ARMU_EV_YIELD, ARMU_EV_SYSCALL, ARMU_EV_HOSTCALL and ARMU_EV_FAULT, and may count at
   most the slack of the budget (armu_cpu_run) more or fewer for the other kinds. */
typedef struct { uint32_t kind, code; uint64_t addr; uint32_t insn, size; uint64_t ran; uint64_t reserved[4]; } armu_event;

/* The numbers of the three sets below never change, and each set is open (Versions, above). */
enum { ARMU_EV_YIELD = 1, ARMU_EV_SYSCALL, ARMU_EV_HOSTCALL, ARMU_EV_FAULT, ARMU_EV_BREAKPOINT, ARMU_EV_BLOCK, ARMU_EV_NO_FRAME };
enum { ARMU_YIELD_BUDGET = 1, ARMU_YIELD_STOP_REQUEST };
enum { ARMU_FAULT_FETCH = 1, ARMU_FAULT_READ, ARMU_FAULT_WRITE, ARMU_FAULT_UNDEFINED, ARMU_FAULT_SYSREG, ARMU_FAULT_BRK, ARMU_FAULT_ALIGN, ARMU_FAULT_PROT = 0x100 };
#define ARMU_FAULT_KIND_MASK 0xff   /* code & ARMU_FAULT_KIND_MASK is the kind of a fault; the bits above it are modifiers (ARMU_FAULT_PROT) */
/* Run flags. Without flags, the budget and a stop request take effect with a bounded delay. The flags below are chosen per run and cost nothing when unset.
   ARMU_RUN_EXACT         the budget ends the run after exactly that many instructions, and a stop request takes effect at the next instruction boundary.
   ARMU_RUN_BLOCK_EVENTS  report ARMU_EV_BLOCK before each block.
   ARMU_RUN_TRAP_SYSREG   return ARMU_FAULT_SYSREG instead of executing mrs, msr (msr DIT, #imm too) and sys (dc, ic) instructions; pc stays at the instruction and
                          armu_event_text names it. cfinv, xaflag and axflag, which are encoded as msr of a PSTATE field, are flag instructions and are executed.
   ARMU_RUN_MEM_HOOK         call the memory hook of mem.h. */
enum { ARMU_RUN_EXACT = 1, ARMU_RUN_BLOCK_EVENTS = 2, ARMU_RUN_TRAP_SYSREG = 4, ARMU_RUN_MEM_HOOK = 8 };

/* Return values of the int32_t functions: 0 = success, negative = misuse, not available or a failure of the host. The codes lie below the errno range (host.h), so that no number is
   in both families; the set is open: a later version adds codes, and a caller treats a negative code it does not know as a failure (armu_strerror names it
   or says "unknown error"). */
enum {
  ARMU_OK = 0,
  ARMU_ERR_ARG = -4097,      /* bad argument */
  ARMU_ERR_SIZE = -4098,     /* the size of a structure the caller fills is below its first member, above 65536 or ends inside a member, or the tail past the library's own members is not 0 */
  ARMU_ERR_NOMEM = -4099,
  ARMU_ERR_BUSY = -4100,     /* the cpu is busy, a cpu runs where none may, or a loader callback would wait */
  ARMU_ERR_UNIMPL = -4101,   /* the library does not do what was asked: armu_engine_new for a set that names a feature this version does not report, and where elf.h and linux.h say so */
  ARMU_ERR_UNMAPPED = -4102, /* guest address range not inside mapped memory */
  ARMU_ERR_NO_FRAME = -4103, /* a page of the guest address range is in the frame region and has no frame */
  ARMU_ERR_FORMAT = -4104,   /* a malformed file or snapshot (elf.h, so.h, linux.h) */
  ARMU_ERR_STATE = -4105,    /* valid arguments at a moment the call is not allowed (so.h, linux.h) */
  ARMU_ERR_HOST = -4106      /* a host function failed where no guest call takes its errno (linux.h) */
};

uint32_t armu_version(void);                                    /* major << 16 | minor << 8 | patch of the library; ARMU_VERSION (version.h) is that of the headers */
const char *armu_strerror(int32_t err);                         /* a static text, never NULL, valid for the life of the program; "unknown error" for a code this version does not know */
/* The ARM and Thumb engine owns its address space as armu_engine_new does.
   ARMU_ERR_ARG for NULL out, ARMU_ERR_NOMEM on allocation failure. armu_cpu_state_ptr returns NULL for its CPUs.
   SETEND BE and writes setting CPSR.E stop with "AArch32 unsupported instruction". Data is little-endian.
   armu_cpu_run with ARMU_RUN_BLOCK_EVENTS, ARMU_RUN_MEM_HOOK or ARMU_RUN_TRAP_SYSREG returns ARMU_ERR_UNIMPL.
   armu_engine_features returns an empty A64 set. armu_engine_hwcaps returns ARM Linux capabilities. */
int32_t armu_engine_new_aarch32(armu_engine **out);
typedef struct {
  uint32_t r[16];  /* R15 is the fetch address, aligned to two bytes in Thumb state and four in ARM state. */
  uint64_t d[32];
  uint32_t cpsr, fpscr, tpidruro, reserved;
} armu_aarch32_state;
ARMU_STATIC_ASSERT(sizeof(armu_aarch32_state) == 336, "armu_aarch32_state layout");
/* Copy a stopped ARM CPU to regs (write = 0) or replace its registers (write = 1). CPSR mode must be user (0x10),
   bit 5 selects Thumb and reserved must be zero. ARMU_ERR_BUSY while running, ARMU_ERR_ARG for NULL, an A64 CPU,
   another write value or invalid state. A refused write leaves every register unchanged. A successful write
   clears the exclusive reservation. ARMU_RUN_EXACT is the only supported run flag (others return ARMU_ERR_UNIMPL). */
int32_t armu_cpu_aarch32_state(armu_cpu *c, armu_aarch32_state *regs, uint32_t write);
int32_t armu_engine_new(const armu_config *cfg, armu_engine **out);   /* *out is NULL after a failure: no handle is made, and the code is the whole message */
void armu_engine_free(armu_engine *e);                            /* free every cpu of the engine first; a cpu left behind may only be freed, by armu_cpu_free */
/* From armu_jit_load, armu_aot_compare or armu_jit_recorded on the same engine
   returns ARMU_ERR_BUSY if another layout change holds the lock. */
/* For nonzero n, addrs must be aligned for uint64_t or the call returns ARMU_ERR_ARG. */
int32_t armu_engine_set_breakpoints(armu_engine *e, const uint64_t *addrs, size_t n);   /* pc == addrs[i] -> ARMU_EV_BREAKPOINT before the fetch, also for the first pc of a run; replaces the set with a copy of addrs, n = 0 clears it; applies to runs that start later; a run with breakpoints is exact */
/* pc inside [lo, lo + size) -> ARMU_EV_HOSTCALL, addr = that pc, pc := x30, however pc got there: a branch, a run that starts there, code that runs on into it. One region
   per engine; size = 0 is none. It must not overlap the direct region and must end below 2^64 (ARMU_ERR_ARG). It may cover pages of the page map: their words inside
   it are not instructions while it is there, and the decoded code of those pages is dropped by the call. Other cpus see a change at their next check point (mem.h).
   On AArch32 a nonempty region must end at or below 2^32. Entry returns through LR as BX LR, preserving arguments in r0-r3 and on the stack.
   An invalid LR with low bits 10 gives an unpredictable instruction fault at the entry address.
   From armu_jit_load, armu_aot_compare or armu_jit_recorded on this engine, returns ARMU_ERR_BUSY if another layout change holds the lock. */
int32_t armu_engine_set_hostcall_region(armu_engine *e, uint64_t lo, uint64_t size);
int32_t armu_cpu_new(armu_engine *e, armu_cpu **out);            /* *out is NULL after a failure */
void armu_cpu_free(armu_cpu *c);                                 /* not while the cpu runs, and not from its hook callback */
armu_cpu_state *armu_cpu_state_ptr(armu_cpu *c);                /* the state inside the cpu: the same pointer at every call, valid until armu_cpu_free */
/* Run until an event. budget = the number of instructions after which the run yields with ARMU_YIELD_BUDGET, 0 = no limit. Without ARMU_RUN_EXACT the
   budget is checked at taken branches and 4 KiB page crossings, so a run executes at most 1024 instructions past the budget on AArch64
   and 2048 on AArch32.
   A run on a cpu that is already running returns ARMU_ERR_BUSY, and so does a run that starts while another thread is inside armu_cpu_clear_exclusive,
   armu_sysreg_read, armu_sysreg_write or armu_event_text on the same cpu: they hold the cpu for the length of the call. The calls of jit.h that forget
   compiled code hold every cpu of their engine so, and those four wait until such a call is done. ARMU_RUN_MEM_HOOK without a hook set is ARMU_ERR_ARG, and so are a flag bit that is none of ARMU_RUN_*
   and a state with bits it does not define (armu_cpu_state). A run with ARMU_RUN_BLOCK_EVENTS, ARMU_RUN_MEM_HOOK or breakpoints is exact. */
int32_t armu_cpu_run(armu_cpu *c, uint64_t budget, uint32_t flags, armu_event *ev);
/* Callable from any thread and from the hook callback. A running cpu returns ARMU_EV_YIELD with ARMU_YIELD_STOP_REQUEST at its next check point (mem.h) unless
   another event comes first. The request is kept per cpu, also when the cpu is not running: the next run then returns
   ARMU_EV_YIELD with ARMU_YIELD_STOP_REQUEST without executing an instruction. Requests made before it are merged into one. Another event that comes first leaves the request pending.
   There is no cancel: ignore a yield you no longer want. */
void armu_cpu_request_stop(armu_cpu *c);
/* The exclusive monitor is not part of armu_cpu_state. It is value-based: it holds the address and the value the load-exclusive saw, and a
   store-exclusive is a compare-and-swap against it. It succeeds exactly when the monitor is set for that address and the memory still holds
   that value; a store of another cpu clears nothing. So it succeeds in two cases where hardware, which clears the monitor at any store of
   another cpu to the marked location, fails it: another cpu stored the value that was there, or other cpus changed the word and stored the
   old value back. A loop that computes the stored value from the loaded value alone, as every compiler-generated atomic does, cannot tell
   the difference. A cpu that is not run keeps its monitor: an embedder that takes turns between guest threads calls armu_cpu_clear_exclusive
   on the cpu that loses its turn, as a kernel clears the monitor of a thread it switches away from. ARMU_EV_SYSCALL, ARMU_EV_FAULT and ARMU_EV_BREAKPOINT clear it. ARMU_EV_YIELD, ARMU_EV_BLOCK, ARMU_EV_HOSTCALL and ARMU_EV_NO_FRAME keep it, so stepping one instruction at a time
   still completes a load-store exclusive loop. Call this outside a run after replacing the whole state (signal delivery, a context restore, a new test trial):
   on a cpu that runs, from another thread or from its hook callback, the call does nothing. Like the three below, it holds the cpu for the length of
   the call: an armu_cpu_run that another thread starts meanwhile returns ARMU_ERR_BUSY. */
void armu_cpu_clear_exclusive(armu_cpu *c);
/* Host access to the system registers guest code can use, DIT among them. enc holds bits 20:5 of the MRS/MSR word. A nonzero upper half of enc,
   an unknown register or a write to a read-only register returns ARMU_ERR_ARG. Not while the cpu runs (ARMU_ERR_BUSY). These two and armu_event_text
   hold the cpu as armu_cpu_clear_exclusive does. */
int32_t armu_sysreg_read(armu_cpu *c, uint32_t enc, uint64_t *val);
int32_t armu_sysreg_write(armu_cpu *c, uint32_t enc, uint64_t val);
/* The text of the last ARMU_EV_FAULT of this cpu (the instruction class or the register); any other event and a failed run leave it as it was, and a cpu that has
   had no fault has the empty text. It is copied while the call holds the cpu, so no pointer outlives a run another thread starts. snprintf-like: it writes at most
   n - 1 bytes and a NUL (nothing when n is 0 or buf is NULL) and returns the full length. Not while the cpu runs: then 0 and the empty text. The text is for people and
   may change in any release: a caller tests the kind and the code of the event. */
size_t armu_event_text(const armu_cpu *c, char *buf, size_t n);
/* The call chain of a cpu that does not run, as a profiler samples it: out[0] = pc, then the return addresses of the AArch64 frame records, innermost
   first, at most cap addresses in all; *n = the number written (0 when cap is 0). x29 points at a record of two doublewords, the caller's x29 and the
   return address, as a function compiled with frame pointers keeps. Each record is read as armu_mem_read reads (any protection, within mapped
   memory), and the walk ends at an x29 that is 0, not a multiple of 8 or not readable, at a return address of 0, and after a record whose caller's x29
   is not above its own: a guest that corrupts its stack gets a shorter chain and nothing else. A function without a frame record (a leaf, or code built
   without frame pointers) adds no frame, so its caller is missing. pc and the registers are exact whenever armu_cpu_run has returned, with compiled
   code too (jit.h). Returns ARMU_OK; ARMU_ERR_ARG for a NULL c or n, or a NULL out with cap not 0; ARMU_ERR_BUSY while the cpu runs (it holds the
   cpu as armu_cpu_clear_exclusive does). */
int32_t armu_cpu_call_chain(armu_cpu *c, uint64_t *out, size_t cap, size_t *n);

ARMU_STATIC_ASSERT(offsetof(armu_cpu_state, sp) == 248 && offsetof(armu_cpu_state, pc) == 256, "gpr");
ARMU_STATIC_ASSERT(offsetof(armu_cpu_state, tpidr_el0) == 264 && offsetof(armu_cpu_state, pstate) == 280, "sys");
ARMU_STATIC_ASSERT(offsetof(armu_cpu_state, v) == 304 && offsetof(armu_cpu_state, reserved) == 816, "simd");
ARMU_STATIC_ASSERT(sizeof(armu_cpu_state) == 1024, "state");
ARMU_STATIC_ASSERT(sizeof(armu_event) == 64 && offsetof(armu_event, ran) == 24 && offsetof(armu_event, reserved) == 32, "event");
ARMU_STATIC_ASSERT(sizeof(armu_config) == 16 + sizeof(void *), "config");
#undef ARMU_STATIC_ASSERT

#ifdef __cplusplus
}
#endif
#endif

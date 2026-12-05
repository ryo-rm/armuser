/* This header is an independent declaration of the names and values of the Unicorn API, written without the text of the upstream header.

   armuser: a C API with the names, argument orders and constant values of the Unicorn engine API (version 2.1), for AArch64 user-mode code only.
   A program written for Unicorn's arm64 mode builds against this header and links the armuser_unicorn_compat library instead of Unicorn.

   Model. One uc_engine is one armuser engine with one cpu (cpu.h). uc_emu_start runs armu_cpu_run in a loop and calls the hooks between runs, where the
   register state is in sync. The memory hooks UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE and UC_HOOK_MEM_READ_AFTER are the one exception: they are called from the
   memory hook of mem.h, inside a run.

   Arm and AArch64 are trademarks of Arm Limited, Linux is a trademark of Linus Torvalds, and Unicorn names the Unicorn Engine project; armuser is not
   affiliated with or endorsed by them.

   What differs from Unicorn.
   - uc_open accepts UC_ARCH_ARM64 with mode 0 only (little-endian AArch64). Any other architecture is UC_ERR_ARCH, any other mode UC_ERR_MODE.
   - The guest runs at EL0 and there is no EL1 state, no MMU and no exception entry. The registers UC_ARM64_REG_CPACR_EL1, TPIDR_EL1, ELR_*, SP_EL*, TTBR*,
     ESR_*, FAR_*, PAR_EL1, MAIR_EL1 and VBAR_* are UC_ERR_ARG. UC_ARM64_REG_CP_REG reaches the registers armu_sysreg_read and armu_sysreg_write know and reads SCTLR_EL1 as the constant 0x34D58800 (the RES1 bits, plus UCI, UCT, nTWE and nTWI, which the core implements at EL0; there is no EL1 state, so it cannot be written); any other
     is UC_ERR_ARG; it cannot be read inside a memory hook (the cpu is borrowed by the run). UC_ARM64_REG_PSTATE holds N, Z, C, V and DIT; a write ignores the other bits. UC_ARM64_REG_FPCR keeps the bits the core implements; a write ignores the others (cpu.h, FP control).
   - The CPU model of uc_ctl_set_cpu_model is recorded and read back. The instruction set and the ID registers are those of the core for every model.
   - Inside a UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE or UC_HOOK_MEM_READ_AFTER callback the functions that write registers, restore a context, write guest
     memory, change the memory map or the code cache, or start an emulation return UC_ERR_ARG and do nothing. Reading registers (except UC_ARM64_REG_CP_REG) and memory, uc_emu_stop,
     uc_hook_add and uc_hook_del work there. In such a callback pc is the accessing instruction and the registers hold their values from before it.
     The other hooks run between runs and may call every function except uc_emu_start (UC_ERR_RESOURCE: emulations do not nest). uc_close returns
     UC_ERR_RESOURCE in every hook: the emulation goes on using the engine.
   - Memory hooks: value is 0 for UC_MEM_READ, the bytes read for UC_MEM_READ_AFTER and the bytes written for UC_MEM_WRITE, at most the first 8 bytes of the
     access. A load or store pair gives one call per register. The hooks of an invalid access (UC_HOOK_MEM_*_UNMAPPED, UC_HOOK_MEM_*_PROT) get value 0.
     When such a hook returns true the instruction runs again, provided the address is now mapped with the permission; otherwise the error stands.
   - UC_HOOK_BLOCK reports a block where Unicorn begins a translation block: at the first instruction of an emulation, after a branch, an exception-generating
     instruction, an isb or an msr of a register other than NZCV, at a 4 KiB page boundary, and where execution resumes after a write of pc.
     size is the number of bytes up to the next instruction of the core that ends a block (cpu.h, ARMU_EV_BLOCK), which can be less than Unicorn's.
   - UC_HOOK_INSN takes UC_ARM64_INS_MRS, MSR, SYS or SYSL. The callback sees cp_reg->val = the register operand for MSR and SYS and 0 for MRS and SYSL.
   - Guest events without a Unicorn memory error: svc calls the UC_HOOK_INTR hooks with intno 2 and continues after the instruction; brk calls them with intno 7
     and an alignment fault with intno 4, pc staying at the instruction. Without such a hook they end the emulation with UC_ERR_EXCEPTION. An instruction or
     system register the core does not implement calls the UC_HOOK_INSN_INVALID hooks; if none returns true the emulation ends with UC_ERR_INSN_INVALID.
   - UC_HOOK_CODE, and a count given to uc_emu_start while any hook is installed, make the emulation run one instruction per armu_cpu_run.
   - Not available (UC_ERR_HOOK or UC_ERR_ARG): UC_HOOK_MEM_FETCH, UC_HOOK_EDGE_GENERATED, UC_HOOK_TCG_OPCODE, UC_HOOK_TLB_FILL, UC_TLB_VIRTUAL,
     UC_CTL_TB_REQUEST_CACHE, UC_CTL_TCG_BUFFER_SIZE, UC_CTL_CONTEXT_MEMORY and a page size other than 4096. Not declared: uc_mmio_map and the uc_vmem_* functions.
   - A context is the 1024 bytes of armu_cpu_state. uc_context_reg_* do not reach UC_ARM64_REG_CP_REG (UC_ERR_ARG).
   Threads. uc_emu_stop may be called from any thread. Every other function of one uc_engine belongs to the thread that runs it.
   Versions. The names, the values and the argument orders are those of Unicorn 2.1 and do not change. A later release may do more of what Unicorn does,
   and an entry of the list above then goes; it takes nothing away. */
#ifndef ARMUSER_COMPAT_UNICORN_H
#define ARMUSER_COMPAT_UNICORN_H
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct uc_struct;
typedef struct uc_struct uc_engine;
typedef size_t uc_hook;
struct uc_context;
typedef struct uc_context uc_context;

/* The Unicorn API version this header follows; uc_version returns it as major << 24 | minor << 16 | patch << 8 | extra. */
#define UC_API_MAJOR 2
#define UC_API_MINOR 1
#define UC_API_PATCH 4
#define UC_API_EXTRA 255
#define UC_VERSION_MAJOR UC_API_MAJOR
#define UC_VERSION_MINOR UC_API_MINOR
#define UC_VERSION_PATCH UC_API_PATCH
#define UC_VERSION_EXTRA UC_API_EXTRA
#define UC_MAKE_VERSION(major, minor) ((unsigned) (major) * 0x1000000u + (unsigned) (minor) * 0x10000u)
/* uc_emu_start counts its timeout in microseconds. */
#define UC_SECOND_SCALE 1000000
#define UC_MILISECOND_SCALE 1000

typedef enum uc_arch {
  UC_ARCH_ARM = 1, UC_ARCH_ARM64, UC_ARCH_MIPS, UC_ARCH_X86, UC_ARCH_PPC, UC_ARCH_SPARC, UC_ARCH_M68K, UC_ARCH_RISCV, UC_ARCH_S390X, UC_ARCH_TRICORE, UC_ARCH_MAX
} uc_arch;
typedef enum uc_mode { UC_MODE_LITTLE_ENDIAN = 0, UC_MODE_ARM = 0, UC_MODE_BIG_ENDIAN = 1 << 30 } uc_mode;

typedef enum uc_err {
  UC_ERR_OK = 0, UC_ERR_NOMEM, UC_ERR_ARCH, UC_ERR_HANDLE, UC_ERR_MODE, UC_ERR_VERSION, UC_ERR_READ_UNMAPPED, UC_ERR_WRITE_UNMAPPED, UC_ERR_FETCH_UNMAPPED,
  UC_ERR_HOOK, UC_ERR_INSN_INVALID, UC_ERR_MAP, UC_ERR_WRITE_PROT, UC_ERR_READ_PROT, UC_ERR_FETCH_PROT, UC_ERR_ARG, UC_ERR_READ_UNALIGNED,
  UC_ERR_WRITE_UNALIGNED, UC_ERR_FETCH_UNALIGNED, UC_ERR_HOOK_EXIST, UC_ERR_RESOURCE, UC_ERR_EXCEPTION, UC_ERR_OVERFLOW
} uc_err;

typedef enum uc_prot { UC_PROT_NONE = 0, UC_PROT_READ = 1, UC_PROT_WRITE = 2, UC_PROT_EXEC = 4, UC_PROT_ALL = 7 } uc_prot;
typedef enum uc_mem_type {
  UC_MEM_READ = 16, UC_MEM_WRITE, UC_MEM_FETCH, UC_MEM_READ_UNMAPPED, UC_MEM_WRITE_UNMAPPED, UC_MEM_FETCH_UNMAPPED, UC_MEM_WRITE_PROT, UC_MEM_READ_PROT,
  UC_MEM_FETCH_PROT, UC_MEM_READ_AFTER
} uc_mem_type;
/* begin and end are inclusive. */
typedef struct uc_mem_region { uint64_t begin, end; uint32_t perms; } uc_mem_region;

/* Hook types are bits: one uc_hook_add may install its callback for several types that share a callback type. */
typedef enum uc_hook_type {
  UC_HOOK_INTR = 1 << 0, UC_HOOK_INSN = 1 << 1, UC_HOOK_CODE = 1 << 2, UC_HOOK_BLOCK = 1 << 3,
  UC_HOOK_MEM_READ_UNMAPPED = 1 << 4, UC_HOOK_MEM_WRITE_UNMAPPED = 1 << 5, UC_HOOK_MEM_FETCH_UNMAPPED = 1 << 6,
  UC_HOOK_MEM_READ_PROT = 1 << 7, UC_HOOK_MEM_WRITE_PROT = 1 << 8, UC_HOOK_MEM_FETCH_PROT = 1 << 9,
  UC_HOOK_MEM_READ = 1 << 10, UC_HOOK_MEM_WRITE = 1 << 11, UC_HOOK_MEM_FETCH = 1 << 12, UC_HOOK_MEM_READ_AFTER = 1 << 13,
  UC_HOOK_INSN_INVALID = 1 << 14, UC_HOOK_EDGE_GENERATED = 1 << 15, UC_HOOK_TCG_OPCODE = 1 << 16, UC_HOOK_TLB_FILL = 1 << 17
} uc_hook_type;
/* Groups of the hook bits above, as literal masks. */
#define UC_HOOK_MEM_UNMAPPED 0x0070
#define UC_HOOK_MEM_PROT 0x0380
#define UC_HOOK_MEM_READ_INVALID 0x0090
#define UC_HOOK_MEM_WRITE_INVALID 0x0120
#define UC_HOOK_MEM_FETCH_INVALID 0x0240
#define UC_HOOK_MEM_INVALID 0x03f0
#define UC_HOOK_MEM_VALID 0x1c00

/* Callback types, by hook type. Each gets the user_data of its uc_hook_add last.
   uc_cb_hookcode_t          UC_HOOK_CODE (before each instruction, size 4) and UC_HOOK_BLOCK (before each block).
   uc_cb_hookintr_t          UC_HOOK_INTR.
   uc_cb_hookinsn_invalid_t  UC_HOOK_INSN_INVALID; true = the callback handled the instruction and the emulation continues at pc.
   uc_cb_hookmem_t           UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_HOOK_MEM_READ_AFTER.
   uc_cb_eventmem_t          UC_HOOK_MEM_*_UNMAPPED and UC_HOOK_MEM_*_PROT; true = run the instruction again, false = end the emulation with the error.
   uc_cb_insn_sys_t          UC_HOOK_INSN; nonzero = skip the instruction (the callback has written reg, the register operand, itself). */
typedef void (*uc_cb_hookcode_t)(uc_engine *uc, uint64_t address, uint32_t size, void *user_data);
typedef void (*uc_cb_hookintr_t)(uc_engine *uc, uint32_t intno, void *user_data);
typedef bool (*uc_cb_hookinsn_invalid_t)(uc_engine *uc, void *user_data);
typedef void (*uc_cb_hookmem_t)(uc_engine *uc, uc_mem_type type, uint64_t address, int size, int64_t value, void *user_data);
typedef bool (*uc_cb_eventmem_t)(uc_engine *uc, uc_mem_type type, uint64_t address, int size, int64_t value, void *user_data);

typedef enum uc_query_type { UC_QUERY_MODE = 1, UC_QUERY_PAGE_SIZE, UC_QUERY_ARCH, UC_QUERY_TIMEOUT } uc_query_type;

/* uc_ctl requests. A request is a uc_control_type with the number of arguments in bits 29:26 and the direction in bits 31:30; the uc_ctl_* macros build them. */
#define UC_CTL_IO_NONE (0)
#define UC_CTL_IO_WRITE (1)
#define UC_CTL_IO_READ (2)
#define UC_CTL_IO_READ_WRITE (3)
#define UC_CTL(type, nr, rw) ((uc_control_type) (((unsigned) (rw) << 30) | ((unsigned) (nr) << 26) | (unsigned) (type)))
#define UC_CTL_NONE(type, nr) UC_CTL(type, nr, UC_CTL_IO_NONE)
#define UC_CTL_READ(type, nr) UC_CTL(type, nr, UC_CTL_IO_READ)
#define UC_CTL_WRITE(type, nr) UC_CTL(type, nr, UC_CTL_IO_WRITE)
#define UC_CTL_READ_WRITE(type, nr) UC_CTL(type, nr, UC_CTL_IO_READ_WRITE)
typedef enum uc_tlb_type { UC_TLB_CPU = 0, UC_TLB_VIRTUAL } uc_tlb_type;
typedef enum uc_control_type {
  UC_CTL_UC_MODE = 0, UC_CTL_UC_PAGE_SIZE, UC_CTL_UC_ARCH, UC_CTL_UC_TIMEOUT, UC_CTL_UC_USE_EXITS, UC_CTL_UC_EXITS_CNT, UC_CTL_UC_EXITS, UC_CTL_CPU_MODEL,
  UC_CTL_TB_REQUEST_CACHE, UC_CTL_TB_REMOVE_CACHE, UC_CTL_TB_FLUSH, UC_CTL_TLB_FLUSH, UC_CTL_TLB_TYPE, UC_CTL_TCG_BUFFER_SIZE, UC_CTL_CONTEXT_MODE
} uc_control_type;
typedef enum uc_context_content { UC_CTL_CONTEXT_CPU = 1, UC_CTL_CONTEXT_MEMORY = 2 } uc_context_content;
/* Argument types: mode, arch, model: int * (get), int (set). page size: uint32_t * (get), uint32_t (set). timeout: uint64_t *. exits count: size_t *.
   exits: uint64_t *buffer, size_t len. remove_cache: uint64_t address, uint64_t end (exclusive). tlb mode, context mode: int.
   With exits enabled, uc_emu_start ignores its until argument and stops where pc reaches one of the exits, which the core takes as breakpoints (armu_engine_set_breakpoints). */
#define uc_ctl_get_mode(uc, mode) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_MODE, 1), (mode))
#define uc_ctl_get_page_size(uc, ptr) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_PAGE_SIZE, 1), (ptr))
#define uc_ctl_set_page_size(uc, page_size) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_UC_PAGE_SIZE, 1), (page_size))
#define uc_ctl_get_arch(uc, arch) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_ARCH, 1), (arch))
#define uc_ctl_get_timeout(uc, ptr) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_TIMEOUT, 1), (ptr))
#define uc_ctl_exits_enable(uc) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_UC_USE_EXITS, 1), 1)
#define uc_ctl_exits_disable(uc) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_UC_USE_EXITS, 1), 0)
#define uc_ctl_get_exits_cnt(uc, ptr) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_EXITS_CNT, 1), (ptr))
#define uc_ctl_get_exits(uc, buffer, len) uc_ctl(uc, UC_CTL_READ(UC_CTL_UC_EXITS, 2), (buffer), (len))
#define uc_ctl_set_exits(uc, buffer, len) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_UC_EXITS, 2), (buffer), (len))
#define uc_ctl_get_cpu_model(uc, model) uc_ctl(uc, UC_CTL_READ(UC_CTL_CPU_MODEL, 1), (model))
#define uc_ctl_set_cpu_model(uc, model) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_CPU_MODEL, 1), (model))
#define uc_ctl_remove_cache(uc, address, end) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_TB_REMOVE_CACHE, 2), (address), (end))
#define uc_ctl_flush_tb(uc) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_TB_FLUSH, 0))
#define uc_ctl_flush_tlb(uc) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_TLB_FLUSH, 0))
#define uc_ctl_tlb_mode(uc, mode) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_TLB_TYPE, 1), (mode))
#define uc_ctl_context_mode(uc, mode) uc_ctl(uc, UC_CTL_WRITE(UC_CTL_CONTEXT_MODE, 1), (mode))

/* AArch64. */
typedef enum uc_cpu_arm64 { UC_CPU_ARM64_A57 = 0, UC_CPU_ARM64_A53, UC_CPU_ARM64_A72, UC_CPU_ARM64_MAX, UC_CPU_ARM64_ENDING } uc_cpu_arm64;
/* The value of UC_ARM64_REG_CP_REG: the encoding of a system register and its value. */
typedef struct uc_arm64_cp_reg { uint32_t crn, crm, op0, op1, op2; uint64_t val; } uc_arm64_cp_reg;
/* Register ids and the size of their value in bytes: X, SP, PC, TPIDR*: 8. W, WSP, NZCV, PSTATE, FPCR, FPSR: 4. B: 1, H: 2, S: 4, D: 8, Q and V: 16.
   XZR and WZR read as 0 and ignore writes. A write of W clears the upper half of X; a write of B, H, S or D keeps the other bytes of V.
   uc_reg_read and uc_reg_write trust the buffer to have that size; the *2 functions take its size, return UC_ERR_OVERFLOW when it is smaller and store the size used. */
typedef enum uc_arm64_reg {
  UC_ARM64_REG_INVALID = 0, UC_ARM64_REG_X29, UC_ARM64_REG_X30, UC_ARM64_REG_NZCV, UC_ARM64_REG_SP, UC_ARM64_REG_WSP, UC_ARM64_REG_WZR, UC_ARM64_REG_XZR,
  UC_ARM64_REG_B0 = 8, UC_ARM64_REG_B1, UC_ARM64_REG_B2, UC_ARM64_REG_B3, UC_ARM64_REG_B4, UC_ARM64_REG_B5, UC_ARM64_REG_B6, UC_ARM64_REG_B7,
  UC_ARM64_REG_B8, UC_ARM64_REG_B9, UC_ARM64_REG_B10, UC_ARM64_REG_B11, UC_ARM64_REG_B12, UC_ARM64_REG_B13, UC_ARM64_REG_B14, UC_ARM64_REG_B15,
  UC_ARM64_REG_B16, UC_ARM64_REG_B17, UC_ARM64_REG_B18, UC_ARM64_REG_B19, UC_ARM64_REG_B20, UC_ARM64_REG_B21, UC_ARM64_REG_B22, UC_ARM64_REG_B23,
  UC_ARM64_REG_B24, UC_ARM64_REG_B25, UC_ARM64_REG_B26, UC_ARM64_REG_B27, UC_ARM64_REG_B28, UC_ARM64_REG_B29, UC_ARM64_REG_B30, UC_ARM64_REG_B31,
  UC_ARM64_REG_D0 = 40, UC_ARM64_REG_D1, UC_ARM64_REG_D2, UC_ARM64_REG_D3, UC_ARM64_REG_D4, UC_ARM64_REG_D5, UC_ARM64_REG_D6, UC_ARM64_REG_D7,
  UC_ARM64_REG_D8, UC_ARM64_REG_D9, UC_ARM64_REG_D10, UC_ARM64_REG_D11, UC_ARM64_REG_D12, UC_ARM64_REG_D13, UC_ARM64_REG_D14, UC_ARM64_REG_D15,
  UC_ARM64_REG_D16, UC_ARM64_REG_D17, UC_ARM64_REG_D18, UC_ARM64_REG_D19, UC_ARM64_REG_D20, UC_ARM64_REG_D21, UC_ARM64_REG_D22, UC_ARM64_REG_D23,
  UC_ARM64_REG_D24, UC_ARM64_REG_D25, UC_ARM64_REG_D26, UC_ARM64_REG_D27, UC_ARM64_REG_D28, UC_ARM64_REG_D29, UC_ARM64_REG_D30, UC_ARM64_REG_D31,
  UC_ARM64_REG_H0 = 72, UC_ARM64_REG_H1, UC_ARM64_REG_H2, UC_ARM64_REG_H3, UC_ARM64_REG_H4, UC_ARM64_REG_H5, UC_ARM64_REG_H6, UC_ARM64_REG_H7,
  UC_ARM64_REG_H8, UC_ARM64_REG_H9, UC_ARM64_REG_H10, UC_ARM64_REG_H11, UC_ARM64_REG_H12, UC_ARM64_REG_H13, UC_ARM64_REG_H14, UC_ARM64_REG_H15,
  UC_ARM64_REG_H16, UC_ARM64_REG_H17, UC_ARM64_REG_H18, UC_ARM64_REG_H19, UC_ARM64_REG_H20, UC_ARM64_REG_H21, UC_ARM64_REG_H22, UC_ARM64_REG_H23,
  UC_ARM64_REG_H24, UC_ARM64_REG_H25, UC_ARM64_REG_H26, UC_ARM64_REG_H27, UC_ARM64_REG_H28, UC_ARM64_REG_H29, UC_ARM64_REG_H30, UC_ARM64_REG_H31,
  UC_ARM64_REG_Q0 = 104, UC_ARM64_REG_Q1, UC_ARM64_REG_Q2, UC_ARM64_REG_Q3, UC_ARM64_REG_Q4, UC_ARM64_REG_Q5, UC_ARM64_REG_Q6, UC_ARM64_REG_Q7,
  UC_ARM64_REG_Q8, UC_ARM64_REG_Q9, UC_ARM64_REG_Q10, UC_ARM64_REG_Q11, UC_ARM64_REG_Q12, UC_ARM64_REG_Q13, UC_ARM64_REG_Q14, UC_ARM64_REG_Q15,
  UC_ARM64_REG_Q16, UC_ARM64_REG_Q17, UC_ARM64_REG_Q18, UC_ARM64_REG_Q19, UC_ARM64_REG_Q20, UC_ARM64_REG_Q21, UC_ARM64_REG_Q22, UC_ARM64_REG_Q23,
  UC_ARM64_REG_Q24, UC_ARM64_REG_Q25, UC_ARM64_REG_Q26, UC_ARM64_REG_Q27, UC_ARM64_REG_Q28, UC_ARM64_REG_Q29, UC_ARM64_REG_Q30, UC_ARM64_REG_Q31,
  UC_ARM64_REG_S0 = 136, UC_ARM64_REG_S1, UC_ARM64_REG_S2, UC_ARM64_REG_S3, UC_ARM64_REG_S4, UC_ARM64_REG_S5, UC_ARM64_REG_S6, UC_ARM64_REG_S7,
  UC_ARM64_REG_S8, UC_ARM64_REG_S9, UC_ARM64_REG_S10, UC_ARM64_REG_S11, UC_ARM64_REG_S12, UC_ARM64_REG_S13, UC_ARM64_REG_S14, UC_ARM64_REG_S15,
  UC_ARM64_REG_S16, UC_ARM64_REG_S17, UC_ARM64_REG_S18, UC_ARM64_REG_S19, UC_ARM64_REG_S20, UC_ARM64_REG_S21, UC_ARM64_REG_S22, UC_ARM64_REG_S23,
  UC_ARM64_REG_S24, UC_ARM64_REG_S25, UC_ARM64_REG_S26, UC_ARM64_REG_S27, UC_ARM64_REG_S28, UC_ARM64_REG_S29, UC_ARM64_REG_S30, UC_ARM64_REG_S31,
  UC_ARM64_REG_W0 = 168, UC_ARM64_REG_W1, UC_ARM64_REG_W2, UC_ARM64_REG_W3, UC_ARM64_REG_W4, UC_ARM64_REG_W5, UC_ARM64_REG_W6, UC_ARM64_REG_W7,
  UC_ARM64_REG_W8, UC_ARM64_REG_W9, UC_ARM64_REG_W10, UC_ARM64_REG_W11, UC_ARM64_REG_W12, UC_ARM64_REG_W13, UC_ARM64_REG_W14, UC_ARM64_REG_W15,
  UC_ARM64_REG_W16, UC_ARM64_REG_W17, UC_ARM64_REG_W18, UC_ARM64_REG_W19, UC_ARM64_REG_W20, UC_ARM64_REG_W21, UC_ARM64_REG_W22, UC_ARM64_REG_W23,
  UC_ARM64_REG_W24, UC_ARM64_REG_W25, UC_ARM64_REG_W26, UC_ARM64_REG_W27, UC_ARM64_REG_W28, UC_ARM64_REG_W29, UC_ARM64_REG_W30,
  UC_ARM64_REG_X0 = 199, UC_ARM64_REG_X1, UC_ARM64_REG_X2, UC_ARM64_REG_X3, UC_ARM64_REG_X4, UC_ARM64_REG_X5, UC_ARM64_REG_X6, UC_ARM64_REG_X7,
  UC_ARM64_REG_X8, UC_ARM64_REG_X9, UC_ARM64_REG_X10, UC_ARM64_REG_X11, UC_ARM64_REG_X12, UC_ARM64_REG_X13, UC_ARM64_REG_X14, UC_ARM64_REG_X15,
  UC_ARM64_REG_X16, UC_ARM64_REG_X17, UC_ARM64_REG_X18, UC_ARM64_REG_X19, UC_ARM64_REG_X20, UC_ARM64_REG_X21, UC_ARM64_REG_X22, UC_ARM64_REG_X23,
  UC_ARM64_REG_X24, UC_ARM64_REG_X25, UC_ARM64_REG_X26, UC_ARM64_REG_X27, UC_ARM64_REG_X28,
  UC_ARM64_REG_V0 = 228, UC_ARM64_REG_V1, UC_ARM64_REG_V2, UC_ARM64_REG_V3, UC_ARM64_REG_V4, UC_ARM64_REG_V5, UC_ARM64_REG_V6, UC_ARM64_REG_V7,
  UC_ARM64_REG_V8, UC_ARM64_REG_V9, UC_ARM64_REG_V10, UC_ARM64_REG_V11, UC_ARM64_REG_V12, UC_ARM64_REG_V13, UC_ARM64_REG_V14, UC_ARM64_REG_V15,
  UC_ARM64_REG_V16, UC_ARM64_REG_V17, UC_ARM64_REG_V18, UC_ARM64_REG_V19, UC_ARM64_REG_V20, UC_ARM64_REG_V21, UC_ARM64_REG_V22, UC_ARM64_REG_V23,
  UC_ARM64_REG_V24, UC_ARM64_REG_V25, UC_ARM64_REG_V26, UC_ARM64_REG_V27, UC_ARM64_REG_V28, UC_ARM64_REG_V29, UC_ARM64_REG_V30, UC_ARM64_REG_V31,
  UC_ARM64_REG_PC, UC_ARM64_REG_CPACR_EL1, UC_ARM64_REG_TPIDR_EL0, UC_ARM64_REG_TPIDRRO_EL0, UC_ARM64_REG_TPIDR_EL1, UC_ARM64_REG_PSTATE,
  UC_ARM64_REG_ELR_EL0, UC_ARM64_REG_ELR_EL1, UC_ARM64_REG_ELR_EL2, UC_ARM64_REG_ELR_EL3,
  UC_ARM64_REG_SP_EL0, UC_ARM64_REG_SP_EL1, UC_ARM64_REG_SP_EL2, UC_ARM64_REG_SP_EL3, UC_ARM64_REG_TTBR0_EL1, UC_ARM64_REG_TTBR1_EL1,
  UC_ARM64_REG_ESR_EL0, UC_ARM64_REG_ESR_EL1, UC_ARM64_REG_ESR_EL2, UC_ARM64_REG_ESR_EL3,
  UC_ARM64_REG_FAR_EL0, UC_ARM64_REG_FAR_EL1, UC_ARM64_REG_FAR_EL2, UC_ARM64_REG_FAR_EL3, UC_ARM64_REG_PAR_EL1, UC_ARM64_REG_MAIR_EL1,
  UC_ARM64_REG_VBAR_EL0, UC_ARM64_REG_VBAR_EL1, UC_ARM64_REG_VBAR_EL2, UC_ARM64_REG_VBAR_EL3,
  UC_ARM64_REG_CP_REG, UC_ARM64_REG_FPCR, UC_ARM64_REG_FPSR, UC_ARM64_REG_ENDING,
  UC_ARM64_REG_IP0 = UC_ARM64_REG_X16, UC_ARM64_REG_IP1 = UC_ARM64_REG_X17, UC_ARM64_REG_FP = UC_ARM64_REG_X29, UC_ARM64_REG_LR = UC_ARM64_REG_X30
} uc_arm64_reg;
typedef uint32_t (*uc_cb_insn_sys_t)(uc_engine *uc, uc_arm64_reg reg, const uc_arm64_cp_reg *cp_reg, void *user_data);
typedef enum uc_arm64_insn { UC_ARM64_INS_INVALID = 0, UC_ARM64_INS_MRS, UC_ARM64_INS_MSR, UC_ARM64_INS_SYS, UC_ARM64_INS_SYSL, UC_ARM64_INS_ENDING } uc_arm64_insn;

unsigned int uc_version(unsigned int *major, unsigned int *minor);   /* major and minor may be NULL */
bool uc_arch_supported(uc_arch arch);
uc_err uc_open(uc_arch arch, uc_mode mode, uc_engine **uc);
uc_err uc_close(uc_engine *uc);
uc_err uc_query(uc_engine *uc, uc_query_type type, size_t *result);  /* UC_QUERY_TIMEOUT: 1 when the last uc_emu_start ended at its timeout */
uc_err uc_ctl(uc_engine *uc, uc_control_type control, ...);
uc_err uc_errno(uc_engine *uc);                                       /* the result of the last uc_emu_start */
const char *uc_strerror(uc_err code);                                 /* a static text, for people */

uc_err uc_reg_write(uc_engine *uc, int regid, const void *value);
uc_err uc_reg_read(uc_engine *uc, int regid, void *value);
uc_err uc_reg_write2(uc_engine *uc, int regid, const void *value, size_t *size);
uc_err uc_reg_read2(uc_engine *uc, int regid, void *value, size_t *size);
/* The batch functions stop at the first register that fails and return its error. */
uc_err uc_reg_write_batch(uc_engine *uc, int const *regs, void *const *vals, int count);
uc_err uc_reg_read_batch(uc_engine *uc, int const *regs, void **vals, int count);
uc_err uc_reg_write_batch2(uc_engine *uc, int const *regs, const void *const *vals, size_t *sizes, int count);
uc_err uc_reg_read_batch2(uc_engine *uc, int const *regs, void *const *vals, size_t *sizes, int count);

/* Memory. address and size are multiples of 4096 and size > 0 (UC_ERR_ARG), and perms is a combination of UC_PROT_* (UC_ERR_ARG); as in Unicorn,
   uc_mem_unmap and uc_mem_protect of size 0 at an aligned address do nothing and return UC_ERR_OK. A new region may not
   overlap an existing one (UC_ERR_MAP). uc_mem_map_ptr maps the caller's memory, which must stay valid until the region is unmapped or the engine closed.
   uc_mem_unmap and uc_mem_protect need the whole range mapped (UC_ERR_NOMEM) and split the regions at its ends. uc_mem_read and uc_mem_write ignore the
   permissions and need the whole range mapped (UC_ERR_READ_UNMAPPED, UC_ERR_WRITE_UNMAPPED); uc_mem_write also invalidates the code it overlaps.
   uc_mem_regions returns the regions by address in an array for uc_free. */
uc_err uc_mem_map(uc_engine *uc, uint64_t address, uint64_t size, uint32_t perms);
uc_err uc_mem_map_ptr(uc_engine *uc, uint64_t address, uint64_t size, uint32_t perms, void *ptr);
uc_err uc_mem_unmap(uc_engine *uc, uint64_t address, uint64_t size);
uc_err uc_mem_protect(uc_engine *uc, uint64_t address, uint64_t size, uint32_t perms);
uc_err uc_mem_regions(uc_engine *uc, uc_mem_region **regions, uint32_t *count);
uc_err uc_mem_write(uc_engine *uc, uint64_t address, const void *bytes, uint64_t size);
uc_err uc_mem_read(uc_engine *uc, uint64_t address, void *bytes, uint64_t size);
uc_err uc_free(void *mem);

/* Run from begin until pc reaches until, count instructions have run (0 = no limit), timeout microseconds have passed (0 = no limit), uc_emu_stop is
   called, or an error. On a memory error pc is the failing instruction and no register of that instruction has changed.
   uc_emu_stop does nothing when no emulation runs; in a hook it takes effect before the next instruction. */
uc_err uc_emu_start(uc_engine *uc, uint64_t begin, uint64_t until, uint64_t timeout, size_t count);
uc_err uc_emu_stop(uc_engine *uc);

/* Install callback for the hook types in type; *hh names the hook for uc_hook_del. The callback is called for an address in [begin, end], or for every
   address when begin > end. UC_HOOK_INTR and UC_HOOK_INSN_INVALID ignore begin and end, as in Unicorn. UC_HOOK_INSN takes one more argument, the uc_arm64_insn (int). A type that is not available, or types of more than one callback type, is UC_ERR_HOOK. */
uc_err uc_hook_add(uc_engine *uc, uc_hook *hh, int type, void *callback, void *user_data, uint64_t begin, uint64_t end, ...);
uc_err uc_hook_del(uc_engine *uc, uc_hook hh);

/* A context holds the registers of one moment. uc_context_alloc allocates one for uc_context_free; uc_context_save also fills a caller's buffer of
   uc_context_size bytes. uc_context_restore also clears the exclusive monitor. */
uc_err uc_context_alloc(uc_engine *uc, uc_context **context);
uc_err uc_context_save(uc_engine *uc, uc_context *context);
uc_err uc_context_restore(uc_engine *uc, uc_context *context);
size_t uc_context_size(uc_engine *uc);
uc_err uc_context_free(uc_context *context);
uc_err uc_context_reg_write(uc_context *ctx, int regid, const void *value);
uc_err uc_context_reg_read(uc_context *ctx, int regid, void *value);
uc_err uc_context_reg_write2(uc_context *ctx, int regid, const void *value, size_t *size);
uc_err uc_context_reg_read2(uc_context *ctx, int regid, void *value, size_t *size);
uc_err uc_context_reg_write_batch(uc_context *ctx, int const *regs, void *const *vals, int count);
uc_err uc_context_reg_read_batch(uc_context *ctx, int const *regs, void **vals, int count);
uc_err uc_context_reg_write_batch2(uc_context *ctx, int const *regs, const void *const *vals, size_t *sizes, int count);
uc_err uc_context_reg_read_batch2(uc_context *ctx, int const *regs, void *const *vals, size_t *sizes, int count);

#ifdef __cplusplus
}
#endif
#endif

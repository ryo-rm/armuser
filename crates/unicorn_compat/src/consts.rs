// The numeric values of include/armuser/compat/unicorn.h that the implementation uses.
pub const UC_API_MAJOR: u32 = 2;
pub const UC_API_MINOR: u32 = 1;
pub const UC_API_PATCH: u32 = 4;
pub const UC_API_EXTRA: u32 = 255;

pub const UC_ARCH_ARM64: u32 = 2;
pub const UC_CPU_ARM64_A72: i32 = 2;
pub const UC_CPU_ARM64_ENDING: i32 = 4;

pub const UC_ERR_OK: u32 = 0;
pub const UC_ERR_NOMEM: u32 = 1;
pub const UC_ERR_ARCH: u32 = 2;
pub const UC_ERR_HANDLE: u32 = 3;
pub const UC_ERR_MODE: u32 = 4;
pub const UC_ERR_VERSION: u32 = 5;
pub const UC_ERR_READ_UNMAPPED: u32 = 6;
pub const UC_ERR_WRITE_UNMAPPED: u32 = 7;
pub const UC_ERR_FETCH_UNMAPPED: u32 = 8;
pub const UC_ERR_HOOK: u32 = 9;
pub const UC_ERR_INSN_INVALID: u32 = 10;
pub const UC_ERR_MAP: u32 = 11;
pub const UC_ERR_WRITE_PROT: u32 = 12;
pub const UC_ERR_READ_PROT: u32 = 13;
pub const UC_ERR_FETCH_PROT: u32 = 14;
pub const UC_ERR_ARG: u32 = 15;
pub const UC_ERR_READ_UNALIGNED: u32 = 16;
pub const UC_ERR_WRITE_UNALIGNED: u32 = 17;
pub const UC_ERR_FETCH_UNALIGNED: u32 = 18;
pub const UC_ERR_HOOK_EXIST: u32 = 19;
pub const UC_ERR_RESOURCE: u32 = 20;
pub const UC_ERR_EXCEPTION: u32 = 21;
pub const UC_ERR_OVERFLOW: u32 = 22;

pub const UC_PROT_READ: u32 = 1;
pub const UC_PROT_WRITE: u32 = 2;
pub const UC_PROT_EXEC: u32 = 4;
pub const UC_PROT_ALL: u32 = 7;

pub const UC_MEM_READ: u32 = 16;
pub const UC_MEM_WRITE: u32 = 17;
pub const UC_MEM_READ_UNMAPPED: u32 = 19;
pub const UC_MEM_WRITE_UNMAPPED: u32 = 20;
pub const UC_MEM_FETCH_UNMAPPED: u32 = 21;
pub const UC_MEM_WRITE_PROT: u32 = 22;
pub const UC_MEM_READ_PROT: u32 = 23;
pub const UC_MEM_FETCH_PROT: u32 = 24;
pub const UC_MEM_READ_AFTER: u32 = 25;

pub const UC_HOOK_INTR: u32 = 1 << 0;
pub const UC_HOOK_INSN: u32 = 1 << 1;
pub const UC_HOOK_CODE: u32 = 1 << 2;
pub const UC_HOOK_BLOCK: u32 = 1 << 3;
pub const UC_HOOK_MEM_READ_UNMAPPED: u32 = 1 << 4;
pub const UC_HOOK_MEM_WRITE_UNMAPPED: u32 = 1 << 5;
pub const UC_HOOK_MEM_FETCH_UNMAPPED: u32 = 1 << 6;
pub const UC_HOOK_MEM_READ_PROT: u32 = 1 << 7;
pub const UC_HOOK_MEM_WRITE_PROT: u32 = 1 << 8;
pub const UC_HOOK_MEM_FETCH_PROT: u32 = 1 << 9;
pub const UC_HOOK_MEM_READ: u32 = 1 << 10;
pub const UC_HOOK_MEM_WRITE: u32 = 1 << 11;
pub const UC_HOOK_MEM_READ_AFTER: u32 = 1 << 13;
pub const UC_HOOK_INSN_INVALID: u32 = 1 << 14;
// The hook types the layer implements; any other bit is UC_ERR_HOOK.
pub const UC_HOOK_AVAILABLE: u32 = ((1 << 12) - 1) | UC_HOOK_MEM_READ_AFTER | UC_HOOK_INSN_INVALID;
pub const UC_HOOK_MEM_WATCHED: u32 = UC_HOOK_MEM_READ | UC_HOOK_MEM_WRITE | UC_HOOK_MEM_READ_AFTER;
// The hook types of each callback type (unicorn.h): one uc_hook_add installs one function, so its types lie within one of these.
pub const UC_HOOK_CALLBACK_TYPES: [u32; 6] = [
    UC_HOOK_CODE | UC_HOOK_BLOCK,
    UC_HOOK_INTR,
    UC_HOOK_INSN_INVALID,
    UC_HOOK_MEM_WATCHED,
    UC_HOOK_MEM_READ_UNMAPPED
        | UC_HOOK_MEM_WRITE_UNMAPPED
        | UC_HOOK_MEM_FETCH_UNMAPPED
        | UC_HOOK_MEM_READ_PROT
        | UC_HOOK_MEM_WRITE_PROT
        | UC_HOOK_MEM_FETCH_PROT,
    UC_HOOK_INSN,
];

pub const UC_QUERY_MODE: u32 = 1;
pub const UC_QUERY_PAGE_SIZE: u32 = 2;
pub const UC_QUERY_ARCH: u32 = 3;
pub const UC_QUERY_TIMEOUT: u32 = 4;

pub const UC_CTL_IO_WRITE: u32 = 1;
pub const UC_CTL_IO_READ: u32 = 2;
pub const UC_CTL_UC_MODE: u32 = 0;
pub const UC_CTL_UC_PAGE_SIZE: u32 = 1;
pub const UC_CTL_UC_ARCH: u32 = 2;
pub const UC_CTL_UC_TIMEOUT: u32 = 3;
pub const UC_CTL_UC_USE_EXITS: u32 = 4;
pub const UC_CTL_UC_EXITS_CNT: u32 = 5;
pub const UC_CTL_UC_EXITS: u32 = 6;
pub const UC_CTL_CPU_MODEL: u32 = 7;
pub const UC_CTL_TB_REMOVE_CACHE: u32 = 9;
pub const UC_CTL_TB_FLUSH: u32 = 10;
pub const UC_CTL_TLB_FLUSH: u32 = 11;
pub const UC_CTL_TLB_TYPE: u32 = 12;
pub const UC_CTL_CONTEXT_MODE: u32 = 14;
pub const UC_TLB_CPU: i32 = 0;
pub const UC_CTL_CONTEXT_CPU: i32 = 1;

pub const UC_ARM64_REG_X29: i32 = 1;
pub const UC_ARM64_REG_X30: i32 = 2;
pub const UC_ARM64_REG_NZCV: i32 = 3;
pub const UC_ARM64_REG_SP: i32 = 4;
pub const UC_ARM64_REG_WSP: i32 = 5;
pub const UC_ARM64_REG_WZR: i32 = 6;
pub const UC_ARM64_REG_XZR: i32 = 7;
pub const UC_ARM64_REG_B0: i32 = 8;
pub const UC_ARM64_REG_D0: i32 = 40;
pub const UC_ARM64_REG_H0: i32 = 72;
pub const UC_ARM64_REG_Q0: i32 = 104;
pub const UC_ARM64_REG_S0: i32 = 136;
pub const UC_ARM64_REG_W0: i32 = 168;
pub const UC_ARM64_REG_X0: i32 = 199;
pub const UC_ARM64_REG_V0: i32 = 228;
pub const UC_ARM64_REG_PC: i32 = 260;
pub const UC_ARM64_REG_TPIDR_EL0: i32 = 262;
pub const UC_ARM64_REG_TPIDRRO_EL0: i32 = 263;
pub const UC_ARM64_REG_PSTATE: i32 = 265;
pub const UC_ARM64_REG_CP_REG: i32 = 290;
pub const UC_ARM64_REG_FPCR: i32 = 291;
pub const UC_ARM64_REG_FPSR: i32 = 292;

pub const UC_ARM64_INS_MRS: i32 = 1;
pub const UC_ARM64_INS_MSR: i32 = 2;
pub const UC_ARM64_INS_SYS: i32 = 3;
pub const UC_ARM64_INS_SYSL: i32 = 4;

// The exception numbers UC_HOOK_INTR callbacks see for AArch64.
pub const INTNO_SVC: u32 = 2;
pub const INTNO_DATA_ABORT: u32 = 4;
pub const INTNO_BRK: u32 = 7;

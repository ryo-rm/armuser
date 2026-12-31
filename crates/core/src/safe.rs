#![forbid(unsafe_code)]

// The types of the safe API that carry no unsafe code: errors, flags, events and feature sets. `Engine`, `Cpu` and `FrameTable`,
// which hold the unsafe code the safe API rests on, are in engine.rs.
use crate::api::{strerror, SET_WORDS};
use crate::state::*;
use core::fmt;
use core::ops::{BitAnd, BitOr, Sub};

/// Why a call failed: an `ARMU_ERR_*` code of the C API.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Error(i32);

impl Error {
    pub(crate) fn new(code: i32) -> Error {
        Error(code)
    }
    // `ARMU_OK` is `Ok(())`, every other code an error.
    pub(crate) fn check(code: i32) -> Result<(), Error> {
        if code == ARMU_OK {
            Ok(())
        } else {
            Err(Error(code))
        }
    }
    /// The kind of the failure.
    pub fn kind(&self) -> ErrorKind {
        match self.0 {
            ARMU_ERR_ARG => ErrorKind::Arg,
            ARMU_ERR_SIZE => ErrorKind::Size,
            ARMU_ERR_NOMEM => ErrorKind::NoMem,
            ARMU_ERR_BUSY => ErrorKind::Busy,
            ARMU_ERR_UNIMPL => ErrorKind::Unimplemented,
            ARMU_ERR_UNMAPPED => ErrorKind::Unmapped,
            ARMU_ERR_NO_FRAME => ErrorKind::NoFrame,
            ARMU_ERR_FORMAT => ErrorKind::Format,
            ARMU_ERR_STATE => ErrorKind::State,
            ARMU_ERR_HOST => ErrorKind::Host,
            _ => ErrorKind::Uncategorized,
        }
    }
    /// The `ARMU_ERR_*` value, for a caller that also calls the functions of [`ffi`](crate::ffi).
    pub fn code(&self) -> i32 {
        self.0
    }
}
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error").field("kind", &self.kind()).field("code", &self.0).finish()
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(strerror(self.0))
    }
}
impl core::error::Error for Error {}

/// The kinds of [`Error`], one for each `ARMU_ERR_*` code of the C API.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// `ARMU_ERR_ARG`: an argument is not one the call takes.
    Arg,
    /// `ARMU_ERR_SIZE`: the size of a structure the caller fills is wrong.
    Size,
    /// `ARMU_ERR_NOMEM`: the allocator refused.
    NoMem,
    /// `ARMU_ERR_BUSY`: the cpu runs, or a cpu of the engine does.
    Busy,
    /// `ARMU_ERR_UNIMPL`: the configuration names a feature the core does not report.
    Unimplemented,
    /// `ARMU_ERR_UNMAPPED`: a byte of the address range is not mapped.
    Unmapped,
    /// `ARMU_ERR_NO_FRAME`: a page of the range lies in the frame region and has no frame.
    NoFrame,
    /// `ARMU_ERR_FORMAT`: a file or a snapshot is malformed.
    Format,
    /// `ARMU_ERR_STATE`: valid arguments at a moment the call is not allowed.
    State,
    /// `ARMU_ERR_HOST`: a host function failed where no guest call takes its errno.
    Host,
    /// A code with no variant here, as `std::io::ErrorKind::Uncategorized`.
    #[doc(hidden)]
    Uncategorized,
}

/// The protection of guest memory: a set of read, write and execute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Prot(u32);
impl Prot {
    /// No access.
    pub const NONE: Prot = Prot(0);
    /// `ARMU_PROT_R`: read.
    pub const R: Prot = Prot(ARMU_PROT_R);
    /// `ARMU_PROT_W`: write.
    pub const W: Prot = Prot(ARMU_PROT_W);
    /// `ARMU_PROT_X`: execute.
    pub const X: Prot = Prot(ARMU_PROT_X);
    /// The `ARMU_PROT_*` bits, as the C functions take them.
    pub const fn bits(self) -> u32 {
        self.0
    }
}
impl BitOr for Prot {
    type Output = Prot;
    fn bitor(self, other: Prot) -> Prot {
        Prot(self.0 | other.0)
    }
}

/// The flags of a run ([`Cpu::run`](crate::Cpu::run)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RunFlags(u32);
impl RunFlags {
    /// No flag.
    pub const NONE: RunFlags = RunFlags(0);
    /// `ARMU_RUN_EXACT`: the budget is counted to the instruction.
    pub const EXACT: RunFlags = RunFlags(ARMU_RUN_EXACT);
    /// `ARMU_RUN_BLOCK_EVENTS`: the run ends before each block with a block event.
    pub const BLOCK_EVENTS: RunFlags = RunFlags(ARMU_RUN_BLOCK_EVENTS);
    /// `ARMU_RUN_TRAP_SYSREG`: every system register access is a fault.
    pub const TRAP_SYSREG: RunFlags = RunFlags(ARMU_RUN_TRAP_SYSREG);
    /// `ARMU_RUN_MEM_HOOK`: the memory hook is called before each load and store of the page map.
    pub const MEM_HOOK: RunFlags = RunFlags(ARMU_RUN_MEM_HOOK);
    /// The `ARMU_RUN_*` bits, as the C functions take them.
    pub const fn bits(self) -> u32 {
        self.0
    }
}
impl BitOr for RunFlags {
    type Output = RunFlags;
    fn bitor(self, other: RunFlags) -> RunFlags {
        RunFlags(self.0 | other.0)
    }
}

/// What a run ended with (`armu_event`); `cpu.h` says what each field holds for each kind. A `match` names the fields it uses and ends with `..`:
/// a later version may add fields and kinds.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// `ARMU_EV_YIELD`: the run gave way.
    Yield(YieldReason),
    /// `ARMU_EV_SYSCALL`: an `svc` instruction; the program counter is the instruction after it.
    #[non_exhaustive]
    Syscall {
        /// The immediate of the `svc`.
        imm: u16,
    },
    /// `ARMU_EV_HOSTCALL`: the program counter entered the hostcall region.
    #[non_exhaustive]
    Hostcall {
        /// The address the fetch was from.
        addr: u64,
    },
    /// `ARMU_EV_FAULT`: an instruction could not execute; the program counter is that instruction.
    #[non_exhaustive]
    Fault {
        /// What failed.
        fault: FaultKind,
        /// Whether the memory is mapped and its protection forbids the access (`ARMU_FAULT_PROT`).
        protection: bool,
        /// The address of the access that failed.
        addr: u64,
        /// The size in bytes of the access that failed.
        size: u32,
        /// The instruction word.
        insn: u32,
    },
    /// `ARMU_EV_BREAKPOINT`: the program counter reached a breakpoint address, before the fetch.
    #[non_exhaustive]
    Breakpoint {
        /// The breakpoint address.
        addr: u64,
    },
    /// `ARMU_EV_BLOCK`: a block is about to run (runs with [`RunFlags::BLOCK_EVENTS`] only).
    #[non_exhaustive]
    Block {
        /// The address of the block.
        addr: u64,
        /// The size of the block in bytes.
        size: u32,
    },
    /// `ARMU_EV_NO_FRAME`: the instruction needs a page of the frame region that has no frame.
    #[non_exhaustive]
    NoFrame {
        /// The access that needed the page: a fetch, a read or a write.
        access: FaultKind,
        /// The address of the access.
        addr: u64,
        /// The size in bytes of the access.
        size: u32,
        /// The instruction word.
        insn: u32,
    },
}

/// Why a run gave way (`ARMU_YIELD_*`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum YieldReason {
    /// `ARMU_YIELD_BUDGET`: the budget of the run is used up.
    Budget,
    /// `ARMU_YIELD_STOP_REQUEST`: a stop was requested.
    StopRequest,
}

/// What a fault is (`ARMU_FAULT_*` without the protection bit).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaultKind {
    /// The instruction could not be fetched.
    Fetch,
    /// A load from memory that is not mapped, or not readable.
    Read,
    /// A store to memory that is not mapped, or not writable.
    Write,
    /// An instruction the engine does not execute.
    Undefined,
    /// A system register the core does not have, or any with [`RunFlags::TRAP_SYSREG`].
    Sysreg,
    /// A `brk` instruction.
    Brk,
    /// An exclusive or atomic access that is not aligned.
    Align,
}

fn fault_kind(code: u32) -> Option<FaultKind> {
    Some(match code {
        ARMU_FAULT_FETCH => FaultKind::Fetch,
        ARMU_FAULT_READ => FaultKind::Read,
        ARMU_FAULT_WRITE => FaultKind::Write,
        ARMU_FAULT_UNDEFINED => FaultKind::Undefined,
        ARMU_FAULT_SYSREG => FaultKind::Sysreg,
        ARMU_FAULT_BRK => FaultKind::Brk,
        ARMU_FAULT_ALIGN => FaultKind::Align,
        _ => return None,
    })
}

// The safe form of what a run returned. A kind or a code with no variant is `ARMU_ERR_UNIMPL`: a later version of the C API may add them.
pub(crate) fn event(raw: &RawEvent) -> Result<Event, Error> {
    let unknown = || Error::new(ARMU_ERR_UNIMPL);
    Ok(match raw.kind {
        ARMU_EV_YIELD => Event::Yield(match raw.code {
            ARMU_YIELD_BUDGET => YieldReason::Budget,
            ARMU_YIELD_STOP_REQUEST => YieldReason::StopRequest,
            _ => return Err(unknown()),
        }),
        ARMU_EV_SYSCALL => Event::Syscall { imm: crate::bits::low16(u64::from(raw.code)) },
        ARMU_EV_HOSTCALL => Event::Hostcall { addr: raw.addr },
        ARMU_EV_FAULT => Event::Fault {
            fault: fault_kind(raw.code & ARMU_FAULT_KIND_MASK).ok_or_else(unknown)?,
            protection: raw.code & ARMU_FAULT_PROT != 0,
            addr: raw.addr,
            size: raw.size,
            insn: raw.insn,
        },
        ARMU_EV_BREAKPOINT => Event::Breakpoint { addr: raw.addr },
        ARMU_EV_BLOCK => Event::Block { addr: raw.addr, size: raw.size },
        ARMU_EV_NO_FRAME => Event::NoFrame { access: fault_kind(raw.code).ok_or_else(unknown)?, addr: raw.addr, size: raw.size, insn: raw.insn },
        _ => return Err(unknown()),
    })
}

/// A set of architecture features: the words of the C API (`armu_feature_words` of them, bit `armu_feature_bit(k)` for feature `k`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Features([u64; SET_WORDS]);

impl Features {
    /// The set of these words. Missing words are 0; a non-zero word past the ones the core has is `ARMU_ERR_UNIMPL`, as `armu_engine_new` answers it.
    pub fn from_words(words: &[u64]) -> Result<Features, Error> {
        let mut set = [0u64; SET_WORDS];
        for (i, &word) in words.iter().enumerate() {
            match set.get_mut(i) {
                Some(slot) => *slot = word,
                None if word != 0 => return Err(Error::new(ARMU_ERR_UNIMPL)),
                None => {}
            }
        }
        Ok(Features(set))
    }
    /// The words of the set.
    pub fn words(&self) -> &[u64] {
        &self.0
    }
    /// Whether every feature of `other` is in this set.
    pub fn contains(&self, other: Features) -> bool {
        self.0.iter().zip(other.0).all(|(&mine, theirs)| theirs & !mine == 0)
    }
    /// Whether the set has no feature.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }
    // The set of the first word, as the core's own lists hold it.
    pub(crate) fn of(word0: u64) -> Features {
        let mut set = [0u64; SET_WORDS];
        if let Some(first) = set.first_mut() {
            *first = word0;
        }
        Features(set)
    }
}
impl BitOr for Features {
    type Output = Features;
    /// The union.
    fn bitor(mut self, other: Features) -> Features {
        for (word, rhs) in self.0.iter_mut().zip(other.0) {
            *word |= rhs;
        }
        self
    }
}
impl BitAnd for Features {
    type Output = Features;
    /// The intersection.
    fn bitand(mut self, other: Features) -> Features {
        for (word, rhs) in self.0.iter_mut().zip(other.0) {
            *word &= rhs;
        }
        self
    }
}
impl Sub for Features {
    type Output = Features;
    /// The features of this set that are not in `other`.
    fn sub(mut self, other: Features) -> Features {
        for (word, rhs) in self.0.iter_mut().zip(other.0) {
            *word &= !rhs;
        }
        self
    }
}

/// The `AT_HWCAP` and `AT_HWCAP2` bits of Linux arm64 for the features of an engine (`armu_engine_hwcaps`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hwcaps {
    /// `AT_HWCAP`.
    pub hwcap: u64,
    /// `AT_HWCAP2`.
    pub hwcap2: u64,
}

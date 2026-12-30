//! AArch32 user state and interpreter.
#![forbid(unsafe_code)]

mod alu;
#[cfg(test)]
mod alu_tests;
pub(crate) mod classes;
pub(crate) mod control;
mod crc;
mod dsp;
pub(crate) mod dual;
#[cfg(test)]
mod encoding;
pub(crate) mod media;
mod neon;
mod operands;
mod profile;
mod sync;
mod system;
#[cfg(test)]
mod tests;
mod thumb;
mod transfer;
pub(crate) mod vfp;

pub use crate::engine::GuestCpu;
use crate::engine::{Chunk, Page, Record};
#[cfg(feature = "aot")]
use crate::run::arch::Entered;
use crate::run::{
    arch::{Arch, Exec, Fetch, Isa},
    run_loop, Exit,
};
use crate::state::Flow as Outcome;
#[cfg(test)]
use crate::Prot;
use crate::{state::*, vmem::Mem};
pub type Engine = crate::engine::ArmEngine<'static>;
pub(crate) use classes::Instruction;
use classes::{decode, Flow, Insn32, Op};

// The single-CPU replay takes a sample after each observed run. Count
// actual helper calls, including dynamic slow paths and unretired faults.
#[cfg(all(armuser_a32_replay, feature = "aot"))]
pub mod replay;

#[cfg(feature = "aot")]
mod compiled;
mod execution;
mod registers;
#[cfg(feature = "jit")]
pub use compiled::*;
#[cfg(feature = "aot")]
pub(crate) use compiled::{APSR_OFFSET, IT_OFFSET, THUMB_OFFSET};
pub(crate) use execution::{decode_bytes, run};
pub use registers::*;

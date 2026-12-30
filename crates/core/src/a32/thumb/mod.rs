#![forbid(unsafe_code)]

#[cfg(test)]
pub(super) mod exhaustive;
#[cfg(test)]
mod reference16;
#[cfg(test)]
mod reference32;
#[cfg(test)]
mod simd_it;
#[cfg(test)]
use exhaustive::Family;
mod narrow;
mod special;
mod wide;
mod wide_data;
mod wide_transfer;

use super::{
    alu::{Count, Data, Flags, Operand, Operation},
    classes::{Destination, Instruction, Op, Word},
    control::Control,
    profile::PROFILE,
    transfer::{Direction, Multiple, Transfer},
    Stop,
};
pub(super) use special::Special;

mod decode;
pub(super) use decode::*;

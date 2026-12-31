//! ARM and Thumb share typed operands with the interpreter. Keep the mode
//! with each entry, including branches which switch instruction sets.
#![forbid(unsafe_code)]

// A single page dispatcher for ARM and Thumb. Entry with live ITSTATE
// stays in the interpreter. Only the private IT path suppresses OutsideIt flags.
mod bits;
mod data;
mod flow;
mod it;
mod mem;
mod vector;

use super::container::{insert, load, offset, patch_size, prefix, requested, WordSet, MODULE_BYTES};
use super::emit::{A, B, CTX, E, F, HA, INTERP, K, LEAVE, R, READ, ST, START, WIDE, WRITE};
use super::stats::{COMPILED, REFUSED};
use super::JitCtx;
use super::{Loading, Worker};
use crate::a32::{self, Count, Data, Destination, Direction, Flags, Operand, Transfer, APSR_OFFSET};
use crate::engine::{Block, PageHead};
use crate::state::PAGE_WORDS;
use crate::vmem::Mem;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::Ordering::Relaxed;

mod dispatch;
pub(super) use dispatch::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Arm,
    Thumb,
}
impl From<bool> for Mode {
    fn from(thumb: bool) -> Self {
        if thumb {
            Self::Thumb
        } else {
            Self::Arm
        }
    }
}
impl Mode {
    fn thumb(self) -> bool {
        self == Self::Thumb
    }
    fn bias(self) -> u32 {
        if self.thumb() {
            4
        } else {
            8
        }
    }
    fn len(self, bits: u32) -> usize {
        if self.thumb() && crate::bits::low16(u64::from(bits)) < 0xe800 {
            2
        } else {
            4
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Load,
    Store,
}
impl Access {
    fn store(self) -> bool {
        self == Self::Store
    }
}
impl From<bool> for Access {
    fn from(store: bool) -> Self {
        if store {
            Self::Store
        } else {
            Self::Load
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CarryOut {
    Ignore,
    Set,
}
use super::emit::FlagSource;

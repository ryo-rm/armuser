#![forbid(unsafe_code)]

// Scalar VFP uses the same coprocessor encoding fields in both instruction sets.
mod data;
#[cfg(test)]
pub(super) mod oracle;
#[cfg(test)]
mod reference;
mod transfer;

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use data::Data;
pub(crate) use transfer::Transfer;

mod scalar;
pub(crate) use scalar::*;

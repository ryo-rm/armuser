//! Only access may turn a guest address into a host memory operation.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

mod sealed {
    pub trait Sealed {}
}

mod access;
pub use access::*;

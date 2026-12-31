#[cfg(feature = "aarch32")]
mod a32;
mod guards;
mod memory;
mod pipe;
mod range;
mod shared;

pub(crate) use memory::*;
pub(crate) use range::{ByteRange, GuestAddr};
pub(crate) const PAGE_BYTES: usize = 4096;

#[derive(Clone, Copy, Eq, PartialEq)]
enum WriteMode {
    Full,
    Sparse,
}

#![no_std]
#![forbid(unsafe_code)]
#![deny(
    clippy::as_conversions,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    clippy::wildcard_enum_match_arm
)]

extern crate alloc;

// Share only the integer operations. Neither crate depends on the other.
#[path = "../../core/src/integer.rs"]
mod integer;

pub mod a32;
pub mod addr;
pub mod args;
pub mod core_note;
pub mod descriptors;
pub mod errno;
pub mod events;
pub mod flags;
pub mod flock;
pub mod io;
pub mod ipc;
pub mod itimer;
pub mod mm;
pub mod open;
pub mod path;
pub mod poll;
pub mod processes;
pub mod queues;
pub mod signals;
pub mod sockets;
pub mod terminal;
pub mod timers;

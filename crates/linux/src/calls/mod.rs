#![forbid(unsafe_code)]

// Each group supplies ROWS. The table checks that each pinned call has exactly one row.
mod async_events;
mod datagrams_run_state;
pub(crate) mod datagrams_state;
mod files;
mod files_io;
pub(crate) mod handles_state;
pub(crate) mod hooks;
mod identity;
pub(crate) mod identity_state;
pub(crate) mod inbound_state;
pub(crate) mod ipc;
mod memory;
mod nanosleep;
pub(crate) mod netlink_state;
mod open_access;
mod openat;
pub(crate) mod options_state;
pub(crate) mod packets_state;
pub(crate) mod passing_state;
mod processes;
pub(crate) mod queues_state;
mod rows;
pub(crate) mod sigevents_state;
mod signals;
mod sockets;
pub(crate) mod sockets_state;
pub(crate) mod terminals_state;
pub(crate) mod timers_state;

pub(crate) use rows::ALL;

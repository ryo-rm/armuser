// The files and directories of /proc, /sys and /dev that the layer answers itself, from the state it has: a host has no kernel to ask, and what its own
// /proc says would be the host's. A number shown is true of the run or a documented constant, and a file the layer has no state for is not there.
// The formats are those of proc(5) and of the recordings in tests/e2e/linux/expected/.
mod file;
mod process;
mod system;
mod tree;

pub(crate) use file::{Opened, ProcFile};
pub(crate) use tree::*;

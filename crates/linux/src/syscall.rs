#![forbid(unsafe_code)]

use crate::fetch::Named;
use crate::guest::CStrError;
use crate::host::*;
use crate::lock::{self, Key};
use crate::place::{Place, State};
use crate::shared_file::mapped_through;
use crate::table::{self, Arg, Call, Class, Run};
use crate::thread::Wait;
use crate::ARMU_STOP_UNIMPLEMENTED;
use crate::{After, Fd, File, Pipe, Proc, Special, PAGE};
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use calls::identity_state::{
    self, as_real, capable, caps, creds, Caps, CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH, CAP_FOWNER, CAP_SETPCAP, SECBIT_KEEP_CAPS,
};
use calls::terminals_state::TerminalChange;
use core::cell::{Cell, RefCell};

// A call that concerns other processes: ArmuLinux::kernel answers it (proc.rs).
macro_rules! kernel {
    ($name:literal) => {
        |p, _| {
            p.after = After::Kernel($name);
            Ok(0)
        }
    };
}

#[path = "calls/mod.rs"]
pub(crate) mod calls;

mod abi;
mod access;
mod control;
mod copy;
mod cwd;
mod descriptor;
mod directory;
mod dispatch;
mod links;
mod metadata;
mod mutation;
mod open;
mod path;
mod poll;
mod privilege;
mod resize;
mod stat;
mod system;
mod time;
mod timestamps;
mod transfer;
mod vector;
mod walk;

pub(crate) use abi::*;
pub(crate) use directory::{host_dirent, record};
pub(crate) use dispatch::*;
pub(crate) use path::*;

#[cfg(test)]
mod held;
#[cfg(test)]
mod order;

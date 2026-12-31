//! The Linux user-mode layer of armuser: it runs an AArch64 or ARM EABI5 Linux program, and the processes and threads it makes, on `armuser-core` engines.
//! System calls, signals, the guest's memory and descriptors are inside the layer; files, time, random numbers and the network come from a table of
//! functions that the embedder supplies ([`host::ArmuHost`]). A system call the layer does not implement stops the run by name.
//!
//! The interface is the C API of `include/armuser/linux.h`, `paging.h`, `diagnostics.h` and `host.h`, and the headers hold the contract; they are in `include/armuser/` of the armuser repository, not in this package. This crate has no safe
//! Rust API: what it names in Rust are those C declarations under their C names (`armu_linux_config` is [`ArmuLinuxConfig`]), for a Rust caller
//! that is ready to write `unsafe` as a C caller would, such as the WebAssembly entry of this repository. Fill a host table and an
//! [`ArmuLinuxConfig`], make a run with [`armu_linux_new`], give it a program with [`armu_linux_exec`], and call [`armu_linux_step`] until the outcome is
//! [`ARMU_LINUX_EXIT`], [`ARMU_LINUX_SIGNAL`] or [`ARMU_LINUX_STOP`].
//!
//! ```
//! use armuser_linux::{armu_linux_new, ArmuLinuxConfig};
//!
//! // A configuration without a host table is refused by code; nothing is made.
//! let config = ArmuLinuxConfig::default();
//! let mut run = std::ptr::null_mut();
//! let code = unsafe { armu_linux_new(&config, &mut run) };
//! assert!(code < 0 && run.is_null());
//! ```
//!
//! A program that depends on this crate sets `[profile.release.package.armuser-linux] overflow-checks = true` (and the same for `armuser-linux-logic` and `armuser-elf`):
//! Cargo ignores a dependency's profile, and without it guest-controlled arithmetic wraps instead of stopping.
// A guest must not be able to panic the module: every guest-controlled value is validated and becomes an errno or a named stop, range arithmetic is
// checked, and guest memory is reached only through guest::GuestMem. Unsafe code is confined to the C entry points and the accessor types of guest.rs
// and host.rs.
// core::arch::wasm64 (memory.grow for the blocks of guest.rs) is unstable; the wasm64 build already needs the nightly and -Zbuild-std.
#![cfg_attr(target_arch = "wasm64", feature(simd_wasm64))]
#![deny(unsafe_code)]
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
    clippy::wildcard_enum_match_arm,
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc
)]

extern crate alloc;

mod answer;
use workers::board;
mod core_note;
mod device;
pub use device::{armu_linux_device_mappings, armu_linux_ioctl_read, armu_linux_ioctl_write, ArmuDeviceMapping};
mod dump;
mod event;
mod events;
mod fetch;
mod guest;
pub mod host;
mod inbound;
mod lock;
mod mm;
mod outside_signal;
mod pipe_read;
mod place;
mod proc;
mod procfs;
mod profile;
mod program;
mod report;
mod run;
pub use run::*;
mod resume;
#[cfg(armuser_sched_trace)]
mod sched_log;
#[cfg(armuser_sched_trace)]
mod share_log;
mod shared;
mod shared_file;
mod source;
mod syscall;
mod table;
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../tests/support/task_ids.rs"]
mod task_ids;
mod thread;
mod touch;
#[cfg(armuser_sched_trace)]
mod trace;
mod workers;
pub use inbound::*;
pub use outside_signal::*;
mod hostcall;
pub use dump::armu_linux_core_write;
pub use fetch::{
    armu_linux_fetch_path, armu_linux_fetch_requests, ArmuFetchRequest, ARMU_FETCH_FILE, ARMU_FETCH_PAGES, ARMU_FETCH_REQUESTS_MAX,
    ARMU_HOST_FETCH_FIRST, ARMU_LINUX_FETCH,
};
pub use hostcall::*;
pub use profile::{armu_linux_profile_clear, armu_linux_profile_write};
pub use report::{
    armu_linux_memory_mapping_name, armu_linux_memory_mappings, armu_linux_memory_process, armu_linux_memory_run, ArmuMemoryMapping,
    ArmuMemoryProcess, ArmuMemoryRun,
};
pub use resume::armu_linux_exec_core;
pub use source::{
    armu_linux_block_read, armu_linux_page_source_totals, armu_linux_set_page_source, armu_linux_set_resident_limit, armu_linux_set_swap_out,
    ArmuPageSourceFn, ArmuPageSourceTotals, ArmuSwapOutFn, ARMU_PAGE_SOURCE_COUNT_MAX,
};
pub use table::coverage;
pub use touch::{armu_linux_first_touch_chain, armu_linux_first_touch_totals, ArmuFirstTouchChain, ArmuFirstTouchTotals};
#[rustfmt::skip]
mod generated {
    pub mod syscalls;
}

use alloc::collections::VecDeque;
use alloc::rc::Rc;
use armuser_core::ffi::{
    RawCpu, RawEngine, ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_HOST, ARMU_ERR_NOMEM, ARMU_ERR_SIZE, ARMU_ERR_STATE, ARMU_ERR_UNIMPL,
    ARMU_ERR_UNMAPPED, ARMU_OK,
};
use armuser_core::CpuState;
use armuser_elf::{ArmuElfImage, ElfSource};
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::ffi::{c_char, CStr};
use guest::{Core, GuestMem, Machine};
use host::{
    ArmuHost, ArmuHostStat, Host, HostState, Shared, ARMU_ERRNO_EAGAIN, ARMU_ERRNO_EIO, ARMU_HOST_CLOCK_MONOTONIC, ARMU_HOST_O_APPEND,
    ARMU_HOST_O_CREAT, ARMU_HOST_O_EXCL, ARMU_HOST_O_TRUNC, ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET,
};
pub use program::ArmuProgramReadFn;
use syscall::calls::{handles_state, identity_state, queues_state, sigevents_state, sockets_state, terminals_state, timers_state};
use syscall::O_PATH;
use thread::{Thread, Wait};

// Compiled code (include/armuser/jit.h) in a build with the feature aot or jit. Declared last and hooked in on existing lines, so that the panic
// locations of a build without the features stay where they were.
mod jit;

#[cfg(feature = "aarch32")]
mod a32;

// Keep ABI-specific expressions out of the default build, including their types.
#[cfg(feature = "aarch32")]
macro_rules! arm_only {
    ($enabled:expr, $default:expr) => {
        $enabled
    };
}
#[cfg(not(feature = "aarch32"))]
macro_rules! arm_only {
    ($enabled:expr, $default:expr) => {
        $default
    };
}
pub(crate) use arm_only;

macro_rules! abi {
    ($p:expr, $arm:expr, $native:expr) => {
        crate::arm_only!(if $p.mem.is_arm() { $arm } else { $native }, $native)
    };
}
pub(crate) use abi;

#[cfg(feature = "aarch32")]
mod entry;
macro_rules! wire {
    ($p:expr, $layout:ident, $arm:expr, $native:expr) => {
        crate::arm_only!(if $p.layout() == Some(crate::a32::calls::Layout::$layout) { $arm } else { $native }, $native)
    };
}
pub(crate) use wire;

#[cfg(feature = "aarch32")]
macro_rules! initial {
    ($k:expr,$file:expr,$interp:expr,$argv:expr,$envp:expr,$execfn:expr) => {
        $k.load_initial($file, $interp, $argv, $envp, $execfn)
    };
}
#[cfg(feature = "aarch32")]
use initial;

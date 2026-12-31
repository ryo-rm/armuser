//! Immutable layouts describe guest memory. A change that removes access
//! waits for each running CPU to reload the layout before the caller can
//! release the old storage. Host bytes are accessed through checked spans.
#![forbid(unsafe_code)]

use crate::api::MemHook;
pub use crate::api::{
    armu_code_invalidate, armu_mem_host_ptr, armu_mem_map, armu_mem_map_direct, armu_mem_map_frames, armu_mem_protect, armu_mem_read,
    armu_mem_region_set_exec, armu_mem_set_hook, armu_mem_unmap, armu_mem_write,
};
use crate::bits::{index, low32};
use crate::decode::{decode_for, Insn, Op, EMPTY};
use crate::engine::{Change, HostAlloc, Layout, MuGuard, NewLayout, Owner, Page, PageRef, Pages, RawEngine, Table};
use crate::state::*;
use crate::vmem::{Atom, Frames, Mem, Span, Vol};
use core::sync::atomic::fence;
use core::sync::atomic::Ordering::*;
#[cfg(feature = "aarch32")]
#[path = "memory/a32.rs"]
mod a32;

mod access;
mod code;
mod layout;
mod mapping;
mod region;
pub use access::*;
pub use code::*;
pub use layout::*;
pub use mapping::*;
pub use region::*;
mod vector;
pub(crate) use vector::{Quad, Vector};

pub mod futex;
pub mod identity;
mod ids;
pub mod schedule;
mod spawn;
pub mod wait;

pub use ids::*;
pub use spawn::*;

use crate::flags::flags;
flags! { ExecFlags: u32 { EMPTY_PATH = 0x1000, SYMLINK_NOFOLLOW = 0x100 } }

use crate::args::{int, uint, Args};
use crate::errno::Errno;

pub struct SetGroup {
    pub target: i64,
    pub group: i64,
}

impl SetGroup {
    #[inline]
    pub fn parse([pid, pgid, ..]: Args, me: i64) -> Result<Self, Errno> {
        let (pid, pgid) = (i64::from(int(pid)), i64::from(int(pgid)));
        let target = if pid == 0 { me } else { pid };
        let group = if pgid == 0 { target } else { pgid };
        if group < 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { target, group })
    }
}

#[inline]
pub fn exit_status(raw: u64) -> i32 {
    (int(raw) & 0xff) << 8
}

pub fn unshare([raw, ..]: Args, threads: usize) -> Result<(), Errno> {
    const MEMORY: u32 = 0x100 | 0x800 | 0x10000;
    const FILES: u32 = 0x200 | 0x400 | 0x40000;
    const NAMESPACES: u32 = 0x7e02_0080;
    let flags = uint(raw);
    if flags & !(MEMORY | FILES | NAMESPACES) != 0 || threads > 1 && flags & MEMORY != 0 {
        return Err(Errno::EINVAL);
    }
    if flags & NAMESPACES != 0 || threads > 1 && flags & FILES != 0 {
        return Err(Errno::EPERM);
    }
    Ok(())
}

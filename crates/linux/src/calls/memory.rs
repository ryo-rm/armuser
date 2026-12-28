// Guest memory: the break, mappings, protection, advice, locking and memory policy.
// The rows of the call table (table.rs) that belong to this group, one each.
use crate::host::{ARMU_ERRNO_EINVAL, ARMU_ERRNO_ENOMEM};
use crate::syscall::*;
use crate::{Proc, PAGE};

const MS_ASYNC: u64 = 1;
const MS_INVALIDATE: u64 = 2;
const MS_SYNC: u64 = 4;
const MCL_CURRENT: u64 = 1;
const MCL_FUTURE: u64 = 2;
const MCL_ONFAULT: u64 = 4;
const MLOCK_ONFAULT: u64 = 1;

impl Proc {
    // The pages that mlock and munlock name: the range grows to whole pages, and a length that grows past 2^64 is no length (the call is done). The
    // arithmetic wraps as the kernel's does: this is what the recording shows. A range that ends past the last address is EINVAL, a hole is ENOMEM.
    fn lock_range(&self, addr: u64, len: u64, lock: bool) -> i64 {
        let start = addr & !(PAGE - 1);
        let grown = len.wrapping_add(addr & (PAGE - 1)).wrapping_add(PAGE - 1) & !(PAGE - 1);
        if grown == 0 {
            return 0;
        }
        // A process without privilege locks at most RLIMIT_MEMLOCK bytes, and a kernel asks that before it looks at the range. One call for more
        // than the limit is refused whatever the process has locked; the layer keeps no count of what earlier calls locked, so calls that only pass
        // the limit together are not refused here.
        if lock
            && !identity_state::capable(self, identity_state::CAP_IPC_LOCK)
            && grown > identity_state::limit(self, identity_state::RLIMIT_MEMLOCK).0
        {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let Some(end) = start.checked_add(grown) else { return -(ARMU_ERRNO_EINVAL as i64) };
        if self.mapped(start, end) {
            0
        } else {
            -(ARMU_ERRNO_ENOMEM as i64)
        }
    }

    // Locking keeps pages in memory, and all guest memory stays in memory, so a lock changes no answer a program can read but one, which the layer
    // does not give since it keeps no lock: msync MS_INVALIDATE of a locked page is EBUSY in a kernel and 0 here. RLIMIT_MEMLOCK is 8 MiB, as
    // prlimit64 reports it: a privileged process (effective user id 0) is not held to it, and for the others see lock_range.
    pub(crate) fn sys_mlock(&mut self, addr: u64, len: u64) -> i64 {
        self.lock_range(addr, len, true)
    }

    pub(crate) fn sys_mlock2(&mut self, addr: u64, len: u64, flags: u64) -> i64 {
        // The flags are an int.
        let flags = flags & 0xffff_ffff;
        if flags & !MLOCK_ONFAULT != 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        self.lock_range(addr, len, true)
    }

    pub(crate) fn sys_mlockall(&mut self, flags: u64) -> i64 {
        let flags = flags & 0xffff_ffff;
        if flags & !(MCL_CURRENT | MCL_FUTURE | MCL_ONFAULT) != 0 || flags & (MCL_CURRENT | MCL_FUTURE) == 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        0
    }

    pub(crate) fn sys_msync(&mut self, addr: u64, len: u64, flags: u64) -> i64 {
        // The flags are an int. The kernel checks them, then the address, then the range.
        let flags = flags & 0xffff_ffff;
        if flags & !(MS_ASYNC | MS_INVALIDATE | MS_SYNC) != 0 || (flags & MS_ASYNC != 0 && flags & MS_SYNC != 0) || !addr.is_multiple_of(PAGE) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        let grown = len.wrapping_add(PAGE - 1) & !(PAGE - 1);
        if grown == 0 {
            return 0;
        }
        match addr.checked_add(grown) {
            Some(end) if self.mapped(addr, end) => self.settle_range(addr, end),
            _ => -(ARMU_ERRNO_ENOMEM as i64),
        }
    }
}

pub(crate) const ROWS: &[Call] = &[
    call("madvise", "", &[], &["MADV_DONTNEED of a mapping of a file, of the program or of its interpreter"], |p, a| p.sys_madvise(a[0], a[1], a[2])),
    call("mincore", "", &[], &[], |p, a| p.mincore(a[0], a[1], a[2])),
    call("brk", "", &[], &[], |p, a| p.sys_brk(a[0])),
    call("munmap", "", &[], &["outside the mmap areas"], |p, a| p.sys_munmap(a[0], a[1])),
    call(
        "mremap",
        "",
        // MREMAP_DONTUNMAP, and a flag that does not exist, is EINVAL.
        &[bits("flags", 16, &[("MREMAP_MAYMOVE", 1), ("MREMAP_FIXED", 2)], &[])],
        &[
            "with an old size of 0",
            "of a shared mapping of a file that moves",
            "that grows a mapping of a file",
            "to a fixed address across the direct region and the lazy areas",
        ],
        |p, a| p.sys_mremap(a[0], a[1], a[2], a[3], a[4]),
    ),
    call(
        "mmap",
        "seek read",
        // Ignored, as a kernel ignores what it does not know: the protection bits it does not define, and MAP_POPULATE, MAP_LOCKED and MAP_NONBLOCK,
        // since every page is at hand.
        &[],
        &[
            "over the image or the stack",
            "a shared mapping of a file that can be written",
            "a shared mapping at a fixed address inside the direct region",
            "a private mapping of a device of the host",
            "at a fixed address outside the direct region and the lazy areas",
        ],
        |p, a| p.sys_mmap(a[0], a[1], a[2], a[3], a[4], a[5]),
    ),
    call(
        "mprotect",
        "",
        // PROT_GROWSDOWN reaches the start of a mapping that grows down. Any other bit (PROT_BTI, PROT_MTE, PROT_GROWSUP) is EINVAL.
        &[],
        &["PROT_WRITE over a shared mapping of a file", "PROT_WRITE over a device mapping that the host granted read-only"],
        |p, a| p.sys_mprotect(a[0], a[1], a[2]),
    ),
    // Calls added to Linux after the baseline (BASELINE in table.rs). A kernel of the baseline answers ENOSYS, and so does the layer.
    absent("memfd_secret", 5, 14),
    absent("set_mempolicy_home_node", 5, 17),
    absent("cachestat", 6, 5),
    absent("map_shadow_stack", 6, 6),
    absent("mseal", 6, 10),
    call("msync", "", &[], &[], |p, a| p.sys_msync(a[0], a[1], a[2])),
    call("mlock", "", &[], &[], |p, a| p.sys_mlock(a[0], a[1])),
    call("munlock", "", &[], &[], |p, a| p.lock_range(a[0], a[1], false)),
    call("mlock2", "", &[], &[], |p, a| p.sys_mlock2(a[0], a[1], a[2])),
    call("mlockall", "", &[], &[], |p, a| p.sys_mlockall(a[0])),
    call("munlockall", "", &[], &[], |_, _| 0),
    // Administration and privilege: out of scope, each answers the errno given.
    out_of_scope("remap_file_pages", ARMU_ERRNO_EINVAL),
    out_of_scope("mbind", ARMU_ERRNO_ENOSYS),
    out_of_scope("get_mempolicy", ARMU_ERRNO_ENOSYS),
    out_of_scope("set_mempolicy", ARMU_ERRNO_ENOSYS),
    out_of_scope("migrate_pages", ARMU_ERRNO_ENOSYS),
    out_of_scope("move_pages", ARMU_ERRNO_ENOSYS),
    out_of_scope("process_vm_readv", ARMU_ERRNO_EPERM),
    out_of_scope("process_vm_writev", ARMU_ERRNO_EPERM),
    out_of_scope("userfaultfd", ARMU_ERRNO_EPERM),
    // No processor key exists: -1, which is no key, is mprotect.
    call("pkey_mprotect", "", &[], &[], |p, a| if a[3] as i32 == -1 { p.sys_mprotect(a[0], a[1], a[2]) } else { err(ARMU_ERRNO_EINVAL) }),
    out_of_scope("pkey_alloc", ARMU_ERRNO_ENOSPC),
    out_of_scope("pkey_free", ARMU_ERRNO_EINVAL),
    out_of_scope("process_madvise", ARMU_ERRNO_ENOSYS),
];

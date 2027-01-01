#![forbid(unsafe_code)]

use crate::answer::Answer;
use crate::syscall::*;
use crate::{Proc, PAGE};
use armuser_linux_logic::addr::untagged;
use armuser_linux_logic::args::{int, uint, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Buffer;
use armuser_linux_logic::mm::lock::{lock_all, sync_range, Lock, Operation};
use armuser_linux_logic::mm::remap::MREMAP_FIXED;

fn untagged_first([addr, len, flags, a, b, c]: Args) -> Args {
    [untagged(addr), len, flags, a, b, c]
}

impl Proc {
    // Memory stays resident, but locks are not tracked across calls. MS_INVALIDATE
    // therefore cannot report EBUSY for a page locked by an earlier call.
    fn lock_range(&self, args: Args, op: Operation) -> Answer {
        let Some(lock) = Lock::parse(untagged_first(args), op)? else { return Ok(0) };
        if op != Operation::Unlock
            && !identity_state::capable(self, identity_state::CAP_IPC_LOCK)
            && lock.bytes > identity_state::limit(self, identity_state::RLIMIT_MEMLOCK).0
        {
            return Err(Errno::ENOMEM.into());
        }
        let (lo, hi) = lock.range()?.bounds();
        self.mapped(lo, hi).then_some(0).ok_or(Errno::ENOMEM.into())
    }

    fn msync(&mut self, args: Args) -> Answer {
        let Some(range) = sync_range(untagged_first(args))? else { return Ok(0) };
        let (lo, hi) = range.bounds();
        if !self.mapped(lo, hi) {
            return Err(Errno::ENOMEM.into());
        }
        for (object, first, last) in self.mem.files_in(lo, hi) {
            self.flush_pages(&object, first, last)?;
        }
        Ok(0)
    }

    // An empty local vector completes before the remote vector or the target is checked.
    fn process_vm(&mut self, [pid, local, nlocal, remote, nremote, flags]: Args) -> Answer {
        if flags != 0 {
            return Err(Errno::EINVAL.into());
        }
        for (base, count) in [(local, u64::from(uint(nlocal))), (remote, nremote)] {
            let parts = self.read_iovec(base, count)?;
            if parts.iter().all(|part| part.1 == 0) {
                return Ok(0);
            }
        }
        if self.task(i64::from(int(pid))).is_none() {
            Err(Errno::ESRCH.into())
        } else {
            Err(Errno::EPERM.into())
        }
    }
}

pub(crate) const ROWS: &[Call] = &[
    typed(
        "madvise",
        "open fstat seek read close",
        &[],
        &["MADV_DONTNEED of a mapping of a file, of the program or of its interpreter"],
        &[],
        Proc::madvise,
    ),
    typed("mincore", "", &[], &[], &[Named::By(|p, &[_, len, vec, ..]| p.mem.name(vec, len.div_ceil(PAGE)))], |p, [addr, len, vec, ..]| {
        p.mincore(Buffer { addr: untagged(addr), len }, vec)
    }),
    typed("brk", "", &[], &[], &[Named::By(Proc::name_brk)], Proc::brk),
    typed("munmap", "", &[], &["outside the mmap areas", "over the heap or stack"], &[], Proc::munmap),
    typed(
        "mremap",
        "open fstat seek read close",
        &[bits("flags", 16, &[("MREMAP_MAYMOVE", 1), ("MREMAP_FIXED", 2), ("MREMAP_DONTUNMAP", 4)], &[])],
        &[
            "with an old size of 0",
            "of a shared mapping of a file that moves",
            "that grows a mapping of a file",
            "of a shared copy",
            "over the heap or stack",
            "to an address outside the direct region and the lazy areas",
            "that moves a mapping of a device",
        ],
        &[
            Named::By(|p, &[addr, len, _, flags, ..]| {
                let addr = untagged(addr);
                if flags & MREMAP_FIXED == 0 && addr < p.mem.lazy_lo() || p.filed.overlaps(addr, addr.saturating_add(len)) {
                    p.mem.name(addr, len)
                }
            }),
            Named::By(Proc::name_mremap),
        ],
        Proc::mremap,
    ),
    typed(
        "mmap",
        "seek read",
        // Ignored, as a kernel ignores what it does not know: the protection bits it does not define, and MAP_POPULATE, MAP_LOCKED and MAP_NONBLOCK,
        // since every page is at hand.
        &[],
        &[
            "a shared mapping of a file that can be written",
            "over the heap or stack",
            "a private mapping of a device of the host",
            "at a fixed address outside the direct region and the lazy areas",
        ],
        &[Named::By(Proc::name_mmap)],
        Proc::mmap,
    ),
    typed(
        "mprotect",
        "",
        // PROT_GROWSDOWN reaches the start of a mapping that grows down. Any other bit (PROT_BTI, PROT_MTE, PROT_GROWSUP) is EINVAL.
        &[],
        &["PROT_WRITE over a shared mapping of a file", "PROT_WRITE over a device mapping that the host granted read-only"],
        &[Named::By(Proc::name_mprotect)],
        Proc::mprotect,
    ),
    // Calls added to Linux after the baseline (BASELINE in table.rs). A kernel of the baseline answers ENOSYS, and so does the layer.
    absent("memfd_secret", 5, 14),
    absent("set_mempolicy_home_node", 5, 17),
    absent("cachestat", 6, 5),
    absent("map_shadow_stack", 6, 6),
    absent("mseal", 6, 10),
    typed("msync", "", &[], &[], &[], Proc::msync),
    typed("mlock", "", &[], &[], &[], |p, args| p.lock_range(args, Operation::Lock)),
    typed("munlock", "", &[], &[], &[], |p, args| p.lock_range(args, Operation::Unlock)),
    typed("mlock2", "", &[], &[], &[], |p, args| p.lock_range(args, Operation::Lock2)),
    typed("mlockall", "", &[], &[], &[], |_, [flags, ..]| {
        lock_all(flags)?;
        Ok(0)
    }),
    typed("munlockall", "", &[], &[], &[], |_, _| Ok(0)),
    // Administration and privilege: out of scope, each answers the errno given.
    out_of_scope("remap_file_pages", Errno::EINVAL.get()),
    out_of_scope("mbind", Errno::ENOSYS.get()),
    out_of_scope("get_mempolicy", Errno::ENOSYS.get()),
    out_of_scope("set_mempolicy", Errno::ENOSYS.get()),
    out_of_scope("migrate_pages", Errno::ENOSYS.get()),
    out_of_scope("move_pages", Errno::ENOSYS.get()),
    typed("process_vm_readv", "", &[], &[], &[Named::By(Proc::name_vm_vectors)], Proc::process_vm),
    typed("process_vm_writev", "", &[], &[], &[Named::By(Proc::name_vm_vectors)], Proc::process_vm),
    out_of_scope("userfaultfd", Errno::EPERM.get()),
    typed("pkey_mprotect", "", &[], &[], &[Named::By(Proc::name_mprotect)], Proc::pkey_mprotect),
    out_of_scope("pkey_alloc", Errno::ENOSPC.get()),
    out_of_scope("pkey_free", Errno::EINVAL.get()),
    out_of_scope("process_madvise", Errno::ENOSYS.get()),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{host::Shared, GUEST_LO};
    const MMAP: u64 = 222;
    const MUNMAP: u64 = 215;
    const MREMAP: u64 = 216;
    const MADVISE: u64 = 233;
    const BRK: u64 = 214;
    const AT: u64 = 1 << 36;
    const ANON: u64 = 0x32;

    fn process(test: impl FnOnce(&mut Proc)) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        p.brk_lo = GUEST_LO;
        p.brk = GUEST_LO;
        p.stack_lo = 15 << 20;
        test(&mut p);
        assert!(p.stopped.is_none());
    }

    #[test]
    fn invalid_moves_and_replacements_leave_the_source_intact() {
        process(|p| {
            assert_eq!(p.test_call(MMAP, [AT, PAGE, 3, ANON, 0, 0]), AT.cast_signed());
            p.mem.write(AT, &[7]).unwrap();
            assert_eq!(p.test_call(MMAP, [AT, 0, 0, 0, u64::MAX, 1]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(MMAP, [AT, 0, 0, 0, u64::MAX, 0]), Errno::EBADF.negated());
            assert_eq!(p.test_call(MMAP, [AT, 1, 3, ANON | 0x10_0000, 0, 0]), Errno::EEXIST.negated());
            assert_eq!(p.test_call(MREMAP, [AT, PAGE, PAGE, 3, AT, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(MUNMAP, [AT, 0, 0, 0, 0, 0]), Errno::EINVAL.negated());
            assert_eq!(p.mem.read_array(AT), Some([7]));
        });
    }

    #[test]
    fn address_management_ignores_the_tag_of_an_existing_mapping() {
        process(|p| {
            for (at, tag) in [(AT, 1 << 57), (AT + 8 * PAGE, 0xff << 56)] {
                let tagged = at | tag;
                assert_eq!(p.test_call(MMAP, [at, 2 * PAGE, 3, ANON, 0, 0]), at.cast_signed());
                for (call, args) in [
                    (226, [tagged, PAGE, 1, 0, 0, 0]),
                    (288, [tagged, PAGE, 3, u64::MAX, 0, 0]),
                    (227, [tagged, PAGE, 4, 0, 0, 0]),
                    (228, [tagged, PAGE, 0, 0, 0, 0]),
                    (284, [tagged, PAGE, 0, 0, 0, 0]),
                    (229, [tagged, PAGE, 0, 0, 0, 0]),
                    (232, [tagged, PAGE, at, 0, 0, 0]),
                    (MADVISE, [tagged, PAGE, 4, 0, 0, 0]),
                ] {
                    assert_eq!(p.test_call(call, args), 0, "call {call}");
                }
                assert_eq!(p.test_call(MREMAP, [tagged, 2 * PAGE, PAGE, 0, 0, 0]), at.cast_signed());
                assert_eq!(p.test_call(MUNMAP, [tagged, PAGE, 0, 0, 0, 0]), 0);
                assert!(!p.vm.holds(at));
            }
        });
    }

    #[test]
    fn a_tag_stays_where_an_address_can_name_a_new_mapping() {
        const TAG: u64 = 1 << 57;
        process(|p| {
            assert_eq!(p.test_call(MMAP, [AT, PAGE, 3, ANON, 0, 0]), AT.cast_signed());
            assert_eq!(p.test_call(MMAP, [AT | TAG, PAGE, 3, ANON, 0, 0]), Errno::ENOMEM.negated());
            assert_eq!(p.test_call(MREMAP, [AT, PAGE, PAGE, 3, (AT + PAGE) | TAG, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(BRK, [(GUEST_LO + PAGE) | TAG, 0, 0, 0, 0, 0]), GUEST_LO.cast_signed());
            assert_eq!(p.test_call(MUNMAP, [AT | 3 << 55, PAGE, 0, 0, 0, 0]), Errno::EINVAL.negated());
            assert!(p.vm.holds(AT));
        });
    }

    #[test]
    fn a_hole_in_a_fixed_move_keeps_the_target_page() {
        process(|p| {
            let to = AT + 8 * PAGE;
            for (start, value) in [(AT, 1), (AT + 2 * PAGE, 3), (to + PAGE, 2)] {
                assert_eq!(p.test_call(MMAP, [start, PAGE, 3, ANON, 0, 0]), start.cast_signed());
                p.mem.write(start, &[value]).unwrap();
            }
            assert_eq!(p.test_call(MREMAP, [AT, 3 * PAGE, 3 * PAGE, 3, to, 0]), to.cast_signed());
            assert_eq!(p.mem.read_array(to), Some([1]));
            assert_eq!(p.mem.read_array(to + PAGE), Some([2]));
            assert_eq!(p.mem.read_array(to + 2 * PAGE), Some([3]));
            assert!(!p.vm.holds(AT));
            assert!(!p.vm.holds(AT + 2 * PAGE));
        });
    }

    #[test]
    fn a_failed_seek_back_stops_the_host_but_keeps_the_placement() {
        use crate::host::{HostState, ARMU_HOST_SEEK_CUR};
        use alloc::rc::Rc;
        use core::ffi::c_void;

        extern "C" fn seek(_: *mut c_void, _: i32, offset: i64, whence: i32) -> i64 {
            match (whence, offset) {
                (ARMU_HOST_SEEK_CUR, _) => 77,
                (_, 77) => Errno::EIO.negated(),
                _ => offset,
            }
        }
        extern "C" fn eof(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
            0
        }

        let mut state = HostState::default();
        state.table.seek = Some(seek);
        state.table.read = Some(eof);
        let host = Shared::new(state);
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        let fd = p.install(Rc::new(crate::File::new(p.h, 4, 0)), false, 0).ok().unwrap();
        assert_eq!(p.test_call(MMAP, [AT, PAGE, 3, 0x12, fd, 0]), AT.cast_signed());
        assert!(matches!(p.stopped, Some((crate::ARMU_STOP_HOST, _))));
        assert!(p.vm.holds(AT));
    }

    #[test]
    fn discard_crosses_a_hole_before_reporting_it() {
        process(|p| {
            for start in [AT, AT + 2 * PAGE] {
                assert_eq!(p.test_call(MMAP, [start, PAGE, 3, ANON, 0, 0]), start.cast_signed());
                p.mem.write(start, &[7]).unwrap();
            }
            assert_eq!(p.test_call(MADVISE, [AT, 3 * PAGE, 4, 0, 0, 0]), Errno::ENOMEM.negated());
            for start in [AT, AT + 2 * PAGE] {
                assert_eq!(p.mem.read_array(start), Some([0]));
            }
        });
    }

    #[test]
    fn process_vm_imports_the_low_word_of_the_local_count() {
        process(|p| {
            assert!(p.mem.take(GUEST_LO, PAGE));
            for call in [270, 271] {
                assert_eq!(p.test_call(call, [0, GUEST_LO, (1 << 32) | 1, 0, 1, 0]), 0);
            }
        });
    }

    #[test]
    fn empty_local_vectors_skip_remote_validation_after_flags() {
        process(|p| {
            for call in [270, 271] {
                let mut args = [u64::MAX, 0, 0, 0, 1025, 1];
                assert_eq!(p.test_call(call, args), Errno::EINVAL.negated());
                args[5] = 0;
                assert_eq!(p.test_call(call, args), 0);
            }
        });
    }

    #[test]
    fn a_refused_break_keeps_the_last_page() {
        process(|p| {
            let end = GUEST_LO + PAGE;
            assert_eq!(p.test_call(BRK, [end, 0, 0, 0, 0, 0]), end.cast_signed());
            p.mem.write(GUEST_LO, &[8]).unwrap();
            assert_eq!(p.test_call(BRK, [u64::MAX, 0, 0, 0, 0, 0]), end.cast_signed());
            assert_eq!(p.mem.read_array(GUEST_LO), Some([8]));
        });
    }
}

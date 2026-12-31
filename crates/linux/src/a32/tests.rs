use super::helper::{Exchange, Failure};
use super::*;
use armuser_core::ffi::{ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_FAULT_READ};
use armuser_linux_logic::args::uint;

#[test]
fn read_into_write_only_pages_needs_no_read_permission() {
    extern "C" fn eof(_: *mut core::ffi::c_void, _: i32, _: *mut core::ffi::c_void, _: usize) -> i32 {
        0
    }
    for engine in [access::Engine::Arm, access::Engine::FramedArm] {
        let table = host::ArmuHost { read: Some(eof), ..Default::default() };
        let h = host::Shared::new(host::HostState { table, ..Default::default() });
        let mut p = Proc::new(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        engine.select(&mut p);
        let at = p.mem.lazy_place(2 * PAGE).unwrap();
        p.mem.protect(at, at + 2 * PAGE, 2);
        let mut regs = [0; 16];
        regs[1] = uint(at + 1);
        regs[2] = uint(PAGE);
        let call = calls::decode(3, &regs);
        p.th.call = Some(call);
        assert_eq!(p.dispatch_arm(call.original, call.args), 0, "{engine:?}");
        p.mem.protect(at, at + 2 * PAGE, 1);
        assert_eq!(p.dispatch_arm(call.original, call.args), -14);
    }
}

#[test]
fn cacheflush_drops_independent_thumb_decode_at_second_half() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    const PAGE2: u64 = GUEST_LO + PAGE;
    assert!(p.mem.take(GUEST_LO, 3 * PAGE));
    p.mem.protect(GUEST_LO, PAGE2 + 2 * PAGE, 5);
    p.mem.write(PAGE2 - 2, &0x0101f240u32.to_le_bytes()).unwrap();
    p.mem.write(PAGE2 + PAGE, &0xdf00u16.to_le_bytes()).unwrap();
    p.core.update_arm(|s| {
        let mut r = s.r;
        r[15] = uint(PAGE2 - 2);
        r[0] = uint(PAGE2);
        r[7] = 0xf0002;
        s.restore(r, 0x30).unwrap();
    });
    assert_eq!(p.core.run_for(crate::guest::Budget::Exact(1)).unwrap().kind, ARMU_EV_YIELD);
    assert_eq!(p.core.code_cache_bytes(), 0);
    p.core.update_arm(|s| s.r[15] = uint(PAGE2));
    assert_eq!(p.core.run_for(crate::guest::Budget::Exact(1)).unwrap().kind, ARMU_EV_YIELD);
    p.core.update_arm(|s| {
        s.r[1] = uint(PAGE2 + 2);
        s.r[15] = uint(PAGE2 + PAGE);
    });
    let ev = p.core.run_for(crate::guest::Budget::Exact(1)).unwrap();
    assert_eq!(ev.kind, ARMU_EV_SYSCALL);
    let call = p.pending_call();
    assert_eq!((call.pc, call.len, call.thumb), (PAGE2 + PAGE, 2, true));
    let before = p.core.code_cache_bytes();
    assert!(before > 0);
    assert_eq!(p.dispatch_arm(call.original, call.args), 0);
    assert!(p.core.code_cache_bytes() < before);
    p.mem.protect(PAGE2 + PAGE, PAGE2 + 2 * PAGE, 1);
    assert_eq!(p.core.code_cache_bytes(), 0);
    p.core.update_arm(|s| s.r[15] = uint(PAGE2 + PAGE));
    let ev = p.core.run_for(crate::guest::Budget::Exact(1)).unwrap();
    use armuser_core::ffi::{ARMU_EV_FAULT, ARMU_FAULT_FETCH, ARMU_FAULT_PROT};
    assert_eq!((ev.kind, ev.code, ev.addr), (ARMU_EV_FAULT, ARMU_FAULT_FETCH | ARMU_FAULT_PROT, PAGE2 + PAGE));
}

#[test]
fn linux_frame_restart_inside_ldm() {
    // Exercise the same frame table and resolver without installing an external page source.
    let h = host::Shared::new(Default::default());
    let mut mem = GuestMem::alloc_frames(GUEST_LO, 3 * PAGE, h.host()).unwrap();
    mem.arm_pages().unwrap();
    let machine = Machine::new(&mut mem, 32, 0, None).unwrap();
    let cpu = machine.core();
    assert!(mem.take(GUEST_LO, 3 * PAGE));
    mem.protect(GUEST_LO, GUEST_LO + PAGE, 5);
    const MISSING: u64 = GUEST_LO + 2 * PAGE;
    mem.protect(GUEST_LO + PAGE, MISSING + PAGE, 3);
    mem.write(GUEST_LO, &0xe8b00006u32.to_le_bytes()).unwrap();
    mem.write(MISSING - 4, &11u32.to_le_bytes()).unwrap();
    cpu.update_arm(|s| {
        s.r[0] = uint(MISSING - 4);
        s.r[15] = uint(GUEST_LO);
    });
    let ev = cpu.run_for(crate::guest::Budget::Exact(1)).unwrap();
    assert_eq!((ev.kind, ev.code, ev.addr, ev.size, ev.ran), (ARMU_EV_NO_FRAME, ARMU_FAULT_READ, MISSING, 4, 0));
    assert_eq!((cpu.pc(), cpu.arm().unwrap().r[0]), (GUEST_LO, uint(MISSING - 4)));
    assert!(matches!(mem.touch(ev.addr, u64::from(ev.size)), guest::Touch::Mapped));
    mem.write(MISSING, &22u32.to_le_bytes()).unwrap();
    let ev = cpu.run_for(crate::guest::Budget::Exact(1)).unwrap();
    assert_eq!((ev.kind, ev.ran, cpu.pc()), (ARMU_EV_YIELD, 1, GUEST_LO + 4));
    assert_eq!(&cpu.arm().unwrap().r[..3], &[uint(MISSING + 4), 11, 22]);
}

#[test]
fn helpers_are_reserved_above_lazy_areas() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.mem.helpers(&HELPERS).unwrap();
    let at = p.mem.lazy_place(PAGE).unwrap();
    assert_eq!(at.checked_add(PAGE).unwrap(), USER_TOP);
    assert!(matches!(p.mprotect([at, PAGE, 3, 0, 0, 0]), Ok(0)));
    assert!(matches!(p.mprotect([at, PAGE * 2, 3, 0, 0, 0]), Err(crate::answer::Halt::Errno(_))));
    assert!(p.put(USER_TOP, &[0]).is_none());
    assert_eq!(p.sys_munmap(at, PAGE), 0);
    assert_eq!(p.mem.read_u32(USER_TOP), Some(0));
}

#[test]
fn kuser_compare_exchange_works_on_shared_memory() {
    let h = host::Shared::new(Default::default());
    for engine in [access::Engine::Arm, access::Engine::FramedArm] {
        let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        engine.select(&mut p);
        let at = p.sys_mmap(0, PAGE, 3, 0x21, u64::MAX, 0).cast_unsigned();
        p.mem.write(at, &7u32.to_le_bytes()).unwrap();
        assert_eq!(Exchange::Word.apply(&mut p, [7, 9, uint(at)]).ok(), Some(0));
        assert_eq!(p.mem.read_u32(at), Some(9));
    }
}

#[test]
fn a_small_shared_mapping_is_granted_when_the_lazy_range_is_full() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.stack_lo = GUEST_LO.checked_add(p.size).unwrap();
    p.mem.lazy_place(USER_TOP.checked_sub(p.mem.lazy_lo()).unwrap()).unwrap();
    assert!(p.sys_mmap(0, PAGE, 3, 0x21, u64::MAX, 0) > 0);
}

// Same direct region and Linux mapping in each ABI. A64 keeps the region's
// uniform RWX for CPU accesses. Its syscall copies check ownership only.
#[test]
fn direct_store_crossing_read_only_page() {
    use armuser_core::ffi::*;
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    const CODE: u64 = GUEST_LO;
    const TARGET: u64 = CODE + 2 * PAGE;
    assert!(p.mem.take(CODE, 3 * PAGE));
    p.stack_lo = TARGET + PAGE;
    p.maps.push((CODE, TARGET + PAGE));
    p.mem.protect(CODE, TARGET + PAGE, 7);
    p.mem.write(TARGET - 2, &[1, 2, 3, 4]).unwrap();
    assert!(matches!(p.mprotect([TARGET, PAGE, 1, 0, 0, 0]), Ok(0)));
    for (word, addr) in [(0xe580_1000u32, TARGET - 2), (0xe1c0_10b0, TARGET - 1)] {
        p.mem.write(CODE, &word.to_le_bytes()).unwrap();
        p.core.invalidate(CODE, 4);
        p.core.update_arm(|s| {
            let mut regs = [0; 16];
            regs[0] = uint(addr);
            regs[1] = 0xaabb_ccdd;
            regs[15] = uint(CODE);
            s.restore(regs, 0x10).unwrap();
        });
        let e = p.core.run_for(crate::guest::Budget::Exact(1)).unwrap();
        assert_eq!((e.kind, e.addr, e.ran, e.code), (ARMU_EV_FAULT, TARGET, 0, ARMU_FAULT_WRITE | ARMU_FAULT_PROT));
        assert_eq!(p.mem.read_u32(TARGET - 2), Some(0x0403_0201));
    }
}

mod access;

#[test]
fn linux_access_matrix() {
    access::check_all();
}

#[test]
fn kuser_cmpxchg_results() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.mem.helpers(&HELPERS).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
    let dest = uint(GUEST_LO);
    p.put(GUEST_LO + 16, &1u64.to_le_bytes()).unwrap();
    // The helper sets NZCV with a final RSBS.
    for (pc, old, new, expected, value, r0, flags, stored) in [
        // Both halves differ. Only the low XOR reaches RSBS.
        (0xffff0f60, uint(GUEST_LO + 8), uint(GUEST_LO + 16), 0x100000002, 0, 0xfffffffe, 0x80000000, 0),
        (0xffff0fc0, 1, 2, 0u64, 5u64, 0xfffffffc, 0x80000000, 5),
        (0xffff0fc0, 7, 2, 0, 5, 2, 0, 5),
        (0xffff0fc0, 5, 2, 0, 5, 0, 0x60000000, 2),
        (0xffff0f60, uint(GUEST_LO + 8), uint(GUEST_LO + 16), 0x1122334455667789, 0x1122334455667788, 0xffffffff, 0x80000000, 0x1122334455667788),
        (0xffff0f60, uint(GUEST_LO + 8), uint(GUEST_LO + 16), 0x1122334555667788, 0x1122334455667788, 0xffffffff, 0x80000000, 0x1122334455667788),
        (0xffff0f60, uint(GUEST_LO + 8), uint(GUEST_LO + 16), 0x1122334455667788, 0x1122334455667788, 0, 0x60000000, 1),
    ] {
        p.put(GUEST_LO, &value.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 8, &expected.to_le_bytes()).unwrap();
        p.core.update_arm(|s| {
            s.r[..3].copy_from_slice(&[old, new, dest]);
            s.r[15] = pc;
        });
        assert_eq!(p.core.run_for(crate::guest::Budget::Exact(1)).unwrap().kind, ARMU_EV_SYSCALL);
        let result = {
            let op = if pc == Exchange::Double.pc() { Exchange::Double } else { Exchange::Word };
            op.apply(&mut p, [old, new, dest]).ok().unwrap()
        };
        p.arm_result(i64::from(result));
        assert_eq!(p.core.run_for(crate::guest::Budget::Exact(2)).unwrap().kind, ARMU_EV_YIELD);
        let s = p.core.arm().unwrap();
        assert_eq!((s.r[0], s.cpsr() & 0xf0000000, p.mem.read_u64(GUEST_LO)), (r0, flags, Some(stored)));
    }
}

#[test]
fn remap_carries_a_protected_page_across_the_direct_end() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.stack_lo = GUEST_LO.checked_add(p.size).unwrap();
    let low = p.stack_lo.checked_sub(PAGE).unwrap();
    let high = p.mem.lazy_lo().checked_add(PAGE).unwrap();
    assert_eq!(p.sys_mmap(high, PAGE, 3, 0x32, u64::MAX, 0), high.cast_signed());
    p.mem.write(high, &[42]).unwrap();
    assert!(matches!(p.mprotect([high, PAGE, 0, 0, 0, 0]), Ok(0)));
    assert_eq!(p.sys_mremap(high, PAGE, PAGE, 3, low), low.cast_signed());
    assert!(matches!(p.mprotect([low, PAGE, 1, 0, 0, 0]), Ok(0)));
    assert_eq!(p.mem.read_u8(low), Some(42));
}

#[test]
fn wide_helper_reads_each_operand_before_checking_destination() {
    use armuser_core::ffi::{ARMU_FAULT_ALIGN, ARMU_FAULT_PROT};
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
    let ok = uint(GUEST_LO);
    for (args, at, code) in [
        ([1, 3, 5], 1, ARMU_FAULT_ALIGN),
        ([0, 3, 5], 0, ARMU_FAULT_READ | ARMU_FAULT_PROT),
        ([ok, 3, 5], 3, ARMU_FAULT_ALIGN),
        ([ok, ok, 5], 5, ARMU_FAULT_ALIGN),
    ] {
        let result = Exchange::Double.apply(&mut p, args);
        assert!(matches!(result, Err(Failure::Fault(event)) if (event.addr, event.code) == (at, code)));
    }
}

use super::*;
use armuser_core::ffi::{ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_FAULT_READ};

#[test]
fn cacheflush_drops_independent_thumb_decode_at_second_half() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    let page = GUEST_LO + PAGE;
    assert!(p.mem.take(GUEST_LO, 3 * PAGE));
    p.mem.protect(GUEST_LO, page + 2 * PAGE, 5);
    p.mem.write(page - 2, &0x0101f240u32.to_le_bytes()).unwrap();
    p.mem.write(page + PAGE, &0xdf00u16.to_le_bytes()).unwrap();
    p.core.update_arm(|s| {
        let mut r = s.r;
        r[15] = (page - 2) as u32;
        r[0] = page as u32;
        r[7] = 0xf0002;
        s.restore(r, 0x30).unwrap();
    });
    assert_eq!(p.core.run(1, true).unwrap().kind, ARMU_EV_YIELD);
    assert_eq!(p.core.code_cache_bytes(), 0);
    p.core.update_arm(|s| s.r[15] = page as u32);
    assert_eq!(p.core.run(1, true).unwrap().kind, ARMU_EV_YIELD);
    p.core.update_arm(|s| {
        s.r[1] = (page + 2) as u32;
        s.r[15] = (page + PAGE) as u32;
    });
    let ev = p.core.run(1, true).unwrap();
    assert_eq!(ev.kind, ARMU_EV_SYSCALL);
    let call = p.pending_call();
    assert_eq!((call.pc, call.len, call.thumb), (page + PAGE, 2, true));
    let before = p.core.code_cache_bytes();
    assert!(before > 0);
    assert_eq!(p.dispatch_arm(call.original, call.args), 0);
    assert!(p.core.code_cache_bytes() < before);
    p.mem.protect(page + PAGE, page + 2 * PAGE, 1);
    assert_eq!(p.core.code_cache_bytes(), 0);
    p.core.update_arm(|s| s.r[15] = (page + PAGE) as u32);
    let ev = p.core.run(1, true).unwrap();
    use armuser_core::ffi::{ARMU_EV_FAULT, ARMU_FAULT_FETCH, ARMU_FAULT_PROT};
    assert_eq!((ev.kind, ev.code, ev.addr), (ARMU_EV_FAULT, ARMU_FAULT_FETCH | ARMU_FAULT_PROT, page + PAGE));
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
    let missing = GUEST_LO + 2 * PAGE;
    mem.protect(GUEST_LO + PAGE, missing + PAGE, 3);
    mem.write(GUEST_LO, &0xe8b00006u32.to_le_bytes()).unwrap();
    mem.write(missing - 4, &11u32.to_le_bytes()).unwrap();
    cpu.update_arm(|s| {
        s.r[0] = (missing - 4) as u32;
        s.r[15] = GUEST_LO as u32;
    });
    let ev = cpu.run(1, true).unwrap();
    assert_eq!((ev.kind, ev.code, ev.addr, ev.size, ev.ran), (ARMU_EV_NO_FRAME, ARMU_FAULT_READ, missing, 4, 0));
    assert_eq!((cpu.pc(), cpu.arm().unwrap().r[0]), (GUEST_LO, (missing - 4) as u32));
    assert!(matches!(mem.touch(ev.addr, u64::from(ev.size)), guest::Touch::Mapped));
    mem.write(missing, &22u32.to_le_bytes()).unwrap();
    let ev = cpu.run(1, true).unwrap();
    assert_eq!((ev.kind, ev.ran, cpu.pc()), (ARMU_EV_YIELD, 1, GUEST_LO + 4));
    assert_eq!(&cpu.arm().unwrap().r[..3], &[(missing + 4) as u32, 11, 22]);
}

#[test]
fn helpers_are_reserved_above_lazy_areas() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.mem.helpers(&HELPERS).unwrap();
    let at = p.mem.lazy_place(PAGE).unwrap();
    assert_eq!(at + PAGE, USER_TOP);
    assert_eq!(p.sys_mprotect(at, PAGE, 3), 0);
    assert!(p.sys_mprotect(at, PAGE * 2, 3) < 0);
    assert!(p.put(USER_TOP, &[0]).is_none());
    assert_eq!(p.sys_munmap(at, PAGE), 0);
    assert_eq!(p.mem.read_u32(USER_TOP), Some(0));
}

#[test]
fn kuser_compare_exchange_works_on_shared_memory() {
    let h = host::Shared::new(Default::default());
    for framed in [false, true] {
        let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        if framed {
            let mut mem = GuestMem::alloc_frames(GUEST_LO, p.size, h.host()).unwrap();
            mem.arm_pages().unwrap();
            p.machine = Machine::new(&mut mem, 32, 0, None).unwrap();
            p.core = p.machine.core();
            p.th.core = p.core;
            p.mem = mem;
        } else {
            p.make_arm().unwrap();
        }
        let at = p.sys_mmap(0, PAGE, 3, 0x21, u64::MAX, 0) as u64;
        p.mem.write(at, &7u32.to_le_bytes()).unwrap();
        assert_eq!(p.compare_exchange(0xffff0fc0, 7, 9, at as u32).ok(), Some(0));
        assert_eq!(p.mem.read_u32(at), Some(9));
    }
}

#[test]
fn a_small_shared_mapping_is_granted_when_the_lazy_range_is_full() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.stack_lo = GUEST_LO + p.size;
    p.mem.lazy_place(USER_TOP - p.mem.lazy_lo()).unwrap();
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
    let code = GUEST_LO;
    let target = code + 2 * PAGE;
    assert!(p.mem.take(code, 3 * PAGE));
    p.stack_lo = target + PAGE;
    p.maps.push((code, target + PAGE));
    p.mem.protect(code, target + PAGE, 7);
    p.mem.write(target - 2, &[1, 2, 3, 4]).unwrap();
    assert_eq!(p.sys_mprotect(target, PAGE, 1), 0);
    for (word, addr) in [(0xe580_1000u32, target - 2), (0xe1c0_10b0, target - 1)] {
        p.mem.write(code, &word.to_le_bytes()).unwrap();
        p.core.invalidate(code, 4);
        p.core.update_arm(|s| {
            let mut regs = [0; 16];
            regs[0] = addr as u32;
            regs[1] = 0xaabb_ccdd;
            regs[15] = code as u32;
            s.restore(regs, 0x10).unwrap();
        });
        let e = p.core.run(1, true).unwrap();
        assert_eq!((e.kind, e.addr, e.ran, e.code), (ARMU_EV_FAULT, target, 0, ARMU_FAULT_WRITE | ARMU_FAULT_PROT));
        assert_eq!(p.mem.read_u32(target - 2), Some(0x0403_0201));
    }
}

#[test]
fn linux_access_matrix() {
    use armuser_core::ffi::*;
    let h = host::Shared::new(Default::default());
    let code = GUEST_LO;
    let target = code + PAGE;
    let mut failures = Vec::new();
    for (arm, framed) in [(false, false), (true, false), (true, true)] {
        let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        if framed {
            let mut mem = GuestMem::alloc_frames(GUEST_LO, p.size, h.host()).unwrap();
            mem.arm_pages().unwrap();
            p.machine = Machine::new(&mut mem, 32, 0, None).unwrap();
            p.core = p.machine.core();
            p.th.core = p.core;
            p.mem = mem;
        } else if arm {
            p.make_arm().unwrap();
        }
        assert!(p.mem.take(code, 2 * PAGE));
        if framed {
            p.mem.write(target, &[0]).unwrap();
        }
        p.stack_lo = target + PAGE;
        p.maps.push((code, target + PAGE));
        p.mem.protect(code, target, 7);
        for rights in (0..8).map(Some).chain([None]) {
            let present = rights.is_some();
            let bits = rights.unwrap_or(0);
            if present {
                assert_eq!(p.sys_mprotect(target, PAGE, bits), 0);
            } else {
                assert_eq!(p.sys_munmap(target, PAGE), 0);
            }
            let mut check = |name, ok, expected| {
                if ok != expected {
                    failures.push((arm, framed, rights, name, ok));
                }
            };
            let r = present && bits & if arm { 1 } else { 7 } != 0;
            let w = present && bits & 2 != 0;
            check("copy in", p.mem.read_u32(target).is_some(), r);
            check("atomic", p.mem.load_u32(target).is_some(), r && !framed);
            if framed {
                check("host write probe", p.mem.probe_write(target).is_some(), w);
            }
            check("span", p.mem.with_span(target, 4, |_| ()).is_some(), r);
            check("copy out", p.put(target, &[0; 4]).is_some(), w);
            check("span mut", p.mem.with_span_mut(target, 4, |_| ((), 0)).is_some(), w);
            if arm {
                for (pc, size) in [(0xffff0fc0, 4), (0xffff0f60, 8)] {
                    let result = p.compare_exchange(pc, code as u32, code as u32, target as u32);
                    check(if size == 4 { "cas" } else { "cas64" }, result.is_ok(), r && w);
                    if let Err(Some(e)) = result {
                        assert_eq!((e.addr, e.reserved[0], e.reserved[3], e.size), (target, pc, ARMU_FAULT_WRITE.into(), size));
                    }
                    if size == 8 {
                        for (a, b) in [(target, code), (code, target)] {
                            let result = p.compare_exchange(pc, a as u32, b as u32, code as u32);
                            check("cas64 input", result.is_ok(), r);
                            if let Err(Some(e)) = result {
                                assert_eq!((e.addr, e.reserved[0], e.reserved[3], e.size), (target, pc, ARMU_FAULT_READ.into(), size));
                            }
                        }
                    }
                }
            }
            let run = |pc, thumb| {
                if arm {
                    p.core.update_arm(|s| {
                        let mut regs = [0; 16];
                        regs[0] = target as u32;
                        regs[15] = pc as u32;
                        s.restore(regs, if thumb { 0x30 } else { 0x10 }).unwrap();
                    });
                } else {
                    p.core.set_pc(pc);
                    p.core.set_x(0, target);
                }
                p.core.run(1, true).unwrap()
            };
            for (name, word, need) in [
                ("load", if arm { 0xe5901000u32 } else { 0xb9400001 }, 1),
                ("store", if arm { 0xe5801000 } else { 0xb9000001 }, 2),
                ("exclusive load", if arm { 0xe1901f9f } else { 0x885f7c01 }, 1),
                ("exclusive store", if arm { 0xe1802f91 } else { 0x88027c01 }, 2),
            ] {
                p.mem.write(code, &word.to_le_bytes()).unwrap();
                p.core.invalidate(code, 4);
                let e = run(code, false);
                check(name, e.kind == ARMU_EV_YIELD, !arm || bits & need != 0);
                if arm && bits & need == 0 {
                    let access = if need == 1 { ARMU_FAULT_READ } else { ARMU_FAULT_WRITE };
                    assert_eq!((e.addr, e.ran, e.size, e.code), (target, 0, 4, access | ARMU_FAULT_PROT));
                }
            }
            for (name, pc, thumb, word) in [
                ("fetch", target, false, if arm { 0xe1a00000u32 } else { 0xd503201f }),
                ("thumb", target, true, 0xbf00),
                ("cross", target - 2, true, 0x0101f240),
            ] {
                if thumb && !arm {
                    continue;
                }
                if present {
                    p.mem.write(pc, &word.to_le_bytes()).unwrap();
                } else if pc < target {
                    p.mem.write(pc, &word.to_le_bytes()[..2]).unwrap();
                }
                p.core.invalidate(pc, 4);
                let e = run(pc, thumb);
                check(name, e.code & ARMU_FAULT_KIND_MASK != ARMU_FAULT_FETCH || e.kind != ARMU_EV_FAULT, !arm || bits & 4 != 0);
                if arm && bits & 4 == 0 && e.kind == ARMU_EV_FAULT && e.code & ARMU_FAULT_KIND_MASK == ARMU_FAULT_FETCH {
                    assert_eq!((e.addr, e.reserved[0], e.size, e.ran), (target, pc, if thumb { 2 } else { 4 }, 0));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn kuser_cmpxchg_results() {
    let h = host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    p.mem.helpers(&HELPERS).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
    let dest = GUEST_LO as u32;
    p.put(GUEST_LO + 16, &1u64.to_le_bytes()).unwrap();
    // Pi 5 results, including the NZCV from the helper's final RSBS.
    for (pc, old, new, expected, value, r0, flags, stored) in [
        // Both halves differ. Only the low XOR reaches RSBS.
        (0xffff0f60, dest + 8, dest + 16, 0x100000002, 0, 0xfffffffe, 0x80000000, 0),
        (0xffff0fc0, 1, 2, 0u64, 5u64, 0xfffffffc, 0x80000000, 5),
        (0xffff0fc0, 7, 2, 0, 5, 2, 0, 5),
        (0xffff0fc0, 5, 2, 0, 5, 0, 0x60000000, 2),
        (0xffff0f60, dest + 8, dest + 16, 0x1122334455667789, 0x1122334455667788, 0xffffffff, 0x80000000, 0x1122334455667788),
        (0xffff0f60, dest + 8, dest + 16, 0x1122334555667788, 0x1122334455667788, 0xffffffff, 0x80000000, 0x1122334455667788),
        (0xffff0f60, dest + 8, dest + 16, 0x1122334455667788, 0x1122334455667788, 0, 0x60000000, 1),
    ] {
        p.put(GUEST_LO, &value.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 8, &expected.to_le_bytes()).unwrap();
        p.core.update_arm(|s| {
            s.r[..3].copy_from_slice(&[old, new, dest]);
            s.r[15] = pc;
        });
        assert_eq!(p.core.run(1, true).unwrap().kind, ARMU_EV_SYSCALL);
        let result = p.compare_exchange(pc.into(), old, new, dest).ok().unwrap();
        p.arm_result(i64::from(result));
        assert_eq!(p.core.run(2, true).unwrap().kind, ARMU_EV_YIELD);
        let s = p.core.arm().unwrap();
        assert_eq!((s.r[0], s.cpsr() & 0xf0000000, p.mem.read_u64(GUEST_LO)), (r0, flags, Some(stored)));
    }
}

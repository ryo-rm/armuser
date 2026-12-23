#[cfg(all(feature = "aot", target_os = "wasi"))]
fn arm_aot_fixture() -> Engine {
    let m = fixture();
    m.write(0x1000, [0xe280_0001u32, 0xe350_0008, 0x1aff_fffc].map(u32::to_le_bytes).as_flattened()).unwrap();
    m
}

#[cfg(all(feature = "aot", target_os = "wasi"))]
fn arm_aot_run(m: &Engine) {
    let mut cpu = m.new_a32_cpu().unwrap();
    cpu.r[15] = 0x1000;
    let ev = cpu.run(24, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 24));
    let plain = arm_aot_fixture();
    let mut expected = plain.new_a32_cpu().unwrap();
    expected.r[15] = 0x1000;
    let reference = expected.run(24, ARMU_RUN_EXACT).unwrap();
    assert_eq!((reference.kind, reference.code, reference.ran), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 24));
    assert_eq!((cpu.r[0], cpu.r[15]), (8, 0x100c));
    assert_eq!((cpu.r, cpu.d, cpu.cpsr(), cpu.fpscr(), cpu.tpidruro), (expected.r, expected.d, expected.cpsr(), expected.fpscr(), expected.tpidruro));
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn arm_record_page() {
    let m = arm_aot_fixture();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    crate::jit::record(m.raw(), true);
    arm_aot_run(&m);
    assert_eq!(m.jit_stats().pages_compiled, 1);
}

#[cfg(all(feature = "aot", target_os = "wasi"))]
#[test]
#[ignore = "needs the bundle that the core AArch32 integration test records"]
fn arm_installed_page() {
    extern crate std;
    let m = arm_aot_fixture();
    let key0 = std::env::var("ARMUSER_TEST_KEY0").unwrap().parse().unwrap();
    let key1 = std::env::var("ARMUSER_TEST_KEY1").unwrap().parse().unwrap();
    m.aot_install(&[crate::AotEntry { key0, key1, module: 0, function: 0 }]).unwrap();
    arm_aot_run(&m);
    let stats = crate::jit::stats(m.raw());
    assert!(stats.aot_matches > 0);
    assert_eq!(stats.aot_mismatches, 0);
    assert_eq!(stats.pages_compiled, 0);
    assert!(stats.insns > 0);
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn a64_record_page() {
    let m = crate::Engine::new().unwrap();
    m.map(0x1000, 4096, Prot::R | Prot::X).unwrap();
    m.write(0x1000, [0x9100_0400u32, 0xf100_201f, 0x54ff_ffc1].map(u32::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    m.jit_record(true);
    let mut cpu = m.new_cpu().unwrap();
    cpu.state().pc = 0x1000;
    cpu.run(24, crate::RunFlags::NONE).unwrap();
    assert_eq!(m.jit_stats().pages_compiled, 1);
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn arm_compiled_stops() {
    let arm = [0xe320f000u32, 0xe59f1004, 0xe0900001, 0xeafffffb, 7].map(u32::to_le_bytes);
    let thumb = [0x2000u16, 0x2800, 0xbf04, 0x3001, 0xf240, 0x0207, 0x4901, 0xbf00, 0xe7f6, 0, 42, 0].map(u16::to_le_bytes);
    for (pc, psr, code) in [(0x1000, 0x10, arm.as_flattened()), (0x1ff8, 0x30, thumb.as_flattened()), (0x1000, 0x30, thumb.as_flattened())] {
        let m = Engine::new_a32().unwrap();
        m.map(0x1000, 8192, Prot::R | Prot::X).unwrap();
        m.write(pc, code).unwrap();
        m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
        let mut r = [0; 16];
        r[15] = pc as u32;
        for n in 1..=64 {
            let mut fast = m.new_a32_cpu().unwrap();
            let mut exact = m.new_a32_cpu().unwrap();
            fast.restore(r, psr).unwrap();
            exact.restore(r, psr).unwrap();
            let ev = fast.run(n, 0).unwrap();
            assert_eq!((ev.kind, ev.code, ev.reserved[0]), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, u64::from(fast.r[15])));
            assert!((n..=n + 2048).contains(&ev.ran));
            let reference = exact.run(ev.ran, ARMU_RUN_EXACT).unwrap();
            assert_eq!((reference.kind, reference.ran), (ARMU_EV_YIELD, ev.ran));
            assert_eq!((fast.r, fast.cpsr(), fast.d, fast.fpscr()), (exact.r, exact.cpsr(), exact.d, exact.fpscr()));
        }
        assert!(m.jit_stats().insns > 0);
    }
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 4096, Prot::R | Prot::W | Prot::X).unwrap();
    let code = [0xe5810000u32, 0xe3a02001, 0xeafffffd];
    m.write(0x1000, code.map(u32::to_le_bytes).as_flattened()).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x1004;
    assert_eq!(observed(&mut c, 2), Stop::Budget);
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    c.r[15] = 0x1000;
    c.r[0] = 0xef000009;
    c.r[1] = 0x1004;
    c.r[2] = 0;
    let ev = c.run(4, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.insn, ev.reserved), (ARMU_EV_SYSCALL, 9, 0xef000009, [0x1004, 4, 0, 0]));
    assert_eq!((ev.ran, c.r[2]), (4, 1));
    assert!(m.jit_stats().insns >= 3);
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn arm_helper_entry() {
    let m = fixture();
    m.write(0x1000, [0xe3a0_0007u32, 0xef00_0009].map(u32::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x1000;
    let ev = c.run(8, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, c.r[0], c.r[15]), (ARMU_EV_SYSCALL, 9, 2, 7, 0x1008));
    assert_eq!((ev.insn, ev.reserved), (0xef00_0009, [0x1004, 4, 0, 0]));
    // The cold SVC has no record yet. Only MOV retired in compiled code.
    assert_eq!(m.jit_stats().insns, 1);

    let t = fixture();
    t.write(0x100a, &0xdf05u16.to_le_bytes()).unwrap();
    t.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut cpu = t.new_a32_cpu().unwrap();
    cpu.r[15] = 0x100a;
    cpu.thumb = true;
    let ev = cpu.run(8, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, cpu.r[15]), (ARMU_EV_SYSCALL, 5, 1, 0x100c));
    assert_eq!((ev.insn, ev.reserved), (0xdf05, [0x100a, 2, 0, 0]));
    assert_eq!(t.jit_stats().insns, 1);
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_links() {
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 4096, Prot::R | Prot::X).unwrap();
    m.map_direct(0x2000, 4096, Prot::R | Prot::W | Prot::X).unwrap();
    m.map(0x3000, 4096, Prot::R | Prot::W).unwrap();
    m.write(0x1000, [0xe5810000u32, 0xe12fff13].map(u32::to_le_bytes).as_flattened()).unwrap();
    m.write(0x2002, [0x3201u16, 0x4720].map(u16::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x1000;
    c.r[1] = 0x3000;
    c.r[3] = 0x2003;
    c.r[4] = 0x1000;
    let ev = c.run(16, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, c.r[15], c.r[2], c.thumb), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 16, 0x1000, 4, false));
    assert_eq!((m.jit_stats().entries, m.jit_stats().links), (2, 6));
    c.request_stop();
    let ev = c.run(16, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, m.jit_stats().links), (ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST, 0, 6));
    let ev = c.run(2, 0).unwrap();
    assert_eq!((ev.ran, c.r[15], c.thumb, m.jit_stats().links), (2, 0x2002, true, 6));
    assert_eq!(c.run(2, 0).unwrap().ran, 2);
    c.r[0] = 0xdf09_3207;
    c.r[1] = 0x2002;
    let ev = c.run(16, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, c.r[2], m.jit_stats().links), (ARMU_EV_SYSCALL, 9, 4, 12, 6));
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_link_permissions() {
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 8192, Prot::R | Prot::X).unwrap();
    m.write(0x1000, &0xea0003feu32.to_le_bytes()).unwrap();
    m.write(0x2000, &0xeafffbfeu32.to_le_bytes()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x1000;
    assert_eq!(c.run(8, 0).unwrap().ran, 8);
    assert_eq!(m.jit_stats().links, 6);
    assert_eq!(crate::memory::protect(m.raw(), 0x2000, 4096, ARMU_PROT_R), ARMU_OK);
    let ev = c.run(8, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, ev.addr, m.jit_stats().links), (ARMU_EV_FAULT, ARMU_FAULT_FETCH | ARMU_FAULT_PROT, 1, 0x2000, 6));
    assert_eq!(crate::memory::protect(m.raw(), 0x2000, 4096, ARMU_PROT_R | ARMU_PROT_X), ARMU_OK);
    c.r[15] = 0x1000;
    assert_eq!(c.run(8, 0).unwrap().ran, 8);
    assert_eq!(m.jit_stats().links, 12);
    m.unmap(0x2000, 4096).unwrap();
    let ev = c.run(8, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, ev.addr, m.jit_stats().links), (ARMU_EV_FAULT, ARMU_FAULT_FETCH, 1, 0x2000, 12));
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_link_live_it() {
    let m = Engine::new_a32().unwrap();
    m.map_direct(0x1000, 8192, Prot::R | Prot::W | Prot::X).unwrap();
    m.write(0x1ffc, [0x2001u16, 0xbf08, 0x2107, 0xdf09].map(u16::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.thumb = true;
    c.r[15] = 0x2000;
    assert_eq!(c.run(8, 0).unwrap().kind, ARMU_EV_SYSCALL);
    assert_eq!((c.r[1], m.jit_stats().pages_compiled), (7, 1));
    c.r[1] = 0;
    c.r[15] = 0x1ffc;
    let ev = c.run(8, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, c.r[1], c.it), (ARMU_EV_SYSCALL, 9, 4, 0, 0));
    assert_eq!((m.jit_stats().pages_compiled, m.jit_stats().links), (2, 0));
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_link_refused() {
    let m = Engine::new_a32().unwrap();
    m.map_direct(0x1000, 8192, Prot::R | Prot::W | Prot::X).unwrap();
    m.write(0x1000, &0xea0003feu32.to_le_bytes()).unwrap();
    m.write(0x2000, [0xe320f000u32, 0xe320f000, 0xe320f000, 0xeafffbfb].map(u32::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x1000;
    assert_eq!(c.run(20, 0).unwrap().ran, 20);
    assert_eq!((c.r[15], m.jit_stats().pages_compiled, m.jit_stats().pages_refused, m.jit_stats().links), (0x1000, 1, 1, 0));
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_link_other_set_misses() {
    let m = Engine::new_a32().unwrap();
    m.map_direct(0x1000, 8192, Prot::R | Prot::W | Prot::X).unwrap();
    m.write(0x1000, &0xe12fff13u32.to_le_bytes()).unwrap();
    m.write(0x2000, [0xe3a02007u32, 0xef000009].map(u32::to_le_bytes).as_flattened()).unwrap();
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut c = m.new_a32_cpu().unwrap();
    c.r[15] = 0x2000;
    assert_eq!(c.run(8, 0).unwrap().kind, ARMU_EV_SYSCALL);
    assert_eq!((c.r[2], m.jit_stats().misses), (7, 0));
    c.r[2] = 0;
    c.r[3] = 0x2001;
    c.r[15] = 0x1000;
    let ev = c.run(3, 0).unwrap();
    assert_eq!((ev.kind, ev.ran, c.r[0], c.r[2], c.thumb), (ARMU_EV_YIELD, 3, 7, 0, true));
    assert_eq!((m.jit_stats().links, m.jit_stats().misses), (1, 1));
}

#[cfg(all(feature = "jit", target_os = "wasi", not(armuser_shared_memory)))]
#[test]
fn arm_compiled_page_end() {
    let top = Engine::new_a32().unwrap();
    top.map(0xfffff000, 4096, Prot::R | Prot::X).unwrap();
    top.write(0xfffffffc, &0xe2800001u32.to_le_bytes()).unwrap();
    top.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    let mut cpu = top.new_a32_cpu().unwrap();
    cpu.r[15] = 0xfffffffc;
    let ev = cpu.run(1, 0).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran, ev.reserved[2]), (ARMU_EV_FAULT, ARMU_FAULT_UNDEFINED, 0, 1));
    assert_eq!((cpu.r[0], cpu.r[15]), (0, 0xfffffffc));
    for (pc, thumb, last, back) in [
        (0x1ffc, false, 0xe2800001u32, 0xe12fff13u32),
        (0x1ffe, true, 0x3001, 0x4718),
        (0x1ffc, true, 0x0001f240, 0x4718),
        (0x1ffc, false, 0xeaffffff, 0xe12fff13),
    ] {
        let m = Engine::new_a32().unwrap();
        m.map(0x1000, 8192, Prot::R | Prot::X).unwrap();
        m.write(pc, &last.to_le_bytes()).unwrap();
        m.write(0x2000, &back.to_le_bytes()).unwrap();
        m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
        let mut c = m.new_a32_cpu().unwrap();
        c.thumb = thumb;
        c.r[15] = pc as u32;
        c.r[3] = pc as u32 | u32::from(thumb);
        let ev = c.run(8, 0).unwrap();
        assert_eq!((ev.kind, ev.ran, c.r[15]), (ARMU_EV_YIELD, 8, pc as u32));
        assert_eq!((m.jit_stats().entries, m.jit_stats().links), (2, 6), "{last:x}");
    }
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
fn it_engine(pc: u32, code: &[u16]) -> Engine {
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 8192, Prot::R | Prot::X).unwrap();
    for (j, word) in code.iter().enumerate() {
        m.write(u64::from(pc) + 2 * j as u64, &word.to_le_bytes()).unwrap();
    }
    m.jit_enable(&crate::JitConfig { threshold: 0, max_code_bytes: 0 }).unwrap();
    m
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
fn it_compare(m: &Engine, r: [u32; 16], psr: u32, budget: u64) -> ([u32; 16], u32) {
    let mut fast = m.new_a32_cpu().unwrap();
    let mut exact = m.new_a32_cpu().unwrap();
    fast.restore(r, psr).unwrap();
    exact.restore(r, psr).unwrap();
    let a = fast.run(budget, 0).unwrap();
    let b = exact.run(budget, ARMU_RUN_EXACT).unwrap();
    assert_eq!((a.kind, a.code, a.ran, a.addr, a.size, a.insn, a.reserved), (b.kind, b.code, b.ran, b.addr, b.size, b.insn, b.reserved));
    assert_eq!((fast.r, fast.cpsr(), fast.d, fast.fpscr()), (exact.r, exact.cpsr(), exact.d, exact.fpscr()));
    (fast.r, fast.cpsr())
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn arm_compiled_it() {
    for it in (0..14).flat_map(|cond| (1..16).map(move |mask| cond * 16 + mask)).chain([0xe1, 0xe2, 0xe4, 0xe8]) {
        for pc in [0x1000, 0x1ff6, 0x1ff8, 0x1ffa, 0x1ffc, 0x1ffe] {
            let m = it_engine(pc, &[0xbf00 | it, 0x3001, 0x3102, 0x3204, 0x3308, 0xdf01]);
            let mut r = [0; 16];
            r[15] = pc;
            for flags in 0..16 {
                it_compare(&m, r, 0x30 | flags << 28, 8);
            }
            assert!(m.jit_stats().insns > 0);
        }
    }
    for cut in 1..=5 {
        let pc = 0x2000 - cut * 2;
        let m = it_engine(pc, &[0xbf01, 0x3001, 0x3102, 0x3204, 0x3308, 0xdf01]);
        let mut r = [0; 16];
        r[15] = pc;
        let (saved, psr) = it_compare(&m, r, 0x40000030, cut.into());
        assert_eq!(saved[15], 0x2000);
        it_compare(&m, saved, psr, 8);
    }
    for op in [0x6808, 0x6008] {
        for j in 1..=4 {
            let mut code = [0xbf01, 0x3201, 0x3201, 0x3201, 0x3201, 0xdf01];
            code[j] = op;
            let m = it_engine(0x1000, &code);
            let mut r = [0; 16];
            r[0] = 123;
            r[1] = 0x3000;
            r[15] = 0x1000;
            let (saved, psr) = it_compare(&m, r, 0x40000030, 8);
            assert_eq!(saved[15], 0x1000 + 2 * j as u32);
            assert_eq!(m.jit_stats().insns, j as u64);
            m.map(0x3000, 4096, Prot::R | Prot::W).unwrap();
            let (done, _) = it_compare(&m, saved, psr, 8);
            assert_eq!(done[2], 3);
        }
    }
}

#[cfg(all(feature = "jit", target_os = "wasi"))]
#[test]
fn arm_compiled_it_last() {
    for flags in [0x40000030, 0x30] {
        let m = it_engine(0x1000, &[0xbf04, 0x4770, 0x3001, 0xdf02]);
        let mut c = m.new_a32_cpu().unwrap();
        let mut r = [0; 16];
        r[15] = 0x1000;
        c.restore(r, flags).unwrap();
        let ev = c.run(4, 0).unwrap();
        assert_eq!((ev.kind, ev.code, ev.ran, ev.reserved[2]), (ARMU_EV_FAULT, ARMU_FAULT_UNDEFINED, 1, 1));
        assert_eq!((c.r[15], c.it), (0x1002, 4));
    }
    for code in [[0xbf08, 0xbd00, 0xdf01], [0xbf08, 0xf8d1, 0xf000]] {
        let m = it_engine(0x1000, &code);
        let mut r = [0; 16];
        r[15] = 0x1000;
        let (saved, psr) = it_compare(&m, r, 0x40000030, 4);
        assert_eq!((saved[15], psr), (0x1002, 0x40000830));
    }
    for code in [
        [0xbf08, 0x4770, 0xdf01, 0xdf02],
        [0xbf08, 0x4798, 0xdf01, 0xdf02],
        [0xbf08, 0xe000, 0xdf01, 0xdf02],
        [0xbf08, 0xbd00, 0xdf01, 0xdf02],
        [0xbf08, 0x469f, 0xdf01, 0xdf02],
        [0xbf08, 0xf8d1, 0xf000, 0xdf02],
    ] {
        let m = it_engine(0x1000, &code);
        m.map(0x3000, 4096, Prot::R | Prot::W).unwrap();
        m.write(0x3000, &0x1007u32.to_le_bytes()).unwrap();
        let mut r = [0; 16];
        r[1] = 0x3000;
        r[3] = 0x1007;
        r[13] = 0x3000;
        r[14] = 0x1007;
        r[15] = 0x1000;
        for flags in [0x40000030, 0x30] {
            it_compare(&m, r, flags, 2);
        }
        assert_eq!(m.jit_stats().insns, 4, "{code:x?}");
    }
}

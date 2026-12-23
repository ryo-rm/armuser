#[test]
fn same_run_exchange_redecodes_the_same_address() {
    let m = fixture();
    m.write(0x1000, &0xe3a02007u32.to_le_bytes()).unwrap();
    m.write(0x1004, &0xe12fff11u32.to_le_bytes()).unwrap();
    let mut cpu = m.new_a32_cpu().unwrap();
    cpu.r[15] = 0x1000;
    cpu.r[1] = 0x1001;
    assert_eq!(observed(&mut cpu, 3), Stop::Budget);
    assert_eq!((cpu.r[2], cpu.r[0], cpu.r[15]), (7, 7, 0x1002));
}

// The guest marks 0x2000 and then spins on B at 0x100c, so the spin is cached
// when the other thread changes the mapping.
fn spin_then_change(change: impl FnOnce(&Engine) + Send) -> RawEvent {
    extern crate std;
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 4096, Prot::R | Prot::X).unwrap();
    m.map(0x2000, 4096, Prot::R | Prot::W).unwrap();
    let code = [0xe3a01a02u32, 0xe3a00001, 0xe5810000, 0xeafffffe];
    m.write(0x1000, code.map(u32::to_le_bytes).as_flattened()).unwrap();
    let mut cpu = m.new_a32_cpu().unwrap();
    cpu.r[15] = 0x1000;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut mark = [0u8];
            while mark[0] == 0 {
                m.read(0x2000, &mut mark).unwrap();
            }
            change(&m);
        });
        cpu.run(0, 0).unwrap()
    })
}

#[test]
fn another_threads_code_write_replaces_a_cached_instruction() {
    let ev = spin_then_change(|m| m.write(0x100c, &0xef000009u32.to_le_bytes()).unwrap());
    assert_eq!((ev.kind, ev.code), (ARMU_EV_SYSCALL, 9));
}

#[test]
fn another_threads_protect_stops_a_cached_fetch() {
    let ev = spin_then_change(|m| assert_eq!(crate::memory::protect(m.raw(), 0x1000, 4096, ARMU_PROT_R), ARMU_OK));
    assert_eq!((ev.kind, ev.code), (ARMU_EV_FAULT, ARMU_FAULT_FETCH | ARMU_FAULT_PROT));
}

#[test]
fn another_threads_unmap_stops_a_cached_fetch() {
    let ev = spin_then_change(|m| m.unmap(0x1000, 4096).unwrap());
    assert_eq!((ev.kind, ev.code), (ARMU_EV_FAULT, ARMU_FAULT_FETCH));
}

#[test]
fn store_replaces_cached_branch_in_a_long_run() {
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 4096, Prot::R | Prot::W | Prot::X).unwrap();
    m.write(0x1000, &0xeaffffffu32.to_le_bytes()).unwrap();
    m.write(0x1004, &0xe5810000u32.to_le_bytes()).unwrap();
    m.write(0x1008, &0xeafffffcu32.to_le_bytes()).unwrap();
    let mut cpu = m.new_a32_cpu().unwrap();
    cpu.r[0] = 0xef000009;
    cpu.r[1] = 0x1000;
    cpu.r[15] = 0x1000;
    let ev = cpu.run(1024, ARMU_RUN_EXACT).unwrap();
    assert_eq!((ev.kind, ev.code, ev.ran), (ARMU_EV_SYSCALL, 9, 4));
}

#[test]
fn mixed_width_stops_match_exact_across_it_and_page_end() {
    let m = Engine::new_a32().unwrap();
    m.map(0x1000, 8192, Prot::R | Prot::X).unwrap();
    let code = [0x2000u16, 0x2800, 0xbf04, 0x3001, 0xf240, 0x0207, 0x4901, 0xbf00, 0xe7f6, 0, 42, 0];
    m.write(0x1ff8, code.map(u16::to_le_bytes).as_flattened()).unwrap();
    let mut fast = m.new_a32_cpu().unwrap();
    let mut exact = m.new_a32_cpu().unwrap();
    let mut r = [0; 16];
    r[15] = 0x1ff8;
    fast.restore(r, 0x30).unwrap();
    let cold = fast.run(1, 0).unwrap();
    assert_eq!((cold.kind, cold.ran, cold.reserved[0], fast.it), (ARMU_EV_YIELD, 4, 0x2000, 8));
    for n in 1..=64 {
        fast.restore(r, 0x30).unwrap();
        exact.restore(r, 0x30).unwrap();
        let ev = fast.run(n, 0).unwrap();
        assert_eq!((ev.kind, ev.code, ev.reserved[0]), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, u64::from(fast.r[15])));
        assert!((n..=n + 2048).contains(&ev.ran));
        let reference = exact.run(ev.ran, ARMU_RUN_EXACT).unwrap();
        assert_eq!((reference.kind, reference.ran), (ARMU_EV_YIELD, ev.ran));
        assert_eq!((fast.r, fast.cpsr(), fast.d, fast.fpscr()), (exact.r, exact.cpsr(), exact.d, exact.fpscr()));
    }
    assert_eq!((fast.r[1], fast.r[2]), (42, 7));
}

#[test]
fn store_over_next_instruction() {
    for (flags, ran, result) in [(0, 4, 1), (ARMU_RUN_EXACT, 2, 0)] {
        let m = Engine::new_a32().unwrap();
        m.map(0x1000, 4096, Prot::R | Prot::W | Prot::X).unwrap();
        let code = [0xe5810000u32, 0xe3a02001, 0xeafffffd];
        m.write(0x1000, code.map(u32::to_le_bytes).as_flattened()).unwrap();
        let mut c = m.new_a32_cpu().unwrap();
        c.r[15] = 0x1004;
        assert_eq!(observed(&mut c, 2), Stop::Budget);
        c.r[15] = 0x1000;
        c.r[0] = 0xef000009;
        c.r[1] = 0x1004;
        c.r[2] = 0;
        let ev = c.run(4, flags).unwrap();
        assert_eq!((ev.kind, ev.code, ev.insn, ev.reserved), (ARMU_EV_SYSCALL, 9, 0xef000009, [0x1004, 4, 0, 0]));
        assert_eq!((ev.ran, c.r[2]), (ran, result));
    }
}

#[test]
fn arm_loop_stops_match_exact_with_hint_and_literal_load() {
    let m = fixture();
    let code = [0xe320f000u32, 0xe59f1004, 0xe0900001, 0xeafffffb, 7];
    m.write(0x1000, code.map(u32::to_le_bytes).as_flattened()).unwrap();
    for n in 1..=64 {
        let mut fast = m.new_a32_cpu().unwrap();
        let mut exact = m.new_a32_cpu().unwrap();
        fast.r[15] = 0x1000;
        exact.r[15] = 0x1000;
        let ev = fast.run(n, 0).unwrap();
        assert_eq!((ev.kind, ev.code, ev.reserved[0]), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 0x1000));
        assert!((n..=n + 2048).contains(&ev.ran));
        let reference = exact.run(ev.ran, ARMU_RUN_EXACT).unwrap();
        assert_eq!((reference.kind, reference.ran), (ARMU_EV_YIELD, ev.ran));
        assert_eq!((fast.r, fast.cpsr(), fast.d, fast.fpscr()), (exact.r, exact.cpsr(), exact.d, exact.fpscr()));
    }
}

#[test]
fn fault_inside_it_keeps_instruction_and_state() {
    let m = fixture();
    let code = [0x2000u16, 0xbf08, 0x6801];
    m.write(0x1000, code.map(u16::to_le_bytes).as_flattened()).unwrap();
    for flags in [0, ARMU_RUN_EXACT] {
        let mut c = m.new_a32_cpu().unwrap();
        let mut r = c.r;
        r[15] = 0x1000;
        c.restore(r, 0x30).unwrap();
        let ev = c.run(3, flags).unwrap();
        assert_eq!((ev.kind, ev.ran, ev.insn, ev.addr, ev.size), (ARMU_EV_FAULT, 2, 0x6801, 0, 4));
        assert_eq!(ev.reserved, [0x1004, 2, 0, ARMU_FAULT_READ.into()]);
        assert_eq!((c.r[15], c.it), (0x1004, 8));
    }
}

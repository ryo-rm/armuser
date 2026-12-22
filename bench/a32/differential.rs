// The WASI harness runs this before timing. Compare every architectural
// stop, including budgets in the middle of a block, with a separate engine.
use super::{a32, Prot, ARM, CODE};
use armuser_core::ffi::{ARMU_EV_FAULT, ARMU_EV_SYSCALL, ARMU_RUN_EXACT};

fn pair(code: &[u8], mut r: [u32; 16], cpsr: u32, budgets: &[u64], expected: u32) {
    let make = |jit| {
        let e = a32::Engine::new_a32().unwrap();
        e.map(CODE, 8192, Prot::R | Prot::W | Prot::X).unwrap();
        e.map(0x20000, 8192, Prot::R | Prot::W).unwrap();
        e.write(CODE, code).unwrap();
        if jit {
            let mut config = armuser_core::JitConfig::default();
            config.threshold = 0;
            e.jit_enable(&config).unwrap();
        }
        e
    };
    let (a, b) = (make(false), make(true));
    let (mut x, mut y) = (a.new_a32_cpu().unwrap(), b.new_a32_cpu().unwrap());
    r[15] += CODE as u32;
    x.restore(r, cpsr).unwrap();
    y.restore(r, cpsr).unwrap();
    // Also exercise the vector helpers when an integer loop has already
    // installed a module for the same page.
    if code == ARM && matches!(r[15] - CODE as u32, 192 | 256) {
        // Seed the requested vector loop as a reachable branch target.
        let branch = (0x0a000000u32 | ((r[15] - CODE as u32 - 8) >> 2)).to_le_bytes();
        a.write(CODE, &branch).unwrap();
        b.write(CODE, &branch).unwrap();
        let mut start = r;
        start[15] = CODE as u32;
        y.restore(start, cpsr).unwrap();
        y.run(1, 0).unwrap();
        y.restore(r, cpsr).unwrap();
    }
    let before = b.jit_stats().entries;
    let mut last = 0;
    for &budget in budgets {
        let p = x.run(budget, ARMU_RUN_EXACT).unwrap();
        let q = y.run(budget, 0).unwrap();
        assert_eq!((p.kind, p.code, p.addr, p.size, p.insn, p.ran, p.reserved), (q.kind, q.code, q.addr, q.size, q.insn, q.ran, q.reserved));
        assert_eq!((x.r, x.cpsr(), x.d, x.fpscr(), x.tpidruro), (y.r, y.cpsr(), y.d, y.fpscr(), y.tpidruro));
        assert_eq!(x.event_text(), y.event_text());
        for addr in [CODE, 0x20000] {
            let (mut l, mut r) = ([0; 8192], [0; 8192]);
            a.read(addr, &mut l).unwrap();
            b.read(addr, &mut r).unwrap();
            assert!(l == r);
        }
        last = q.kind;
    }
    assert_eq!(last, expected);
    let entries = b.jit_stats().entries;
    assert!(entries > before, "{:x?} {:x?}", r, &code[..code.len().min(24)]);
    // Exact runs stay interpreted even with an installed runtime slot.
    y.restore(r, cpsr).unwrap();
    y.run(1, ARMU_RUN_EXACT).unwrap();
    assert_eq!(b.jit_stats().entries, entries);
}

fn words(code: &[u32]) -> Vec<u8> {
    code.iter().flat_map(|w| w.to_le_bytes()).collect()
}

// The same page contains fast integer and helper-heavy vector loops.
// Reaching the threshold anywhere in the latter must decline compilation.
fn heat() {
    for offset in [192, 256] {
        // An installed page can also turn helper-heavy after a branch.
        let e = a32::Engine::new_a32().unwrap();
        e.map(CODE, 4096, Prot::R | Prot::X).unwrap();
        e.write(CODE, ARM).unwrap();
        e.write(CODE, &(0x0a000000u32 | ((offset - 8) >> 2)).to_le_bytes()).unwrap();
        let mut config = armuser_core::JitConfig::default();
        config.threshold = 0;
        e.jit_enable(&config).unwrap();
        let mut cpu = e.new_a32_cpu().unwrap();
        let mut r = [0; 16];
        r[15] = CODE as u32;
        cpu.restore(r, 0x10).unwrap();
        cpu.run(1, 0).unwrap();
        r[3] = 100;
        r[15] += offset;
        cpu.restore(r, 0x10).unwrap();
        let ev = cpu.run(0, 0).unwrap();
        assert_eq!((ev.kind, ev.ran), (ARMU_EV_SYSCALL, 601));
        assert!((33..=36).contains(&e.jit_stats().insns));
        for threshold in 0..6 {
            let e = a32::Engine::new_a32().unwrap();
            e.map(CODE, 4096, Prot::R | Prot::X).unwrap();
            e.write(CODE, ARM).unwrap();
            let mut config = armuser_core::JitConfig::default();
            config.threshold = threshold;
            e.jit_enable(&config).unwrap();
            let mut cpu = e.new_a32_cpu().unwrap();
            let mut r = [0; 16];
            r[3] = 12;
            r[15] = CODE as u32 + offset;
            cpu.restore(r, 0x10).unwrap();
            let ev = cpu.run(0, 0).unwrap();
            assert_eq!((ev.kind, ev.ran), (ARMU_EV_SYSCALL, 73));
            let stats = e.jit_stats();
            assert_eq!((stats.entries, stats.insns), (0, 0));
        }
    }
}

// Warm a straight-line block, then repeatedly enter an unrelated
// Thumb loop at the second halfword of an unrequested word.
fn sparse() {
    let e = a32::Engine::new_a32().unwrap();
    e.map(CODE, 4096, Prot::R | Prot::X).unwrap();
    e.write(CODE, &words(&[0xe2800001;64])).unwrap();
    e.write(CODE+1026, &[1,0x30,0xfd,0xe7]).unwrap();
    let mut config=armuser_core::JitConfig::default();
    config.threshold=1;
    e.jit_enable(&config).unwrap();
    let mut cpu=e.new_a32_cpu().unwrap();
    let mut r=[0;16];
    r[15]=CODE as u32;
    cpu.restore(r,0x10).unwrap();
    cpu.run(64,0).unwrap();
    assert_eq!(e.jit_stats().entries,0);
    cpu.restore(r,0x10).unwrap();
    cpu.run(64,0).unwrap();
    assert_eq!(e.jit_stats().insns,64);
    r[15]+=1026;
    cpu.restore(r,0x30).unwrap();
    cpu.run(1024,0).unwrap();
    assert_eq!(cpu.r[0],512);
    assert!(e.jit_stats().insns>1000);
}

pub fn check() {
    sparse();
    heat();
    for i in 0..5 {
        let mut r = [0; 16];
        r[..6].copy_from_slice(&[0x7fffffff, 19, 0, 4, 0x20000, 0x21000]);
        r[15] = i * 64;
        let psr = if i == 2 { 0x30 } else { 0x10 };
        pair(ARM, r, psr, &[1; 25], ARMU_EV_SYSCALL);
        pair(ARM, r, psr, &[6, 6, 6, 6, 1], ARMU_EV_SYSCALL);
    }
    // Each condition consumes the flags of the preceding operation.
    let mut data = Vec::new();
    for cond in 0..15 {
        for op in 0..16 {
            let rn = if matches!(op, 13 | 15) { 0 } else { 1 };
            let rd = if (8..12).contains(&op) { 0 } else { 2 };
            data.push(cond << 28 | op << 21 | 1 << 20 | rn << 16 | rd << 12 | 3);
        }
    }
    data.push(0xef000000);
    for (a, b) in [(0, 0), (0x80000000, 1), (0x7fffffff, 1), (0xffffffff, 0xffffffff)] {
        let mut r = [0; 16];
        r[1] = a;
        r[3] = b;
        pair(&words(&data), r, 0x380f0010, &vec![1; data.len()], ARMU_EV_SYSCALL);
    }
    let mut shifts = vec![0xe3b02102, 0xe3b02401];
    for kind in 0..4 {
        for n in [0, 1, 17, 31] {
            shifts.push(0xe1b02003 | kind << 5 | n << 7);
        }
        shifts.push(0xe1b02113 | kind << 5);
    }
    shifts.push(0xef000000);
    for count in [0, 1, 31, 32, 33, 63, 64, 255, 256] {
        let mut r = [0; 16];
        r[1] = count;
        r[3] = 0x80000005;
        pair(&words(&shifts), r, 0x30000010, &vec![1; shifts.len()], ARMU_EV_SYSCALL);
    }
    // Every mask, with both initial Z values. Narrow MOV must preserve
    // flags inside IT. Split budgets exercise live ITSTATE on reentry.
    let mut it = Vec::<u16>::new();
    for mask in 1u16..16 {
        it.push(0xbf00 | mask);
        it.extend_from_slice(&[0x2001, 0x2100, 0x3201, 0x3302][..4 - mask.trailing_zeros() as usize]);
    }
    it.push(0xdf00);
    let code: Vec<_> = it.iter().flat_map(|h| h.to_le_bytes()).collect();
    for psr in [0x30, 0x40000030] {
        pair(&code, [0; 16], psr, &[it.len() as u64], ARMU_EV_SYSCALL);
        pair(&code, [0; 16], psr, &vec![1; it.len()], ARMU_EV_SYSCALL);
    }
    pair(&words(&[0x6808bf08, 0xdf00]), [0; 16], 0x40000030, &[2], ARMU_EV_FAULT);
    pair(&words(&[0x6808bf08, 0xdf00]), [0; 16], 0x30, &[3], ARMU_EV_SYSCALL);
    pair(&words(&[0xb100bf08]), [0; 16], 0x30, &[2], ARMU_EV_FAULT);
    for branch in [0xb100, 0xb900] {
        for value in [0, 1] {
            let mut r = [0; 16];
            r[0] = value;
            pair(&words(&[0x21010000 | branch, 0xdf00]), r, 0x30, &[3], ARMU_EV_SYSCALL);
        }
    }
    for table in [0xf000e8df, 0xf010e8df] {
        pair(&words(&[table, 0xdf000001]), [0; 16], 0x30, &[2], ARMU_EV_SYSCALL);
        pair(&words(&[table - 14]), [0; 16], 0x30, &[1], ARMU_EV_FAULT);
    }
    for fault in [0xe5910000, 0xe5810000, 0xe7f000f0, 0xe5d10000, 0xe5c10000, 0xe1d100b0, 0xe1c100b0] {
        for i in 0..6 {
            let mut code = [0xe2800001; 6];
            code[i] = fault;
            pair(&words(&code), [0; 16], 0x10, &[6], ARMU_EV_FAULT);
            pair(&words(&code), [0; 16], 0x10, &vec![1; i + 1], ARMU_EV_FAULT);
        }
    }
    // Forward links skip a fault. Exercise both sides of the condition,
    // then a direct branch and a budget boundary at the destination.
    for branch in [0xea000000, 0x1a000000, 0x0a000000] {
        let code = words(&[branch, 0xe2800001, 0xea000000, 0xe7f000f0, 0xef000001]);
        let steps = if branch == 0x0a000000 { 4 } else { 3 };
        pair(&code, [0; 16], 0x10, &vec![1; steps], ARMU_EV_SYSCALL);
        pair(&code, [0; 16], 0x10, &[6], ARMU_EV_SYSCALL);
    }
    let forward = words(&[0xde00e000, 0xdf012101]);
    pair(&forward, [0; 16], 0x30, &[1; 3], ARMU_EV_SYSCALL);
    pair(&forward, [0; 16], 0x30, &[6], ARMU_EV_SYSCALL);
    let mut r = [0; 16];
    // Post-increment, pre-decrement, shifted register, wrapping base,
    // unaligned crossing of two mapped pages, and a skipped bad access.
    r[0] = 0x87654321;
    r[1] = 0x20ffe;
    r[2] = 1;
    r[4] = 0xfffffff0;
    r[5] = 0x20010;
    let transfers = words(&[0xe4810004, 0xe5313004, 0xe7810102, 0xe7916102, 0xe7840005, 0x05978000, 0xef000000]);
    pair(&transfers, r, 0x10, &[1; 7], ARMU_EV_SYSCALL);
    pair(&transfers, r, 0x10, &[6, 1], ARMU_EV_SYSCALL);
    for addr in [0x21ffe, 0xfffffffe] {
        r[1] = addr;
        for insn in [0xe4810004, 0xe4910004] {
            pair(&words(&[insn]), r, 0x10, &[1], ARMU_EV_FAULT);
        }
    }
    r[0] = 0xef000009;
    r[1] = CODE as u32;
    pair(&words(&[0xe3a02001, 0xe5810000, 0xeafffffc]), r, 0x10, &[4], ARMU_EV_SYSCALL);
    // Signed and unsigned byte and halfword loads from the same bytes.
    r[0] = 0x89ab;
    r[1] = 0x20003;
    let narrow = words(&[0xe1c100b0, 0xe1d120f0, 0xe1d130b0, 0xe5c10002, 0xe1d140d2, 0xe5d15002, 0xef000001]);
    pair(&narrow, r, 0x10, &[1; 7], ARMU_EV_SYSCALL);
    pair(&narrow, r, 0x10, &[6, 1], ARMU_EV_SYSCALL);
    for store in [0xe5c10000, 0xe1c100b0] {
        r[1] = CODE as u32 + 4;
        pair(&words(&[store, 0xef000000]), r, 0x10, &[6], ARMU_EV_SYSCALL);
    }
    // MULS, MLA, MLS, signed and unsigned long products and accumulates.
    for (x, y) in [(0, 1), (0xffffffff, 0xffffffff), (0x80000000, 2), (7, 19)] {
        r[0] = x;
        r[1] = y;
        let products = words(&[0xe0120190, 0xe0232190, 0xe0643190, 0xe0965190, 0xe0f65190, 0xe0465190, 0xef000000]);
        pair(&products, r, 0x380f0010, &[1; 7], ARMU_EV_SYSCALL);
        pair(&products, r, 0x380f0010, &[6, 1], ARMU_EV_SYSCALL);
    }
    // PUSH and POP with a PC return, in ARM and Thumb.
    r[13] = 0x21800;
    r[14] = CODE as u32 + 8;
    let stack = words(&[0xe92d4003, 0xe8bd800c, 0xef000003]);
    pair(&stack, r, 0x10, &[1; 3], ARMU_EV_SYSCALL);
    pair(&stack, r, 0x10, &[6], ARMU_EV_SYSCALL);
    r[14] = CODE as u32 + 5;
    let stack = words(&[0xbd0cb503, 0xdf03]);
    pair(&stack, r, 0x30, &[1; 3], ARMU_EV_SYSCALL);
    pair(&stack, r, 0x30, &[6], ARMU_EV_SYSCALL);
    // LDMIA and STMIA. Make each of the six words the first fault.
    for pos in 0..6 {
        r[7] = 0x22000 - 4 * pos;
        for insn in [0xe8b7003f, 0xe8a7003f] {
            pair(&words(&[insn]), r, 0x10, &[1], ARMU_EV_FAULT);
            pair(&words(&[insn]), r, 0x10, &[6], ARMU_EV_FAULT);
        }
    }
    // BL and BLX (immediate, register and LR alias), then BX LR.
    for call in [0xeb000000, 0xfa000000, 0xe12fff30, 0xe12fff3e] {
        r[0] = CODE as u32 + 9;
        r[14] = r[0];
        let ret = if call == 0xeb000000 { 0xe12fff1e } else { 0x4770 };
        let code = words(&[call, 0xef000007, ret]);
        pair(&code, r, 0x10, &[1; 3], ARMU_EV_SYSCALL);
        pair(&code, r, 0x10, &[6], ARMU_EV_SYSCALL);
    }
    for pos in 0..6 {
        let mut code = [0xe2822001; 6];
        code[pos] = 0xe12fff30;
        r[0] = 2;
        pair(&words(&code), r, 0x10, &[6], ARMU_EV_FAULT);
        pair(&words(&code), r, 0x10, &vec![1; pos + 1], ARMU_EV_FAULT);
    }
    // BX to Thumb, IT EQ, MOV, BX back to ARM on the same page.
    r[0] = CODE as u32 + 9;
    r[1] = CODE as u32 + 4;
    pair(&words(&[0xe12fff10, 0xef000008, 0x2201bf08, 0x4708]), r, 0x40000010, &[1, 1, 1, 1, 1], ARMU_EV_SYSCALL);
    let mut code = vec![0; 4094];
    code.extend(words(&[0x0101f240, 0xdf01]));
    r[15] = 4094;
    pair(&code, r, 0x30, &[2], ARMU_EV_SYSCALL);
    println!("ARM compiled differential checks passed");
}

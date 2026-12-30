use super::*;
const CODE: u64 = GUEST_LO;
const TARGET: u64 = CODE + PAGE;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Engine {
    Native,
    Arm,
    FramedArm,
}

impl Engine {
    pub(super) fn select(self, p: &mut Proc) {
        match self {
            Self::FramedArm => {
                let mut mem = GuestMem::alloc_frames(GUEST_LO, p.size, p.h).unwrap();
                mem.arm_pages().unwrap();
                p.machine = Machine::new(&mut mem, 32, 0, None).unwrap();
                p.core = p.machine.core();
                p.th.core = p.core;
                p.mem = mem;
            }
            Self::Arm => {
                p.make_arm().unwrap();
            }
            Self::Native => {}
        }
    }

    fn prepare(self, p: &mut Proc) {
        self.select(p);
        assert!(p.mem.take(CODE, 2 * PAGE));
        if self == Self::FramedArm {
            p.mem.write(TARGET, &[0]).unwrap();
        }
        p.stack_lo = TARGET + PAGE;
        p.maps.push((CODE, TARGET + PAGE));
        p.mem.protect(CODE, TARGET, 7);
    }

    fn run(self, p: &Proc, pc: u64, mode: Mode) -> armuser_core::ffi::RawEvent {
        if self == Self::Native {
            p.core.set_pc(pc);
            p.core.set_x(0, TARGET);
        } else {
            p.core.update_arm(|s| {
                let mut regs = [0; 16];
                regs[0] = uint(TARGET);
                regs[15] = uint(pc);
                s.restore(regs, if mode == Mode::Thumb { 0x30 } else { 0x10 }).unwrap();
            });
        }
        p.core.run_for(crate::guest::Budget::Exact(1)).unwrap()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Arm,
    Thumb,
}

#[derive(Clone, Copy)]
struct Access {
    engine: Engine,
    rights: Option<u64>,
}

type Check<'a> = dyn FnMut(&'static str, bool, bool) + 'a;

impl Access {
    fn memory(&self, p: &mut Proc, check: &mut Check<'_>) {
        use armuser_core::ffi::ARMU_FAULT_WRITE;
        let bits = self.rights.unwrap_or(0);
        let arm = self.engine != Engine::Native;
        let framed = self.engine == Engine::FramedArm;
        let r = bits & if arm { 1 } else { 7 } != 0;
        let w = bits & 2 != 0;
        check("copy in", p.mem.read_u32(TARGET).is_some(), r);
        check("atomic", p.mem.load_u32(TARGET).is_some(), r && !framed);
        if framed {
            check("host write probe", p.mem.probe_write(TARGET).is_some(), w);
        }
        check("span", p.mem.with_span(TARGET, 4, |_| ()).is_some(), r);
        check("copy out", p.put(TARGET, &[0; 4]).is_some(), w);
        check("span mut", p.mem.with_span_mut(TARGET, 4, |_| ((), 0)).is_some(), w);
        if !arm {
            return;
        }
        for (op, size) in [(Exchange::Word, 4), (Exchange::Double, 8)] {
            let pc = u64::from(op.pc());
            let result = op.apply(p, [uint(CODE), uint(CODE), uint(TARGET)]);
            check(if size == 4 { "cas" } else { "cas64" }, result.is_ok(), r && w);
            if let Err(Failure::Fault(e)) = result {
                assert_eq!((e.addr, e.reserved[0], e.reserved[3], e.size), (TARGET, pc, ARMU_FAULT_WRITE.into(), size));
            }
            if size == 8 {
                for (a, b) in [(TARGET, CODE), (CODE, TARGET)] {
                    let result = op.apply(p, [uint(a), uint(b), uint(CODE)]);
                    check("cas64 input", result.is_ok(), r);
                    if let Err(Failure::Fault(e)) = result {
                        assert_eq!((e.addr, e.reserved[0], e.reserved[3], e.size), (TARGET, pc, ARMU_FAULT_READ.into(), size));
                    }
                }
            }
        }
    }

    fn data(&self, p: &mut Proc, check: &mut Check<'_>) {
        use armuser_core::ffi::*;
        let arm = self.engine != Engine::Native;
        let bits = self.rights.unwrap_or(0);
        for (name, word, need) in [
            ("load", if arm { 0xe5901000u32 } else { 0xb9400001 }, 1),
            ("store", if arm { 0xe5801000 } else { 0xb9000001 }, 2),
            ("exclusive load", if arm { 0xe1901f9f } else { 0x885f7c01 }, 1),
            ("exclusive store", if arm { 0xe1802f91 } else { 0x88027c01 }, 2),
        ] {
            p.mem.write(CODE, &word.to_le_bytes()).unwrap();
            p.core.invalidate(CODE, 4);
            let e = self.engine.run(p, CODE, Mode::Arm);
            check(name, e.kind == ARMU_EV_YIELD, !arm || bits & need != 0);
            if arm && bits & need == 0 {
                let access = if need == 1 { ARMU_FAULT_READ } else { ARMU_FAULT_WRITE };
                assert_eq!((e.addr, e.ran, e.size, e.code), (TARGET, 0, 4, access | ARMU_FAULT_PROT));
            }
        }
    }

    fn fetch(&self, p: &mut Proc, check: &mut Check<'_>) {
        use armuser_core::ffi::*;
        let arm = self.engine != Engine::Native;
        let bits = self.rights.unwrap_or(0);
        for (name, pc, mode, word) in [
            ("fetch", TARGET, Mode::Arm, if arm { 0xe1a00000u32 } else { 0xd503201f }),
            ("thumb", TARGET, Mode::Thumb, 0xbf00),
            ("cross", TARGET - 2, Mode::Thumb, 0x0101f240),
        ] {
            if mode == Mode::Thumb && !arm {
                continue;
            }
            if self.rights.is_some() {
                p.mem.write(pc, &word.to_le_bytes()).unwrap();
            } else if pc < TARGET {
                p.mem.write(pc, &word.to_le_bytes()[..2]).unwrap();
            }
            p.core.invalidate(pc, 4);
            let e = self.engine.run(p, pc, mode);
            check(name, e.code & ARMU_FAULT_KIND_MASK != ARMU_FAULT_FETCH || e.kind != ARMU_EV_FAULT, !arm || bits & 4 != 0);
            if arm && bits & 4 == 0 && e.kind == ARMU_EV_FAULT && e.code & ARMU_FAULT_KIND_MASK == ARMU_FAULT_FETCH {
                assert_eq!((e.addr, e.reserved[0], e.size, e.ran), (TARGET, pc, if mode == Mode::Thumb { 2 } else { 4 }, 0));
            }
        }
    }
}

pub(super) fn check_all() {
    let h = host::Shared::new(Default::default());
    let mut failures = Vec::new();
    for engine in [Engine::Native, Engine::Arm, Engine::FramedArm] {
        let mut p = Proc::bare(h.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        engine.prepare(&mut p);
        for rights in (0..8).map(Some).chain([None]) {
            if let Some(bits) = rights {
                assert!(matches!(p.mprotect([TARGET, PAGE, bits, 0, 0, 0]), Ok(0)));
            } else {
                assert_eq!(p.sys_munmap(TARGET, PAGE), 0);
            }
            let mut check = |name, ok, expected| {
                if ok != expected {
                    failures.push((engine, rights, name, ok));
                }
            };
            let access = Access { engine, rights };
            access.memory(&mut p, &mut check);
            access.data(&mut p, &mut check);
            access.fetch(&mut p, &mut check);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

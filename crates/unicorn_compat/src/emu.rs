// uc_emu_start: armu_cpu_run in a loop, with the hooks called between the runs.
use crate::consts::*;
use crate::hooks::{CpReg, Hook};
use crate::machine::Machine;
use crate::regions::Regions;
use crate::regs;
use armuser_core::ffi::*;
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Instant;

// uc_engine
pub struct Uc {
    pub m: Machine,
    pub regions: RefCell<Regions>,
    pub hooks: RefCell<Vec<Hook>>,
    pub walks: Cell<u32>, // walks of the hook list in progress
    pub next_hook: Cell<usize>,
    pub in_hook: Cell<bool>, // inside a memory hook, where the core forbids writes to the state and the map (mem.h)
    pub running: AtomicBool,
    pub stop: AtomicBool,
    pub errno: Cell<u32>,
    pub timeout: Cell<u64>, // of the last uc_emu_start
    pub timed_out: Cell<bool>,
    pub cpu_model: Cell<i32>,
    pub use_exits: Cell<bool>,
    pub exits: RefCell<Vec<u64>>,
    until: Cell<u64>,
    // The address execution reaches by falling through from the instructions already run, if it does. A block of the core that begins there continues
    // a translation block of Unicorn, so UC_HOOK_BLOCK does not report it. A write of pc clears it.
    pub falls_to: Cell<Option<u64>>,
}

// What a uc_emu_start has done so far.
#[derive(Default)]
struct Progress {
    executed: u64,
    // The pc of an instruction to run without ARMU_RUN_TRAP_SYSREG: its hooks have seen it and did not skip it.
    untrapped: Option<u64>,
    // The block the core has reported and not finished: the pc it continues at and its end. The core reports no block while execution stays in it
    // (also across runs and after a fault), and reports one at any other pc.
    block: Option<(u64, u64)>,
    // The pc of an instruction the code hooks have seen and that has not yet run.
    code_at: Option<u64>,
}

impl Progress {
    // Execution stopped before the instruction at `at`: inside the reported block, or outside it.
    fn stopped_at(&mut self, at: u64) {
        self.block = self.block.filter(|b| b.0 <= at && at < b.1).map(|b| (at, b.1));
    }
    // The instruction at `at` has run or was skipped. A block that begins right after it continues the translation block.
    fn ran_one(&mut self, uc: &Uc, at: u64) {
        let next = at.wrapping_add(4);
        self.executed += 1;
        (self.code_at, self.untrapped) = (None, None);
        self.stopped_at(at);
        self.stopped_at(next);
        uc.falls_to.set((uc.m.pc() == next).then_some(next));
    }
}

// With a timeout and no other reason to return to the loop, a run is cut into slices of this many instructions and the clock read between them.
const SLICE: u64 = 1 << 16;

// The instructions after which Unicorn begins a new translation block: branches, exception generation, isb, and msr of a register other than NZCV.
fn ends_translation_block(w: u32) -> bool {
    w & 0x7c00_0000 == 0x1400_0000 // b, bl
        || w & 0xff00_0000 == 0x5400_0000 // b.cond
        || w & 0x7e00_0000 == 0x3400_0000 // cbz, cbnz
        || w & 0x7e00_0000 == 0x3600_0000 // tbz, tbnz
        || w & 0xfe00_0000 == 0xd600_0000 // br, blr, ret
        || w & 0xff00_0000 == 0xd400_0000 // svc, hvc, smc, brk, hlt
        || w & 0xffff_f0ff == 0xd503_30df // isb
        || (w & 0xfff0_0000 == 0xd510_0000 && w & 0xffff_ffe0 != 0xd51b_4200) // msr, except NZCV
}

fn untagged(addr: u64) -> u64 {
    // data accesses ignore the top byte of an address with bit 55 clear (cpu.h)
    if addr & (1 << 55) == 0 {
        addr & 0x00ff_ffff_ffff_ffff
    } else {
        addr
    }
}

impl Uc {
    pub fn new() -> Result<Uc, i32> {
        Ok(Uc {
            m: Machine::new()?,
            regions: RefCell::default(),
            hooks: RefCell::default(),
            walks: Cell::new(0),
            next_hook: Cell::new(1),
            in_hook: Cell::new(false),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            errno: Cell::new(UC_ERR_OK),
            timeout: Cell::new(0),
            timed_out: Cell::new(false),
            cpu_model: Cell::new(UC_CPU_ARM64_A72),
            use_exits: Cell::new(false),
            exits: RefCell::default(),
            until: Cell::new(0),
            falls_to: Cell::new(None),
        })
    }

    // The memory hook of the core (mem.h): the hooks of valid accesses.
    pub fn hooked(&self, kind: u32, addr: u64, size: u32, value: u64) {
        let value = if size < 8 { value & ((1u64 << (8 * size)) - 1) } else { value } as i64;
        let was = self.in_hook.replace(true);
        if kind == ARMU_MEM_HOOK_READ {
            self.call_mem(UC_HOOK_MEM_READ, UC_MEM_READ, addr, size, 0);
            self.call_mem(UC_HOOK_MEM_READ_AFTER, UC_MEM_READ_AFTER, addr, size, value);
        } else {
            self.call_mem(UC_HOOK_MEM_WRITE, UC_MEM_WRITE, addr, size, value);
        }
        self.in_hook.set(was);
    }

    fn is_exit(&self, pc: u64) -> bool {
        if self.use_exits.get() {
            self.exits.borrow().contains(&pc)
        } else {
            pc == self.until.get()
        }
    }
    fn allows(&self, addr: u64, size: u32, perms: u32) -> bool {
        self.regions.borrow().allows(addr, addr.saturating_add(size.max(1) as u64 - 1), perms)
    }
    fn word(&self, addr: u64) -> Option<u32> {
        let mut b = [0u8; 4];
        (self.m.read(addr, &mut b) == ARMU_OK).then(|| u32::from_le_bytes(b))
    }

    pub fn emu_start(&self, begin: u64, until: u64, timeout: u64, count: u64) -> u32 {
        if self.in_hook.get() {
            return UC_ERR_ARG;
        }
        // Only this thread sets running. stop is cleared before running is published, so a uc_emu_stop that sees this emulation running is kept.
        if self.running.load(SeqCst) {
            return UC_ERR_RESOURCE;
        }
        self.stop.store(false, SeqCst);
        self.running.store(true, SeqCst);
        self.timed_out.set(false);
        self.timeout.set(timeout);
        self.until.set(until);
        self.m.state_mut(|s| s.pc = begin);
        self.falls_to.set(None);
        let err = if !self.use_exits.get() && self.m.set_breakpoints(&[until]) != ARMU_OK { UC_ERR_NOMEM } else { self.run(timeout, count) };
        self.running.store(false, SeqCst);
        self.errno.set(err);
        err
    }

    pub fn emu_stop(&self) {
        if self.running.load(SeqCst) {
            self.stop.store(true, SeqCst);
            // A request that reaches the cpu after its run has ended stays pending and ends a later run early: the loop ignores a stop it did not ask for.
            self.m.request_stop();
        }
    }

    fn run(&self, timeout: u64, count: u64) -> u32 {
        let start = Instant::now();
        let mut p = Progress::default();
        loop {
            if self.stop.load(SeqCst) || (count != 0 && p.executed >= count) {
                return UC_ERR_OK;
            }
            if timeout != 0 && start.elapsed().as_micros() >= timeout as u128 {
                self.timed_out.set(true);
                return UC_ERR_OK;
            }
            let types = self.hook_types();
            let pc = self.m.pc();
            let untrap = p.untrapped == Some(pc);
            // armu_event does not say how many instructions a run executed before an event, so a count with hooks is kept by stepping.
            let step = untrap || types & UC_HOOK_CODE != 0 || (count != 0 && types != 0);
            let mut flags = ARMU_RUN_EXACT;
            if types & UC_HOOK_BLOCK != 0 {
                flags |= ARMU_RUN_BLOCK_EVENTS;
            }
            if types & UC_HOOK_MEM_WATCHED != 0 {
                flags |= ARMU_RUN_MEM_HOOK;
            }
            if types & UC_HOOK_INSN != 0 && !untrap {
                flags |= ARMU_RUN_TRAP_SYSREG;
            }
            // The block hooks come before the code hook of the first instruction of a block: when the core is about to report a block, wait for it.
            if flags & ARMU_RUN_BLOCK_EVENTS == 0 {
                p.block = None;
            }
            let block_due = flags & ARMU_RUN_BLOCK_EVENTS != 0 && p.block.map(|b| b.0) != Some(pc);
            if types & UC_HOOK_CODE != 0 && !block_due && p.code_at != Some(pc) {
                if self.is_exit(pc) {
                    return UC_ERR_OK;
                }
                if self.allows(pc, 4, UC_PROT_EXEC) {
                    p.code_at = Some(pc);
                    self.call_code(UC_HOOK_CODE, pc, 4);
                    if self.stop.load(SeqCst) || self.m.pc() != pc {
                        p.code_at = None;
                        continue;
                    }
                }
            }
            // With block events the loop returns here at every branch, so the clock needs no slices.
            let sliced = timeout != 0 && flags & ARMU_RUN_BLOCK_EVENTS == 0;
            let budget = if step {
                1
            } else if count != 0 {
                if sliced {
                    (count - p.executed).min(SLICE)
                } else {
                    count - p.executed
                }
            } else if sliced {
                SLICE
            } else {
                0
            };
            let ev = match self.m.run(budget, flags) {
                Ok(ev) => ev,
                Err(ARMU_ERR_NOMEM) => return UC_ERR_NOMEM,
                Err(_) => return UC_ERR_ARG,
            };
            match ev.kind {
                ARMU_EV_BREAKPOINT => return UC_ERR_OK,
                ARMU_EV_YIELD => {
                    if ev.code == ARMU_YIELD_BUDGET {
                        if step {
                            p.ran_one(self, pc);
                        } else {
                            p.executed += budget;
                        }
                    }
                }
                ARMU_EV_BLOCK => {
                    let a = ev.addr;
                    p.block = Some((a, a.wrapping_add(ev.size as u64)));
                    let continues =
                        self.falls_to.get() == Some(a) && a & 0xfff != 0 && self.word(a.wrapping_sub(4)).is_some_and(|w| !ends_translation_block(w));
                    self.falls_to.set(Some(a.wrapping_add(ev.size as u64)));
                    if !continues {
                        self.call_code(UC_HOOK_BLOCK, a, ev.size);
                    }
                }
                ARMU_EV_SYSCALL => {
                    let svc = self.m.pc().wrapping_sub(4);
                    p.ran_one(self, svc);
                    if !self.call_intr(UC_HOOK_INTR, svc, INTNO_SVC) {
                        return UC_ERR_EXCEPTION;
                    }
                }
                ARMU_EV_FAULT => {
                    let pc = self.m.pc();
                    p.stopped_at(pc);
                    let prot = ev.code & ARMU_FAULT_PROT != 0;
                    match ev.code & ARMU_FAULT_KIND_MASK {
                        kind @ (ARMU_FAULT_FETCH | ARMU_FAULT_READ | ARMU_FAULT_WRITE) => {
                            let (perm, unmapped, protected) = match kind {
                                ARMU_FAULT_FETCH => (
                                    UC_PROT_EXEC,
                                    (UC_HOOK_MEM_FETCH_UNMAPPED, UC_MEM_FETCH_UNMAPPED, UC_ERR_FETCH_UNMAPPED),
                                    (UC_HOOK_MEM_FETCH_PROT, UC_MEM_FETCH_PROT, UC_ERR_FETCH_PROT),
                                ),
                                ARMU_FAULT_READ => (
                                    UC_PROT_READ,
                                    (UC_HOOK_MEM_READ_UNMAPPED, UC_MEM_READ_UNMAPPED, UC_ERR_READ_UNMAPPED),
                                    (UC_HOOK_MEM_READ_PROT, UC_MEM_READ_PROT, UC_ERR_READ_PROT),
                                ),
                                _ => (
                                    UC_PROT_WRITE,
                                    (UC_HOOK_MEM_WRITE_UNMAPPED, UC_MEM_WRITE_UNMAPPED, UC_ERR_WRITE_UNMAPPED),
                                    (UC_HOOK_MEM_WRITE_PROT, UC_MEM_WRITE_PROT, UC_ERR_WRITE_PROT),
                                ),
                            };
                            let (hook, mem_type, err) = if prot { protected } else { unmapped };
                            if !self.call_event_mem(hook, mem_type, ev.addr, ev.size) {
                                return err;
                            }
                            // The hook may have moved pc; a fetch must succeed where execution resumes.
                            let fixed = if kind == ARMU_FAULT_FETCH {
                                self.allows(self.m.pc(), 4, perm)
                            } else {
                                self.allows(untagged(ev.addr), ev.size, perm)
                            };
                            if !fixed {
                                return err;
                            }
                        }
                        ARMU_FAULT_SYSREG if flags & ARMU_RUN_TRAP_SYSREG != 0 => {
                            let w = ev.insn;
                            let (read, op0, rt) = (w & (1 << 21) != 0, (w >> 19) & 3, w & 31);
                            // In Unicorn the instruction does not end the translation block, so the block the core begins after it continues one.
                            self.falls_to.set(Some(pc));
                            // Hints, barriers and msr of a PSTATE field (op0 = 0) have no hook.
                            if w & 0xffc0_0000 != 0xd500_0000 || op0 == 0 {
                                p.untrapped = Some(pc);
                                continue;
                            }
                            let insn = match (read, op0 == 1) {
                                (true, false) => UC_ARM64_INS_MRS,
                                (false, false) => UC_ARM64_INS_MSR,
                                (false, true) => UC_ARM64_INS_SYS,
                                (true, true) => UC_ARM64_INS_SYSL,
                            };
                            let val = if read || rt == 31 { 0 } else { self.m.state(|s| s.x[rt as usize]) };
                            let cp = CpReg { crn: (w >> 12) & 15, crm: (w >> 8) & 15, op0, op1: (w >> 16) & 7, op2: (w >> 5) & 7, val };
                            if !self.call_sys(UC_HOOK_INSN, pc, insn, regs::id_of_rt(rt), &cp) {
                                p.untrapped = Some(pc);
                            } else if self.m.pc() == pc {
                                self.m.state_mut(|s| s.pc = pc.wrapping_add(4));
                                p.ran_one(self, pc);
                                p.block = None; // the core sees a pc it did not reach itself and reports a block there
                            }
                        }
                        ARMU_FAULT_UNDEFINED | ARMU_FAULT_SYSREG => {
                            if !self.call_invalid(UC_HOOK_INSN_INVALID, pc) {
                                return UC_ERR_INSN_INVALID;
                            }
                        }
                        kind @ (ARMU_FAULT_BRK | ARMU_FAULT_ALIGN) => {
                            let intno = if kind == ARMU_FAULT_BRK { INTNO_BRK } else { INTNO_DATA_ABORT };
                            if !self.call_intr(UC_HOOK_INTR, pc, intno) {
                                return UC_ERR_EXCEPTION;
                            }
                        }
                        _ => return UC_ERR_EXCEPTION,
                    }
                }
                _ => return UC_ERR_EXCEPTION,
            }
        }
    }
}

// The memory hook registered with the core; user is the Uc.
#[allow(unsafe_code)]
pub unsafe extern "C" fn hook(user: *mut c_void, _c: *mut RawCpu, kind: u32, addr: u64, size: u32, value: u64) {
    (*(user as *const Uc)).hooked(kind, addr, size, value);
}

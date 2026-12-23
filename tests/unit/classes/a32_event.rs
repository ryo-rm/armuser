// Project the engine event onto the recording's classification. A fault must
// leave the current instruction unretired, even in a one-instruction run.
fn observed(cpu: &mut GuestCpu<'_>, budget: u64) -> Stop {
    let ev = cpu.run(budget, if cfg!(armuser_a32_replay) { 0 } else { ARMU_RUN_EXACT }).unwrap();
    match ev.kind {
        ARMU_EV_YIELD if ev.code == ARMU_YIELD_BUDGET => {
            assert_eq!(ev.ran, budget);
            Stop::Budget
        }
        ARMU_EV_SYSCALL => {
            assert!(ev.ran > 0);
            Stop::Svc(ev.code)
        }
        ARMU_EV_FAULT => {
            assert!(ev.ran < budget);
            assert_eq!(ev.reserved[0], u64::from(cpu.r[15]));
            if ev.code == ARMU_FAULT_BRK {
                return Stop::Breakpoint;
            }
            if ev.code == ARMU_FAULT_SYSREG {
                return Stop::Counter;
            }
            if ev.code == ARMU_FAULT_UNDEFINED {
                return match ev.reserved[2] {
                    0 => Stop::Undefined,
                    1 => Stop::Unpredictable,
                    2 => Stop::Unsupported,
                    _ => panic!("unexpected reason"),
                };
            }
            let access = match ev.reserved[3] as u32 {
                ARMU_FAULT_READ => Access::Read,
                ARMU_FAULT_WRITE => Access::Write,
                ARMU_FAULT_FETCH => Access::Fetch,
                _ => panic!("unexpected access"),
            };
            let cause = if ev.code == ARMU_FAULT_ALIGN {
                Cause::Alignment
            } else if ev.code & ARMU_FAULT_PROT != 0 {
                Cause::Permission
            } else {
                Cause::Translation
            };
            Stop::Fault { address: ev.addr as u32, access, cause }
        }
        _ => panic!("unexpected event {}", ev.kind),
    }
}

#![forbid(unsafe_code)]

use super::*;

pub(super) type TestResult<T = ()> = Result<T, std::boxed::Box<dyn std::error::Error + Send + Sync>>;

// A fault leaves the current instruction unretired, even in a single step.
pub(super) fn observed(cpu: &mut GuestCpu<'_>, budget: u64) -> TestResult<Stop> {
    let ev = cpu.run(budget, if cfg!(armuser_a32_replay) { 0 } else { ARMU_RUN_EXACT })?;
    match ev.kind {
        ARMU_EV_YIELD if ev.code == ARMU_YIELD_BUDGET => {
            assert_eq!(ev.ran, budget);
            Ok(Stop::Budget)
        }
        ARMU_EV_SYSCALL => {
            assert!(ev.ran > 0);
            Ok(Stop::Svc(ev.code))
        }
        ARMU_EV_FAULT => {
            assert!(ev.ran < budget);
            assert_eq!(ev.reserved[0], u64::from(cpu.r[15]));
            fault(&ev)
        }
        _ => Err(std::format!("unexpected event {}", ev.kind).into()),
    }
}

fn fault(ev: &RawEvent) -> TestResult<Stop> {
    match ev.code {
        ARMU_FAULT_BRK => return Ok(Stop::Breakpoint),
        ARMU_FAULT_SYSREG => return Ok(Stop::Counter),
        ARMU_FAULT_UNDEFINED => {
            return match ev.reserved[2] {
                0 => Ok(Stop::Undefined),
                1 => Ok(Stop::Unpredictable),
                2 => Ok(Stop::Unsupported),
                _ => Err("unexpected reason".into()),
            }
        }
        _ => {}
    }
    let access = match u32::try_from(ev.reserved[3] & 0xffff_ffff)? {
        ARMU_FAULT_READ => Access::Read,
        ARMU_FAULT_WRITE => Access::Write,
        ARMU_FAULT_FETCH => Access::Fetch,
        _ => return Err("unexpected access".into()),
    };
    let cause = if ev.code == ARMU_FAULT_ALIGN {
        Cause::Alignment
    } else if ev.code & ARMU_FAULT_PROT != 0 {
        Cause::Permission
    } else {
        Cause::Translation
    };
    Ok(Stop::Fault { address: u32::try_from(ev.addr & 0xffff_ffff)?, access, cause })
}

#![forbid(unsafe_code)]

use super::*;

fn setting(p: &Proc, addr: u64) -> Result<[i64; 4], Halt> {
    let raw = crate::abi!(p, return p.arm_timer_pair(addr).map_err(Halt::from), p.mem.read_array::<32>(addr)).ok_or(Errno::EFAULT)?;
    let mut words = [0; 4];
    for (word, bytes) in words.iter_mut().zip(raw.as_chunks::<8>().0) {
        *word = i64::from_le_bytes(*bytes);
    }
    Ok(words)
}

fn arm(p: &Proc, clock: i32, flags: SetFlags, setting: Setting) -> Result<Alarm, Halt> {
    let now = p.h.now(Clock::Monotonic)?;
    setting.arm(flags.basis(clock, p.h.state().start_ns.get()), now, || p.h.now(Clock::Realtime))
}

fn put_spec(p: &mut Proc, addr: u64, spec: &[u8; 32]) -> Answer {
    crate::wire!(p, Time32, p.put_arm_timer_pair(addr, spec), p.put(addr, spec)).ok_or(Errno::EFAULT)?;
    Ok(0)
}

pub(crate) fn timerfd_create(p: &mut Proc, args: Args) -> Answer {
    let CreateFd { clock, flags } = CreateFd::parse(args)?;
    Proc::check_arg("timerfd_create", "clock", u64::from(clock.cast_unsigned()))?;
    Proc::check_arg("timerfd_create", "flags", u64::from(flags.bits()))?;
    if !p.charge(COST) {
        return Err(Errno::ENOMEM.into());
    }
    let mut f = File::new(p.h, -1, 2 | (flags.bits() & CreateFlags::NONBLOCK.bits()));
    p.h.state().timerfds.set(p.h.state().timerfds.get().saturating_add(1));
    f.special = Some(Special::Timer(TimerFd {
        clock,
        alarm: Cell::new(Alarm::Off),
        readers: Default::default(),
        ticks: Cell::new(0),
        fired: Cell::new(0),
        cancel: Cell::new(false),
        canceled: Cell::new(false),
    }));
    // On installation failure the last reference drops and Kind::close releases the charge.
    p.install(Rc::new(f), flags.contains(CreateFlags::CLOEXEC), 0)
}

fn timerfd(p: &Proc, fd: i32) -> Result<&TimerFd, Errno> {
    let f = p.file(u64::from(fd.cast_unsigned())).ok_or(Errno::EBADF)?;
    timer_of(f).ok_or(Errno::EINVAL)
}

pub(crate) fn timerfd_settime(p: &mut Proc, args: Args) -> Answer {
    let q = Set::descriptor(args);
    let words = setting(p, q.new)?;
    let flags = q.flags?;
    let setting = Setting::parse(words)?;
    let t = timerfd(p, q.id)?;
    let alarm = arm(p, t.clock, flags, setting)?;
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    t.settle(p.h, now);
    let before = t.alarm.replace(alarm).spec(now);
    t.ticks.set(0);
    t.cancel.set(flags.contains(SetFlags::CANCEL) && alarm.wall().is_some());
    t.canceled.set(false);
    // The setting survives a fault writing the previous one.
    if q.old != 0 {
        return put_spec(p, q.old, &before);
    }
    Ok(0)
}

pub(crate) fn timerfd_gettime(p: &mut Proc, [fd, addr, ..]: Args) -> Answer {
    let t = timerfd(p, int(fd))?;
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    t.settle(p.h, now);
    let bytes = t.alarm.get().spec(now);
    put_spec(p, addr, &bytes)
}

fn notification(p: &Proc, addr: u64) -> Result<Notify, Errno> {
    let raw = crate::abi!(p, p.arm_sigevent(addr), p.mem.read_array::<64>(addr)).ok_or(Errno::EFAULT)?;
    let notify = Notify::parse(&raw)?;
    if let Notify::Signal { tid: Some(tid), .. } = notify {
        if !p.each_thread().any(|t| t.tid == tid) {
            return Err(Errno::EINVAL);
        }
    }
    Ok(notify)
}

pub(crate) fn timer_create(p: &mut Proc, [clock, sevp, idp, ..]: Args) -> Answer {
    let clock = match clock_id(clock) {
        ClockId::Table(id @ (0 | 1 | 7 | 8 | 9 | 11)) => id,
        ClockId::Table(4..=6) => return Err(Errno::EOPNOTSUPP.into()),
        ClockId::Table(2 | 3) | ClockId::Cpu { .. } => return Err(p.limit_halt("timer_create", "with a clock of CPU time", "")),
        ClockId::None | ClockId::Table(_) => return Err(Errno::EINVAL.into()),
    };
    Proc::check_arg("timer_create", "clock", clock)?;
    let notify = (sevp != 0).then(|| notification(p, sevp)).transpose()?;
    if p.timers.list.len() >= MAX_TIMERS {
        return Err(p.limit_halt("timer_create", "more timers than the layer keeps for one process", ""));
    }
    install(p, int(clock), notify, idp)
}

fn install(p: &mut Proc, clock: i32, notify: Option<Notify>, idp: u64) -> Answer {
    let alarm_signal = Signo::new(SIGALRM).ok_or(Errno::EINVAL)?;
    if !p.charge(COST) {
        return Err(Errno::ENOMEM.into());
    }
    let mut id = p.timers.next_id;
    while p.timers.list.iter().any(|t| t.id == id) {
        id = id.wrapping_add(1) & i32::MAX;
    }
    // Even an inaccessible output consumes an ID, but no timer charge.
    p.timers.next_id = id.wrapping_add(1) & i32::MAX;
    if p.put(idp, &id.to_le_bytes()).is_none() {
        p.h.state().release(COST);
        return Err(Errno::EFAULT.into());
    }
    let notify = notify.unwrap_or(Notify::Signal { sig: alarm_signal, value: u64::from(id.cast_unsigned()), tid: None });
    if let Notify::Signal { tid: Some(tid), .. } = notify {
        let count = p.timers.targets.entry(tid).or_default();
        *count = count.saturating_add(1);
    }
    p.timers.list.push(Posix { id, clock, alarm: Alarm::Off, notify, queued: false, overrun: 0, last: 0 });
    Ok(0)
}

// Pending expirations are observable even when the subsequent ID lookup fails.
fn current(p: &mut Proc, id: i32) -> Result<(usize, Posix), Errno> {
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    fire(&mut [&mut *p], now);
    p.timers.list.iter().copied().enumerate().find(|(_, t)| t.id == id).ok_or(Errno::EINVAL)
}

pub(crate) fn timer_settime(p: &mut Proc, args: Args) -> Answer {
    let q = Set::posix(args)?;
    let setting = Setting::parse(setting(p, q.new)?)?;
    let (i, mut t) = current(p, q.id)?;
    let alarm = arm(p, t.clock, q.flags?, setting)?;
    let before = t.alarm.spec(p.h.clock(ARMU_HOST_CLOCK_MONOTONIC));
    unqueue(p, &mut t);
    t.alarm = alarm;
    t.overrun = 0;
    t.last = 0;
    if let Some(slot) = p.timers.list.get_mut(i) {
        *slot = t;
    }
    if q.old != 0 {
        return put_spec(p, q.old, &before);
    }
    Ok(0)
}

pub(crate) fn timer_gettime(p: &mut Proc, [id, addr, ..]: Args) -> Answer {
    let (_, t) = current(p, int(id))?;
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    put_spec(p, addr, &t.alarm.spec(now))
}

pub(crate) fn timer_getoverrun(p: &mut Proc, [id, ..]: Args) -> Answer {
    let (i, mut t) = current(p, int(id))?;
    settle_signal(p, &mut t);
    if let Some(slot) = p.timers.list.get_mut(i) {
        *slot = t;
    }
    Ok(u64::from(t.last.cast_unsigned()))
}

pub(crate) fn timer_delete(p: &mut Proc, [id, ..]: Args) -> Answer {
    let id = int(id);
    let i = p.timers.list.iter().position(|t| t.id == id).ok_or(Errno::EINVAL)?;
    let mut t = p.timers.list.get(i).copied().ok_or(Errno::EINVAL)?;
    unqueue(p, &mut t);
    p.timers.list.remove(i);
    if let Notify::Signal { tid: Some(tid), .. } = t.notify {
        if let Some(count) = p.timers.targets.get_mut(&tid) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                p.timers.targets.remove(&tid);
            }
        }
    }
    p.h.state().release(COST);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, HostState, Shared};
    use crate::{GUEST_LO, PAGE};
    use armuser_linux_logic::timers::Deadline;

    fn process(test: impl FnOnce(&mut Proc)) {
        extern "C" fn clock(_: *mut core::ffi::c_void, _: i32) -> i64 {
            10
        }
        let state = Shared::new(HostState { table: ArmuHost { clock: Some(clock), ..Default::default() }, ..Default::default() });
        let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        test(&mut p);
    }

    #[test]
    #[cfg(feature = "aarch32")]
    fn arm_timer_settime_writes_only_the_previous_time32_pair() {
        process(|p| {
            p.make_arm().unwrap();
            assert!(p.mem.take(GUEST_LO, PAGE));
            p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
            let base = u32::try_from(GUEST_LO).unwrap();
            let call = |p: &mut Proc, nr, args: [u32; 4]| {
                let mut regs = [0; 16];
                regs[..4].copy_from_slice(&args);
                let call = crate::a32::calls::decode(nr, &regs);
                p.th.call = Some(call);
                p.dispatch_arm(call.original, call.args)
            };
            assert_eq!(call(p, 257, [1, 0, base, 0]), 0);
            let id = p.mem.read_u32(GUEST_LO).unwrap();
            p.put(GUEST_LO + 16, &42u32.to_le_bytes()).unwrap();
            p.put(GUEST_LO + 48, &[0xa5; 16]).unwrap();
            for old in [0, base + 32] {
                assert_eq!(call(p, 258, [id, 0, base + 8, old]), 0);
            }
            assert_eq!(p.mem.read_u64(GUEST_LO + 40), Some(42));
            assert_eq!(p.mem.read_array(GUEST_LO + 48), Some([0xa5; 16]));
        });
    }

    #[test]
    fn an_unwritable_id_still_advances_the_sequence() {
        process(|p| {
            assert_eq!(p.test_call(107, [1, 0, 0, 0, 0, 0]), Errno::EFAULT.negated());
            assert!(!any(p));
            assert_eq!(p.test_call(107, [1, 0, GUEST_LO, 0, 0, 0]), 0);
            assert_eq!(p.mem.read_array(GUEST_LO), Some(1i32.to_le_bytes()));
        });
    }

    #[test]
    fn bad_settings_precede_flags_and_descriptor_lookup() {
        process(|p| {
            assert_eq!(p.test_call(86, [99, 4, 0, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(86, [99, 4, GUEST_LO, 0, 0, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(86, [99, 0, GUEST_LO, 0, 0, 0]), Errno::EBADF.negated());
        });
    }

    #[test]
    fn bad_old_value_preserves_the_new_setting() {
        process(|p| {
            let fd = u64::try_from(p.test_call(85, [1, 0, 0, 0, 0, 0])).unwrap();
            p.put(GUEST_LO + 24, &42i64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(86, [fd, 0, GUEST_LO, 1, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(timerfd(p, int(fd)).unwrap().alarm.get().deadline(), Deadline::At(52));
            assert_eq!(p.test_call(107, [1, 0, GUEST_LO + 32, 0, 0, 0]), 0);
            assert_eq!(p.test_call(110, [0, 0, GUEST_LO, 1, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.timers.list[0].alarm.deadline(), Deadline::At(52));
        });
    }
}

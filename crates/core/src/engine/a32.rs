//! Only GuestCpu exposes the ARM bank. The immutable architecture tag also
//! selects the record format and the page geometry at engine creation.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

// Both banks start as all zeroes. The immutable engine tag selects the only
// member ever borrowed. Neither bank owns resources.
use super::*;
use crate::a32::State;
use core::mem::ManuallyDrop;
#[repr(C)]
pub(super) union Bank {
    arm: ManuallyDrop<State>,
    a64: ManuallyDrop<CpuState>,
}

impl Regs<'_> {
    pub(crate) fn arm_state(&mut self) -> &mut State {
        // SAFETY: cpu_run_entered selects this bank for an ARM run with exclusive registers.
        unsafe { &mut *self.st.cast::<State>() }
    }
}

// This handle deliberately has no Deref to Engine. Infallible A64 state,
// recording and header operations must stay unreachable even via a CPU.
pub struct ArmEngine<'t>(Engine, PhantomData<&'t FrameTable>);

impl ArmEngine<'static> {
    #[doc(hidden)]
    pub fn new_a32() -> Result<Self, Error> {
        Self::with_arm_features(crate::features::arm::all())
    }

    pub(crate) fn with_arm_features(bits: u64) -> Result<Self, Error> {
        let set = crate::features::arm::select(bits).map_err(|unknown| Error::new(if unknown { ARMU_ERR_UNIMPL } else { ARMU_ERR_ARG }))?;
        let e = Architecture::Arm { set, rights: core::ptr::null() }.allocate();
        if e.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        Ok(Self(Engine(e), PhantomData))
    }

    #[cfg(test)]
    pub(crate) fn map_frames(self, lo: u64, table: &FrameTable, prot: Prot) -> Result<ArmEngine<'_>, Error> {
        self.0.map_frames(lo, table, prot).map(|e| ArmEngine(e.0, PhantomData)).map_err(|(_, err)| err)
    }
}
impl ArmEngine<'_> {
    pub(crate) fn raw(&self) -> &RawEngine {
        self.0.raw()
    }
    pub fn as_raw(&self) -> *mut RawEngine {
        self.0.as_raw()
    }
    pub fn map(&self, addr: u64, size: u64, prot: Prot) -> Result<(), Error> {
        self.0.map(addr, size, prot)
    }
    pub fn unmap(&self, addr: u64, size: u64) -> Result<(), Error> {
        self.0.unmap(addr, size)
    }
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.0.read(addr, buf)
    }
    pub fn write(&self, addr: u64, buf: &[u8]) -> Result<(), Error> {
        self.0.write(addr, buf)
    }
    #[cfg(test)]
    pub(crate) fn code_cache_bytes(&self) -> u64 {
        self.0.code_cache_bytes()
    }
    #[cfg(test)]
    pub(crate) fn code_invalidate(&self, addr: u64, size: u64) {
        self.0.code_invalidate(addr, size)
    }
    #[cfg(test)]
    pub(crate) fn map_direct(&self, lo: u64, size: u64, prot: Prot) -> Result<(), Error> {
        self.0.map_direct(lo, size, prot)
    }
    #[cfg(test)]
    pub(crate) fn hwcaps(&self) -> Hwcaps {
        self.0.hwcaps()
    }
    #[cfg(test)]
    pub(crate) fn set_breakpoints(&self, addrs: &[u64]) -> Result<(), Error> {
        self.0.set_breakpoints(addrs)
    }
    /// Stop before a fetch inside the region and return through LR as BX LR.
    /// Read arguments in r0-r3 and at SP, write the result in r0 and run again.
    pub fn set_hostcall_region(&self, lo: u64, size: u64) -> Result<(), Error> {
        self.0.set_hostcall_region(lo, size)
    }
    #[cfg(all(test, feature = "aot"))]
    pub(crate) fn aot_install(&self, entries: &[AotEntry]) -> Result<(), Error> {
        self.0.aot_install(entries)
    }
    #[cfg(feature = "jit")]
    pub fn jit_stats(&self) -> JitStats {
        self.0.jit_stats()
    }
    #[cfg(feature = "jit")]
    pub fn jit_enable(&self, cfg: &JitConfig) -> Result<(), Error> {
        self.0.jit_enable(cfg)
    }
    pub fn new_a32_cpu(&self) -> Result<GuestCpu<'_>, Error> {
        if !self.raw().aarch32 {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        let c = cpu_new(self.raw());
        if c.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        Ok(GuestCpu { cpu: Cpu(c, PhantomData), engine: self })
    }

    #[doc(hidden)]
    pub fn map_vacant(&mut self, addr: u32, size: u64, prot: Prot) -> Result<(), Error> {
        let start = u64::from(addr);
        let end = start.saturating_add(size);
        let g = self.raw().lock();
        let l = g.current();
        if !self.raw().aarch32
            || end > 1 << 32
            || l.extents().iter().any(|x| x.lo < end && x.last >= start)
            || l.dsize != 0 && start < l.dlo.saturating_add(l.dsize) && l.dlo < end
        {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        drop(g);
        self.map(start, size, prot)
    }
}

// A typed borrow of the registered CPU. Keep the infallible A64 Cpu::state
// and CpuRunner::state out of reach on an A32 engine.
#[doc(hidden)]
pub struct GuestCpu<'a> {
    cpu: Cpu<'a>,
    pub engine: &'a ArmEngine<'a>,
}
impl GuestCpu<'_> {
    /// A replaced integer context loses the local exclusive reservation.
    pub fn restore(&mut self, r: [u32; 16], cpsr: u32) -> Result<(), crate::a32::Stop> {
        State::restore(self, r, cpsr)?;
        self.cpu.clear_exclusive();
        Ok(())
    }
    pub fn run(&mut self, budget: u64, flags: u32) -> Result<crate::state::RawEvent, Error> {
        let (mut st, cx, gate) = self.cpu.parts();
        crate::run::cpu_run(&mut st, cx, gate, budget, flags).map_err(Error::new)
    }
    pub fn request_stop(&self) {
        self.cpu.request_stop()
    }
    pub fn as_raw(&self) -> *mut RawCpu {
        self.cpu.as_raw()
    }
    pub fn event_text(&self) -> &str {
        self.cpu.event_text()
    }
    pub fn split(&mut self) -> (impl FnMut(u64, u32) -> Result<crate::state::RawEvent, Error> + '_, StopHandle<'_>) {
        let (mut st, cx, gate) = self.cpu.parts();
        (move |budget, flags| crate::run::cpu_run(&mut st, cx, gate, budget, flags).map_err(Error::new), StopHandle(gate.shared()))
    }
}
impl core::ops::Deref for GuestCpu<'_> {
    type Target = State;
    fn deref(&self) -> &Self::Target {
        // SAFETY: GuestCpu owns a live ARM CPU and the borrow prevents a run.
        unsafe { &(*self.cpu.0).st.arm }
    }
}
impl core::ops::DerefMut for GuestCpu<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: The exclusive GuestCpu borrow owns the active ARM bank.
        unsafe { &mut (*self.cpu.0).st.arm }
    }
}

use crate::a32::classes::{Insn32, ItRule};
static NO_ARM: Rec<Insn32> = Rec(UnsafeCell::new(core::mem::MaybeUninit::new(Insn32 {
    tag: 0,
    condition: 0,
    it_rule: ItRule::Predicated,
    bits: 0,
    op: Err(crate::a32::Stop::Undefined),
})));
const _: () = assert!(Insn::POSITION_SHIFT != Insn32::POSITION_SHIFT);

impl Record for Insn32 {
    const TAG_OFFSET: usize = core::mem::offset_of!(Insn32, tag);
    type Tag = u16;
    const EMPTY_TAG: u16 = 0;
    const EMPTY_REC: &'static Rec<Self> = &NO_ARM;
    const POSITION_SHIFT: u32 = 1;
    fn read(rec: &Rec<Self>) -> u16 {
        rec.op().load(Acquire)
    }
}
impl sealed::Sealed for Insn32 {
    fn publish(self, r: Open<'_, Self>) {
        let Self { tag, condition, it_rule, bits, op } = self;
        let rec = r.0;
        if tag == 0 || rec.op().load(Relaxed) != 0 {
            return;
        }
        let p = rec.0.get().cast::<Self>();
        // SAFETY: Open holds the writer lock. Readers cannot see the payload until tag publication.
        unsafe {
            (&raw mut (*p).condition).write(condition);
            (&raw mut (*p).it_rule).write(it_rule);
            (&raw mut (*p).bits).write(bits);
            (&raw mut (*p).op).write(op);
        }
        rec.op().store(tag, Release);
    }
}
pub(super) type Rights = [core::sync::atomic::AtomicU8; 1 << 20];

impl RawEngine {
    #[cfg(feature = "aot")]
    pub(crate) fn arm_rights_addr(&self) -> usize {
        self.arm_rights.expose_provenance()
    }

    fn rights(&self) -> Option<&Rights> {
        // SAFETY: linux_a32 installs a complete table that outlives the engine, or the field is null.
        unsafe { self.arm_rights.as_ref() }
    }

    pub(crate) fn denied(&self, addr: u64, len: u64, need: u32) -> Option<u64> {
        let rights = self.rights()?;
        let mut at = addr;
        while at < addr.saturating_add(len) {
            let Ok(page) = usize::try_from(at >> 12) else { return Some(at) };
            let Some(word) = rights.get(page) else { return Some(at) };
            if u32::from(word.load(Relaxed)) & need != need {
                return Some(at);
            }
            at = (at | 4095) + 1;
        }
        None
    }
}
impl ArmEngine<'static> {
    /// # Safety
    /// The million entries must outlive the returned engine. Change them
    /// only between runs and invalidate code when removing execute permission. The caller takes ownership as for armu_engine_new.
    #[doc(hidden)]
    pub unsafe fn linux_a32(rights: &[core::sync::atomic::AtomicU8]) -> *mut RawEngine {
        let Ok(rights) = <&Rights>::try_from(rights) else { return null_mut() };
        let Ok(set) = crate::features::arm::select(crate::features::arm::all()) else { return null_mut() };
        Architecture::Arm { set, rights }.allocate()
    }
}
impl ArmEngine<'static> {
    /// # Safety
    /// The caller owns the stopped CPU for the duration of the copy.
    #[doc(hidden)]
    pub unsafe fn arm_regs(c: *mut RawCpu) -> Option<State> {
        // SAFETY: The caller supplies a live stopped CPU when non-null.
        if c.is_null() || !unsafe { RawCpu::state_ptr(c) }.is_null() {
            return None;
        }
        // SAFETY: The architecture check selected the ARM bank, held stopped by the caller.
        Some(unsafe { (*(*c).st.arm).clone() })
    }
    /// # Safety
    /// The caller exclusively owns the stopped CPU for the duration of the copy.
    #[doc(hidden)]
    pub unsafe fn restore_arm(c: *mut RawCpu, state: State) -> Result<(), i32> {
        // SAFETY: The caller supplies a live stopped CPU when non-null.
        if c.is_null() || !unsafe { RawCpu::state_ptr(c) }.is_null() || !state.valid() {
            return Err(ARMU_ERR_ARG);
        }
        // SAFETY: The caller has exclusive access to this checked ARM bank.
        unsafe { (*c).st.arm = ManuallyDrop::new(state) };
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn thumb_page_uses_two_slabs_and_rejects_word_records() -> Result<(), Error> {
    let m = ArmEngine::new_a32()?;
    m.map(0x1000, 4096, Prot::X)?;
    let mut c = m.new_a32_cpu()?;
    let mut r = c.r;
    r[15] = 0x1000;
    c.restore(r, 0x30).map_err(|_| Error::new(ARMU_ERR_ARG))?;
    assert_eq!(c.run(2048, ARMU_RUN_EXACT)?.ran, 2048);
    let page = core::mem::size_of::<PageBox>() + 64 * core::mem::size_of::<usize>();
    let slab = core::mem::size_of::<Slab>() + 32 * 1032;
    assert_eq!(m.code_cache_bytes(), length(page + 2 * slab));
    {
        let e = m.raw();
        let mut g = e.lock();
        let (_, t, _) = g.parts();
        let token = t.code.first().ok_or(Error::new(ARMU_ERR_ARG))?.code;
        assert!(e.page_of::<Insn>(token).is_none());
        let header = e.page(token).ok_or(Error::new(ARMU_ERR_ARG))?;
        assert!(header.view::<Insn>().is_none());
        assert!(header.view::<Insn32>().is_some());
        let pg = e.page_of::<Insn32>(token).ok_or(Error::new(ARMU_ERR_ARG))?;
        assert!(pg.load(2047).insn().is_some_and(|i| i.matches(true)));
        assert!(Geo::DEFAULT.chunk(pg, 0).is_none());
    }
    m.code_invalidate(0x1000, 4096);
    assert_eq!(m.code_cache_bytes(), 0);
    Ok(())
}

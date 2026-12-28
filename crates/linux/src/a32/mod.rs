//! ARM EABI processes. The interpreter and the syscall handlers access the same process memory.
pub(crate) mod calls;
pub(crate) mod ipc;
pub(crate) mod layout;
pub(crate) mod signal;
pub(crate) mod thread;
use super::*;
use crate::program;
use armuser_elf::ElfSource;

#[derive(Clone, Copy)]
pub(super) enum Diagnostic {
    CrossClassExec,
    UnsupportedCall(u32),
}

pub(super) const USER_TOP: u64 = 0xffff0000;
/// The first address after the kuser page.
pub const HOSTCALL_LO: u64 = USER_TOP + PAGE;
pub(super) fn cross_class(arm: bool, file: &dyn ElfSource) -> bool {
    let file = program::head(file, 5);
    file.starts_with(b"\x7fELF") && matches!(file.get(4), Some(1 | 2)) && (file[4] == 1) != arm
}

// The fixed Linux kuser page. The scheduler completes each compare/exchange trap before switching threads.
// RSBS negates the difference and sets carry on success. BX LR interworks with Thumb callers.
const fn helpers() -> [u8; 4096] {
    let mut page = [0; 4096];
    let words = [
        // ARM and Thumb sigreturn and rt_sigreturn (mov r7, #nr; svc #0).
        (0x500, 0xe3a07077u32),
        (0x504, 0xef000000),
        (0x508, 0xdf002777),
        (0x50c, 0xe3a070ad),
        (0x510, 0xef000000),
        (0x514, 0xdf0027ad),
        (0xf60, 0xef000001),
        (0xf64, 0xe2700000),
        (0xf68, 0xe12fff1e),
        (0xfa0, 0xef000001),
        (0xfa4, 0xe12fff1e),
        (0xfc0, 0xef000001),
        (0xfc4, 0xe2700000),
        (0xfc8, 0xe12fff1e),
        (0xfe0, 0xee1d0f70),
        (0xfe4, 0xe12fff1e),
        (0xffc, 5),
    ];
    let mut i = 0;
    while i < words.len() {
        let (at, word) = words[i];
        let bytes = word.to_le_bytes();
        let mut j = 0;
        while j < 4 {
            page[at + j] = bytes[j];
            j += 1;
        }
        i += 1;
    }
    page
}
const HELPERS: [u8; 4096] = helpers();

fn image_error(e: armuser_elf::__a32::LoadError) -> (i32, String) {
    match e {
        armuser_elf::__a32::LoadError::Interpreter => (ARMU_ERR_UNIMPL, "ARM EABI PT_INTERP needs mapped program headers".into()),
        armuser_elf::__a32::LoadError::Dynamic => (ARMU_ERR_UNIMPL, "ARM EABI PT_DYNAMIC without PT_INTERP is unsupported".into()),
        armuser_elf::__a32::LoadError::OldAbi => (ARMU_ERR_FORMAT, "ARM executable of the old ABI (EABI version 0) is not supported".into()),
        _ => (ARMU_ERR_FORMAT, "invalid ARM EABI executable".into()),
    }
}
type Image<'a> = armuser_elf::__a32::Image<'a, dyn ElfSource + 'a>;
type Error = (i32, String);

// Place both images before changing any mappings. Keep the Thumb bit in AT_ENTRY.
fn placed(mut image: Image<'_>, base: u64, limit: u64) -> Result<Image<'_>, Error> {
    let i = &mut image.info;
    if !fits(i.lo, i.hi, base, limit) {
        return Err((ARMU_ERR_UNMAPPED, "ELF32 segments outside program memory".into()));
    }
    i.base = base;
    i.lo += base;
    i.hi += base;
    i.entry += base;
    if i.phdr != 0 {
        i.phdr += base;
    }
    image.entry.r[15] = (i.entry & !1) as u32;
    Ok(image)
}

// A 32-bit process starts with PSTATE.SSBS set, as on the hardware, so the first read of the APSR shows it.
fn started(mut state: armuser_core::__private::a32::State) -> armuser_core::__private::a32::State {
    const SSBS: u32 = 1 << 23;
    let registers = state.r;
    // Only a state that validates changes, and an image's entry state does.
    let _ = state.restore(registers, state.cpsr() | SSBS);
    state
}

fn images<'a>(
    elf: &'a (dyn ElfSource + 'a),
    interp: Option<&'a (dyn ElfSource + 'a)>,
    size: u64,
    stack: u64,
) -> Result<(Image<'a>, Option<Image<'a>>), Error> {
    let main = armuser_elf::__a32::linux_image_from(elf).map_err(image_error)?;
    if main.interpreter.is_some() != interp.is_some() {
        return Err((ARMU_ERR_FORMAT, "missing or unexpected ARM interpreter".into()));
    }
    let loader = if let Some(file) = interp {
        let image = armuser_elf::__a32::linux_image_from(file).map_err(image_error)?;
        if !image.pie || image.interpreter.is_some() {
            return Err((ARMU_ERR_FORMAT, "expected ARM ET_DYN interpreter without PT_INTERP".into()));
        }
        let base = loader_bias(stack, image.info.hi, image.align);
        Some(placed(image, base, stack)?)
    } else {
        None
    };
    let limit = loader.as_ref().map_or(stack, |l| l.info.lo);
    let bias = if main.pie { (size / 16).max(GUEST_LO).next_multiple_of(main.align) } else { 0 };
    Ok((placed(main, bias, limit)?, loader))
}

impl Proc {
    pub(super) fn load_arm(
        &mut self,
        file: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        loaded: &mut Option<ArmuElfImage>,
    ) -> Result<ArmuElfImage, Error> {
        let (main, loader) = images(file, interp, self.size, self.stack_lo)?;
        self.mem.protect(0, 1 << 32, 0);
        self.mem.helpers(&HELPERS).ok_or((ARMU_ERR_NOMEM, "no memory for kuser".into()))?;
        self.vm.map(
            USER_TOP,
            USER_TOP + PAGE,
            report::Seg {
                end: USER_TOP + PAGE,
                prot: 5,
                shared: false,
                offset: 0,
                name: Some(Rc::from(&b"[vectors]"[..])),
                dev: None,
                object: None,
                read_only: false,
                grows: false,
                past_end: None,
            },
        );
        self.map_arm(&main, false)?;
        if let Some(image) = &loader {
            self.map_arm(image, true)?;
            *loaded = Some(image.info);
        }
        self.core.restore_arm(started(loader.map_or(main.entry, |i| i.entry)));
        Ok(main.info)
    }

    fn map_arm(&mut self, image: &Image<'_>, interpreter: bool) -> Result<(), Error> {
        let base = image.info.base;
        let mut piece = vec![0; program::PIECE];
        for s in image.segments() {
            let s = s.map_err(image_error)?;
            let (lo, end, addr) = segment_range(base, s.page, s.end, s.addr);
            let full = || (ARMU_ERR_NOMEM, "no memory for ELF32 segment".to_string());
            if !self.mem.take(lo, end - lo) {
                return Err(full());
            }
            armuser_elf::copy(image.source(), s.mapping.offset, s.mapping.filesz, &mut piece, |at, bytes| {
                addr.checked_add(at).and_then(|to| self.mem.write(to, bytes)).ok_or_else(full)
            })
            .map_err(|_| image_error(armuser_elf::__a32::LoadError::Unread))??;
            // The program lies below brk. Only the interpreter occupies mmap
            // space, and holes between its PT_LOAD pages remain unmapped.
            if interpreter {
                self.maps.push((lo, end));
            }
            self.filed.push((lo, end));
            let prot = s.prot.bits() as u8;
            self.mem.protect(lo, end, prot);
        }
        Ok(())
    }
}

impl ArmuLinux {
    pub(super) fn call_with_abi_diagnostic<const ARM: bool>(&mut self) {
        let caller = self.cur;
        self.call::<ARM>();
        let diagnostic = self.procs.get(caller).and_then(|p| p.abi_diagnostic.take());
        match diagnostic {
            Some(Diagnostic::CrossClassExec) => self.set_message("execve between ELF32 and ELF64 is unsupported"),
            Some(Diagnostic::UnsupportedCall(nr)) => self.set_message(&format!("unsupported ARM EABI syscall {nr}")),
            None => {}
        }
    }
}
pub(super) fn is_arm(file: &dyn ElfSource) -> bool {
    let file = program::head(file, 20);
    file.starts_with(b"\x7fELF\x01\x01") && file.get(18..20) == Some(&[40, 0])
}
impl Proc {
    pub(super) fn check_arm_image(&self, elf: &dyn ElfSource, top: u64) -> Result<(), (i32, String)> {
        let arm = program::head(elf, 5).get(4) == Some(&1);
        if arm && top > USER_TOP {
            return Err((ARMU_ERR_UNIMPL, "ELF32 requires an address space below the kuser page".into()));
        }
        if arm {
            if self.h.state().hostcall_region_size.get() > (1 << 32) - HOSTCALL_LO {
                return Err((ARMU_ERR_ARG, "AArch32 hostcall region exceeds the address space".into()));
            }
            #[cfg(feature = "aot")]
            if self.h.state().jit.incompatible_with_arm() {
                return Err((ARMU_ERR_UNIMPL, "AArch32 grouped JIT is unsupported".into()));
            }
            if self.h.state().profile_period.get() != 0 || self.h.state().touch.borrow().frames != 0 {
                return Err((ARMU_ERR_UNIMPL, "profiling ARM EABI thread state is unsupported".into()));
            }
            armuser_elf::__a32::linux_image_from(elf).map_err(image_error)?;
        }
        Ok(())
    }
    // The original book outlives every provisional engine. On success adopt moves it
    // without relocating the permission table. On failure all twins drop first.
    pub(crate) fn twin_machine(&self, mem: &mut GuestMem) -> Result<Machine, i32> {
        Machine::new(mem, self.code_chunk_insns, self.h.state().hostcall_region_size.get(), Some(&self.mem))
    }

    pub(super) fn make_arm(&mut self) -> Result<(Machine, GuestMem), i32> {
        let size = self.size + GUEST_LO - A32_LO;
        let mut mem =
            if self.mem.framed() { GuestMem::alloc_frames(A32_LO, size, self.h) } else { GuestMem::alloc(A32_LO, size) }.ok_or(ARMU_ERR_NOMEM)?;
        mem.arm_pages()?;
        let mut machine = Machine::new(&mut mem, self.code_chunk_insns, self.h.state().hostcall_region_size.get(), None)?;
        self.core = crate::jit::made(&mut machine, self.h.state())?.core();
        self.th.core = self.core;
        Ok((std::mem::replace(&mut self.machine, machine), std::mem::replace(&mut self.mem, mem)))
    }
    pub(super) fn select_abi(&mut self, elf: &dyn ElfSource, top: u64) -> Result<(), (i32, String)> {
        self.check_arm_image(elf, top)?;
        if is_arm(elf) != self.mem.is_arm() {
            return Err((ARMU_ERR_UNIMPL, "cross-architecture exec".into()));
        }
        Ok(())
    }
    pub(super) fn skip_interpreter(&self, elf: &dyn ElfSource) -> Result<bool, proc::Refused> {
        if self.has_program() && cross_class(self.mem.is_arm(), elf) {
            self.abi_diagnostic.set(Some(Diagnostic::CrossClassExec));
            return Err(proc::Refused::Errno(-i64::from(proc::ENOEXEC)));
        }
        Ok(!program::head(elf, 4).starts_with(b"\x7fELF"))
    }
    pub(super) fn arm_exec_refusal(&self, elf: &dyn ElfSource, interp: Option<&dyn ElfSource>, stack_lo: u64) -> Option<i64> {
        images(elf, interp, self.size, stack_lo)
            .err()
            .map(|(code, _)| -i64::from(if code == ARMU_ERR_UNMAPPED { host::ARMU_ERRNO_ENOMEM } else { proc::ENOEXEC }))
    }
    pub(crate) fn arm_iovec(&self, iov: u64, i: u64) -> Result<Option<(u64, u64)>, i64> {
        let Some(entry) = iov.checked_add(8 * i).and_then(|at| self.mem.read_array::<8>(at)) else { return Ok(None) };
        layout::iovec(entry).map(Some)
    }
    // The limits setrlimit takes are two words; prlimit64 takes the two of 64 bits.
    pub(crate) fn arm_rlimit(&self, addr: u64) -> Option<[u8; 16]> {
        if self.layout() == Some(calls::Layout::Rlimit) {
            Some(layout::wide_rlimit(self.mem.read_array::<8>(addr)?))
        } else {
            self.mem.read_array::<16>(addr)
        }
    }
    pub(crate) fn put_arm_rlimit(&mut self, addr: u64, soft: u64, hard: u64, native: &[u8; 16]) -> Option<()> {
        if self.layout() == Some(calls::Layout::Rlimit) {
            self.put(addr, &layout::rlimit(soft, hard))
        } else {
            self.put(addr, native)
        }
    }
}

impl Proc {
    pub(super) fn arm_result(&mut self, r: i64) {
        self.core.update_arm(|s| s.r[0] = r as u32);
    }
}

impl ArmuLinux {
    // An SVC at a helper address runs the helper. Any other SVC is a system call, whatever its immediate says.
    pub(super) fn arm_svc(&mut self, ev: &armuser_core::ffi::RawEvent) -> bool {
        let p = &mut self.procs[self.cur];
        let helper = ev.code == 1 && ev.reserved[1] == 4 && matches!(ev.reserved[0], 0xffff0f60 | 0xffff0fa0 | 0xffff0fc0);
        if !helper {
            let mut c = p.pending_call();
            c.pc = ev.reserved[0];
            c.len = ev.reserved[1];
            c.it = ev.reserved[3] as u8;
            p.th.call = Some(c);
            return false;
        }
        let cpu = p.core;
        let pc = ev.reserved[0];
        if pc == 0xffff0fa0 {
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        } else if let Some(state) = p.core.arm() {
            let [old, new, dest, ..] = state.r;
            // A missing operand must retry the helper SVC before changing memory
            // or r0. Keep the instruction and the operands in the same fetch round.
            let fetch = &self.state.source.fetch;
            let framed = p.mem.framed();
            if framed {
                fetch.naming(p.pid);
                if fetch.keeps.get() {
                    p.mem.name(pc, 4);
                }
            }
            let result = p.compare_exchange(pc, old, new, dest);
            if framed {
                fetch.over();
                if fetch.wanting() {
                    cpu.update_arm(|s| s.r[15] = pc as u32);
                    return true;
                }
                if self.state.source.failure().is_some() {
                    self.stop_for_source();
                    return true;
                }
            }
            match result {
                Ok(diff) => p.arm_result(i64::from(diff)),
                Err(None) => self.out_of_memory(self.cur),
                Err(Some(fault)) => {
                    cpu.update_arm(|s| s.r[15] = pc as u32);
                    self.fault(&fault, cpu);
                }
            }
        }
        true
    }
}

pub(crate) fn user_buffer(addr: u64, n: u64) -> bool {
    n == 0 || addr.checked_add(n).is_some_and(|end| end <= 1 << 32)
}
impl ArmuLinux {
    pub(super) fn svc_entry(&mut self, ev: &armuser_core::ffi::RawEvent) {
        if self.procs[self.cur].core.native() {
            self.syscall();
        } else if !self.arm_svc(ev) {
            self.call_with_abi_diagnostic::<true>();
            if self.state.source.on() {
                self.state.source.fetch.over();
            }
        }
    }
    pub(super) fn load_initial(
        &mut self,
        file: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        argv: &[Vec<u8>],
        envp: &[Vec<u8>],
        execfn: Option<&[u8]>,
    ) -> Result<(), (i32, String)> {
        let arm = is_arm(file);
        if arm && self.board().is_some_and(|b| !b.select_arm(true)) {
            return Err((ARMU_ERR_UNIMPL, "AArch32 workers are unsupported".into()));
        }
        let result = self.load_on_engine(file, interp, argv, envp, execfn);
        if arm && result.is_err() {
            if let Some(board) = self.board() {
                board.select_arm(false);
            }
        }
        result
    }
    fn load_on_engine(
        &mut self,
        file: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        argv: &[Vec<u8>],
        envp: &[Vec<u8>],
        execfn: Option<&[u8]>,
    ) -> Result<(), (i32, String)> {
        let first = self.procs.first_mut().ok_or((ARMU_ERR_STATE, "no process".into()))?;
        let host = first.h;
        let session = &host.state().jit;
        let (saved, made) = if is_arm(file) {
            let saved = session.adopt_begin();
            let made = first.make_arm();
            session.adopt_end(made.is_err().then_some(saved));
            (Some(saved), Some(made.map_err(|code| (code, "cannot create ARM engine".into()))?))
        } else {
            (None, None)
        };
        let old = made;
        let result = first.exec(file, interp, argv, envp, execfn);
        if let (Some(saved), true) = (saved, result.is_err() && old.is_some()) {
            session.adopt_end(Some(saved));
        }
        if let Some((machine, mem)) = old.filter(|_| result.is_err()) {
            first.core = machine.core();
            first.th.core = first.core;
            first.machine = machine;
            first.mem = mem;
        }
        (self.eng, self.cpu, self.st) = first.machine.handles();
        result
    }
}
impl Proc {
    pub(super) fn inherit_abi(&self, p: &mut Proc) -> Result<(), i64> {
        if self.mem.is_arm() {
            p.make_arm().map_err(|_| crate::syscall::err(crate::host::ARMU_ERRNO_ENOMEM))?;
            p.mem.copy_rights(&self.mem);
        }
        Ok(())
    }
}
impl Proc {
    pub(crate) fn arm_segments(&self, file: &dyn ElfSource, segs: &mut Vec<armuser_elf::Segment>) -> Result<(), armuser_elf::Unread> {
        use armuser_elf::__a32::LoadError;
        let image = match armuser_elf::__a32::linux_image_from(file) {
            Ok(image) => image,
            Err(LoadError::Unread) => return Err(armuser_elf::Unread),
            Err(_) => return Ok(()),
        };
        for s in image.segments() {
            match s {
                Ok(s) => segs.push(s.mapping),
                Err(LoadError::Unread) => return Err(armuser_elf::Unread),
                Err(_) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

impl Proc {
    // PT_LOAD ranges are joined when adjacent. A gap ends the mapped prefix.
    pub(crate) fn image_reach(&self, addr: u64) -> u64 {
        self.filed.within(addr, page_up(self.brk_lo)).next().filter(|&(lo, _)| lo <= addr).map_or(addr, |(_, hi)| hi.min(page_up(self.brk_lo)))
    }
    pub(crate) fn arm_overlaps(&self, addr: u64, end: u64, top: u64) -> bool {
        self.filed.overlaps(addr, end.min(page_up(self.brk_lo)))
            || (page_up(self.brk_lo) < end && addr < page_up(self.brk) && page_up(self.brk_lo) < page_up(self.brk))
            || (self.stack_lo < end && addr < top)
    }
}

impl Proc {
    // None is a backing shortage or pending fetch. Check each user operand before touching
    // its backing so an inaccessible address cannot consume a lazy page.
    fn compare_exchange(&mut self, pc: u64, old: u32, new: u32, dest: u32) -> Result<u32, Option<armuser_core::ffi::RawEvent>> {
        use armuser_core::ffi::*;
        let wide = pc == 0xffff0f60;
        let size = if wide { 8 } else { 4 };
        let fault = |addr, access: u32, align| {
            let mut e = RawEvent::default();
            e.kind = ARMU_EV_FAULT;
            e.code = if align { ARMU_FAULT_ALIGN } else { access | ARMU_FAULT_PROT };
            e.addr = addr;
            e.size = size as u32;
            e.insn = 0xef000001;
            e.reserved = [pc, 4, 0, access.into()];
            Some(e)
        };
        let mut word = |x: u32| {
            let addr = u64::from(x);
            if !wide {
                return Ok(addr);
            }
            if !addr.is_multiple_of(size) {
                return Err(fault(addr, ARMU_FAULT_READ, true));
            }
            self.mem.permit(addr, size, 1).ok_or_else(|| fault(addr, ARMU_FAULT_READ, false))?;
            if matches!(self.mem.touch(addr, size), guest::Touch::Short | guest::Touch::Failed | guest::Touch::Fetch) {
                return Err(None);
            }
            self.mem.read_u64(addr).ok_or_else(|| fault(addr, ARMU_FAULT_READ, false))
        };
        let old = word(old)?;
        let new = word(new)?;
        let addr = u64::from(dest);
        if !addr.is_multiple_of(size) {
            return Err(fault(addr, ARMU_FAULT_WRITE, true));
        }
        self.mem.permit(addr, size, 3).ok_or_else(|| fault(addr, ARMU_FAULT_WRITE, false))?;
        match self.mem.touch(addr, size) {
            guest::Touch::Short | guest::Touch::Failed | guest::Touch::Fetch => return Err(None),
            // Past the end of a shared object: a fault that is not one of permission, which the handler finds to be SIGBUS.
            guest::Touch::Beyond(_) => {
                return Err(fault(addr, ARMU_FAULT_WRITE, false).map(|mut e| {
                    e.code = ARMU_FAULT_WRITE;
                    e
                }))
            }
            _ => {}
        }
        let value = self.mem.kuser_cas(addr, size, old, new).ok_or(None)?;
        if value == old {
            self.core.invalidate(addr, size);
            return Ok(0);
        }
        // The vector page negates this with RSBS. The wide helper compares the low word first.
        if !wide {
            return Ok((value as u32).wrapping_sub(old as u32));
        }
        let diff = value ^ old;
        Ok(if diff as u32 != 0 { diff as u32 } else { (diff >> 32) as u32 })
    }
}
impl Core {
    pub(super) fn fault_text(&self, ev: &armuser_core::ffi::RawEvent) -> String {
        use armuser_core::ffi::*;
        if !self.native() && ev.insn == 0xef000001 && matches!(ev.reserved[0], 0xffff0f60 | 0xffff0fc0) {
            let action = if ev.reserved[3] == u64::from(ARMU_FAULT_READ) { "read" } else { "write" };
            let prefix = if ev.code == ARMU_FAULT_ALIGN { "unaligned " } else { "" };
            return format!("{prefix}data {action}");
        }
        self.event_text()
    }
}

#[cfg(test)]
mod images_test;

pub(super) fn name_robust(p: &Proc, args: &[u64; 6]) {
    p.mem.name(args[1], p.pointer_size());
    p.mem.name(args[2], p.pointer_size());
}

fn fits(lo: u64, hi: u64, base: u64, limit: u64) -> bool {
    lo + base >= A32_LO && hi + base <= limit
}

fn loader_bias(stack: u64, hi: u64, align: u64) -> u64 {
    stack.saturating_sub(hi) & !(align - 1)
}

fn segment_range(base: u64, page: u32, end: u64, addr: u32) -> (u64, u64, u64) {
    (base + u64::from(page), base + end, base + u64::from(addr))
}

#[cfg(kani)]
mod proofs {
    use super::*;

    // Bounds supplied by the ELF32 inspector, for arbitrary image and stack sizes.
    #[kani::proof]
    fn arm_interpreter_placement() {
        let (lo, hi, stack, align, main_end, main_bias): (u64, u64, u64, u64, u64, u64) = kani::any();
        kani::assume(lo < hi && hi <= 1 << 32 && stack <= USER_TOP);
        kani::assume(align.is_power_of_two() && (PAGE..=1 << 31).contains(&align));
        kani::assume(main_end <= 1 << 32 && main_bias <= 1 << 32);
        let base = loader_bias(stack, hi, align);
        if fits(lo, hi, base, stack) && fits(0, main_end, main_bias, lo + base) {
            assert_eq!(base & (align - 1), 0);
            assert!(main_bias >= A32_LO && main_bias + main_end <= lo + base);
            assert!(base + hi <= stack && stack - base - hi < align);
            kani::cover!(base > 0 && main_end > PAGE);
        }
    }

    #[kani::proof]
    fn arm_map_segment_copy_inside_taken_pages() {
        let (base, addr, file, mem): (u64, u32, u32, u32) = kani::any();
        kani::assume(base <= USER_TOP && base % PAGE == 0 && mem > 0 && file <= mem);
        let page = addr & !4095;
        let end = page_up(u64::from(addr) + u64::from(mem));
        kani::assume(fits(u64::from(page), end, base, USER_TOP));
        let (lo, hi, dest) = segment_range(base, page, end, addr);
        assert!(hi > lo && lo >= A32_LO && hi <= USER_TOP);
        assert!(dest >= lo && dest - lo + u64::from(file) <= hi - lo);
        kani::cover!(hi == USER_TOP && dest > lo && file > 0);
    }
}

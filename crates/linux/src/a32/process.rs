#![forbid(unsafe_code)]
use super::*;
use crate::program;
use armuser_elf::__a32::LoadError;
use armuser_elf::ElfSource;
use armuser_linux_logic::args::uint;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;

#[derive(Clone, Copy)]
pub(crate) enum Diagnostic {
    CrossClassExec,
    UnsupportedCall(u32),
}

pub(crate) use armuser_linux_logic::a32::{user_buffer, USER_TOP};
/// The first address after the kuser page.
pub const HOSTCALL_LO: u64 = USER_TOP + PAGE;

fn different_class(mem: &GuestMem, file: &dyn ElfSource) -> bool {
    let file = program::head(file, 5);
    file.starts_with(b"\x7fELF")
        && match file.get(4) {
            Some(1) => !mem.is_arm(),
            Some(2) => mem.is_arm(),
            _ => false,
        }
}

fn image_error(e: LoadError) -> (i32, String) {
    match e {
        LoadError::Interpreter => (ARMU_ERR_UNIMPL, "ARM EABI PT_INTERP needs mapped program headers".into()),
        LoadError::Dynamic => (ARMU_ERR_UNIMPL, "ARM EABI PT_DYNAMIC without PT_INTERP is unsupported".into()),
        LoadError::OldAbi => (ARMU_ERR_FORMAT, "ARM executable of the old ABI (EABI version 0) is not supported".into()),
        LoadError::Header | LoadError::Segment | LoadError::Entry | LoadError::Memory | LoadError::Unread => {
            (ARMU_ERR_FORMAT, "invalid ARM EABI executable".into())
        }
    }
}
pub(super) type Image<'a> = armuser_elf::__a32::Image<'a, dyn ElfSource + 'a>;
type Error = (i32, String);

fn outside() -> Error {
    (ARMU_ERR_UNMAPPED, "ELF32 segments outside program memory".into())
}

#[derive(Clone, Copy)]
pub(super) enum Role {
    Main,
    Interpreter,
}

// Place both images before changing any mappings. Keep the Thumb bit in AT_ENTRY.
fn placed(mut image: Image<'_>, base: u64, limit: u64) -> Result<Image<'_>, Error> {
    let i = &mut image.info;
    if !fits(i.lo, i.hi, base, limit) {
        return Err(outside());
    }
    i.base = base;
    i.lo = i.lo.checked_add(base).ok_or_else(outside)?;
    i.hi = i.hi.checked_add(base).ok_or_else(outside)?;
    i.entry = i.entry.checked_add(base).ok_or_else(outside)?;
    if i.phdr != 0 {
        i.phdr = i.phdr.checked_add(base).ok_or_else(outside)?;
    }
    image.entry.r[15] = uint(i.entry & !1);
    Ok(image)
}

// A 32-bit process starts with PSTATE.SSBS set, so the first read of the APSR shows it.
fn started(mut state: armuser_core::__private::a32::State) -> armuser_core::__private::a32::State {
    const SSBS: u32 = 1 << 23;
    let registers = state.r;
    // Only a state that validates changes, and an image's entry state does.
    let _ = state.restore(registers, state.cpsr() | SSBS);
    state
}

pub(super) fn images<'a>(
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
    let bias = if main.pie { (size / 16).max(GUEST_LO).checked_next_multiple_of(main.align).ok_or_else(outside)? } else { 0 };
    Ok((placed(main, bias, limit)?, loader))
}

impl Proc {
    pub(crate) fn load_arm(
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
                file_id: None,
                past_end: None,
            },
        );
        self.map_arm(&main, Role::Main)?;
        if let Some(image) = &loader {
            self.map_arm(image, Role::Interpreter)?;
            *loaded = Some(image.info);
        }
        self.core.restore_arm(started(loader.map_or(main.entry, |i| i.entry)));
        Ok(main.info)
    }

    pub(super) fn map_arm(&mut self, image: &Image<'_>, role: Role) -> Result<(), Error> {
        let base = image.info.base;
        let mut piece = vec![0; program::PIECE];
        for s in image.segments() {
            let s = s.map_err(image_error)?;
            let (lo, end, addr) = segment_range(base, s.page, s.end, s.addr).ok_or_else(outside)?;
            let full = || (ARMU_ERR_NOMEM, "no memory for ELF32 segment".to_string());
            if !self.mem.take(lo, end.checked_sub(lo).ok_or_else(outside)?) {
                return Err(full());
            }
            armuser_elf::copy(image.source(), s.mapping.offset, s.mapping.filesz, &mut piece, |at, bytes| {
                addr.checked_add(at).and_then(|to| self.mem.write(to, bytes)).ok_or_else(full)
            })
            .map_err(|_| image_error(LoadError::Unread))??;
            // The program lies below brk. Only the interpreter occupies mmap
            // space, and holes between its PT_LOAD pages remain unmapped.
            if matches!(role, Role::Interpreter) {
                self.maps.push((lo, end));
            }
            self.filed.push((lo, end));
            let prot = u8::try_from(s.prot.bits()).map_err(|_| image_error(LoadError::Segment))?;
            self.mem.protect(lo, end, prot);
        }
        Ok(())
    }
}

pub(crate) fn is_arm(file: &dyn ElfSource) -> bool {
    let file = program::head(file, 20);
    file.starts_with(b"\x7fELF\x01\x01") && file.get(18..20) == Some(&[40, 0])
}
impl Proc {
    pub(crate) fn check_arm_image(&self, elf: &dyn ElfSource, top: u64) -> Result<(), (i32, String)> {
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

    pub(crate) fn make_arm(&mut self) -> Result<(Machine, GuestMem), i32> {
        let size = self.size.checked_add(GUEST_LO - A32_LO).ok_or(ARMU_ERR_NOMEM)?;
        let mut mem =
            if self.mem.framed() { GuestMem::alloc_frames(A32_LO, size, self.h) } else { GuestMem::alloc(A32_LO, size) }.ok_or(ARMU_ERR_NOMEM)?;
        mem.arm_pages()?;
        let mut machine = Machine::new(&mut mem, self.code_chunk_insns, self.h.state().hostcall_region_size.get(), None)?;
        self.core = crate::jit::made(&mut machine, self.h.state())?.core();
        self.th.core = self.core;
        Ok((core::mem::replace(&mut self.machine, machine), core::mem::replace(&mut self.mem, mem)))
    }
    pub(crate) fn select_abi(&mut self, elf: &dyn ElfSource, top: u64) -> Result<(), (i32, String)> {
        self.check_arm_image(elf, top)?;
        if is_arm(elf) != self.mem.is_arm() {
            return Err((ARMU_ERR_UNIMPL, "cross-architecture exec".into()));
        }
        Ok(())
    }
    pub(crate) fn skip_interpreter(&self, elf: &dyn ElfSource) -> Result<bool, proc::Refused> {
        if self.has_program() && different_class(&self.mem, elf) {
            self.abi_diagnostic.set(Some(Diagnostic::CrossClassExec));
            return Err(proc::Refused::Errno(Errno::ENOEXEC.negated()));
        }
        Ok(!program::head(elf, 4).starts_with(b"\x7fELF"))
    }
    pub(crate) fn arm_exec_refusal(&self, elf: &dyn ElfSource, interp: Option<&dyn ElfSource>, stack_lo: u64) -> Option<i64> {
        images(elf, interp, self.size, stack_lo)
            .err()
            .map(|(code, _)| if code == ARMU_ERR_UNMAPPED { Errno::ENOMEM } else { Errno::ENOEXEC }.negated())
    }
}

impl Proc {
    pub(crate) fn arm_result(&mut self, r: i64) {
        self.core.update_arm(|s| s.r[0] = uint(r.cast_unsigned()));
    }
}

struct Launch<'a> {
    file: &'a dyn ElfSource,
    interp: Option<&'a dyn ElfSource>,
    argv: &'a [Vec<u8>],
    envp: &'a [Vec<u8>],
    execfn: Option<&'a [u8]>,
}

impl ArmuLinux {
    #[expect(clippy::too_many_arguments, reason = "the initial exec entry passes the image and argument lists separately")]
    pub(crate) fn load_initial(
        &mut self,
        file: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        argv: &[Vec<u8>],
        envp: &[Vec<u8>],
        execfn: Option<&[u8]>,
    ) -> Result<(), (i32, String)> {
        self.launch(Launch { file, interp, argv, envp, execfn })
    }
    fn launch(&mut self, image: Launch<'_>) -> Result<(), Error> {
        let arm = is_arm(image.file);
        if arm && self.board().is_some_and(|b| !b.select_arm(true)) {
            return Err((ARMU_ERR_UNIMPL, "AArch32 workers are unsupported".into()));
        }
        // A failed exec must also undo the board selection.
        let result = self.load_on_engine(image);
        if arm && result.is_err() {
            if let Some(board) = self.board() {
                board.select_arm(false);
            }
        }
        result
    }
    fn load_on_engine(&mut self, image: Launch<'_>) -> Result<(), Error> {
        let Launch { file, interp, argv, envp, execfn } = image;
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
        // Keep both machines alive until exec commits or the previous handles have been restored.
        let result = first.exec(file, interp, argv, envp, execfn);
        if let (Some(saved), true) = (saved, result.is_err() && made.is_some()) {
            session.adopt_end(Some(saved));
        }
        if let Some((machine, mem)) = made.filter(|_| result.is_err()) {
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
    pub(crate) fn inherit_abi(&self, p: &mut Proc) -> Result<(), i64> {
        if self.mem.is_arm() {
            p.make_arm().map_err(|_| Errno::ENOMEM.negated())?;
            p.mem.copy_rights(&self.mem);
        }
        Ok(())
    }
}
// Segment enumeration reports source failures. The loader diagnoses malformed images.
fn inspected<T>(result: Result<T, LoadError>) -> Result<Option<T>, armuser_elf::Unread> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(LoadError::Unread) => Err(armuser_elf::Unread),
        Err(
            LoadError::Header
            | LoadError::OldAbi
            | LoadError::Segment
            | LoadError::Entry
            | LoadError::Memory
            | LoadError::Interpreter
            | LoadError::Dynamic,
        ) => Ok(None),
    }
}

impl Proc {
    pub(crate) fn arm_segments(&self, file: &dyn ElfSource, segs: &mut Vec<armuser_elf::Segment>) -> Result<(), armuser_elf::Unread> {
        if let Some(image) = inspected(armuser_elf::__a32::linux_image_from(file))? {
            for segment in image.segments() {
                if let Some(segment) = inspected(segment)? {
                    segs.push(segment.mapping);
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn name_robust(p: &Proc, args: &Args) {
    p.mem.name(args[1], p.pointer_size());
    p.mem.name(args[2], p.pointer_size());
}

fn fits(lo: u64, hi: u64, base: u64, limit: u64) -> bool {
    lo.checked_add(base).is_some_and(|v| v >= A32_LO) && hi.checked_add(base).is_some_and(|v| v <= limit)
}

fn loader_bias(stack: u64, hi: u64, align: u64) -> u64 {
    stack.saturating_sub(hi) & !align.saturating_sub(1)
}

fn segment_range(base: u64, page: u32, end: u64, addr: u32) -> Option<(u64, u64, u64)> {
    Some((base.checked_add(u64::from(page))?, base.checked_add(end)?, base.checked_add(u64::from(addr))?))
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
        let range = segment_range(base, page, end, addr);
        assert!(range.is_some());
        let Some((lo, hi, dest)) = range else { return };
        assert!(hi > lo && lo >= A32_LO && hi <= USER_TOP);
        assert!(dest >= lo && dest - lo + u64::from(file) <= hi - lo);
        kani::cover!(hi == USER_TOP && dest > lo && file > 0);
    }
}

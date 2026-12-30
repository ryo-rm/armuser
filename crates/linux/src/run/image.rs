#![forbid(unsafe_code)]

use super::*;

// Auxiliary vector types (System V ABI and the Linux additions, include/uapi/linux/auxvec.h values).
const AT_NULL: u64 = 0;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
pub(crate) const AT_BASE: u64 = 7;
const AT_FLAGS: u64 = 8;
const AT_ENTRY: u64 = 9;
const AT_UID: u64 = 11;
const AT_EUID: u64 = 12;
const AT_GID: u64 = 13;
const AT_EGID: u64 = 14;
const AT_PLATFORM: u64 = 15;
const AT_HWCAP: u64 = 16;
const AT_CLKTCK: u64 = 17;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;
const AT_HWCAP2: u64 = 26;
const AT_EXECFN: u64 = 31;

// The extent of the segments and the largest alignment of an ET_DYN file, which has to be placed; None for any other type. The alignment is a power of
// two no larger than the memory, or the file is refused.
fn dyn_extent(file: &dyn ElfSource, size: u64) -> Result<Option<(u64, u64, u64)>, (i32, &'static str)> {
    if program::head(file, 18).get(16..18) != Some(&[3, 0][..]) {
        return Ok(None);
    }
    let (lo, hi, align) = armuser_elf::extent_from(file)?;
    if !align.is_power_of_two() {
        return Err((ARMU_ERR_ARG, "the alignment of a segment is not a power of two"));
    }
    if align > size {
        return Err((ARMU_ERR_UNMAPPED, "the alignment of a segment is larger than guest memory"));
    }
    Ok(Some((lo, hi, align)))
}

// Where the interpreter goes: its segments end at the top of the free space below the stack, whose lowest address is stack_lo. Err is the ARMU_ERR_* code and
// the reason.
pub(crate) fn interpreter_base(file: &dyn ElfSource, size: u64, stack_lo: u64) -> Result<u64, (i32, &'static str)> {
    match dyn_extent(file, size)? {
        Some((lo, hi, align)) => stack_lo
            .checked_sub(hi)
            .map(|b| b & !align.saturating_sub(1))
            .filter(|b| b.saturating_add(lo) >= GUEST_LO)
            .ok_or((ARMU_ERR_UNMAPPED, "the interpreter does not fit guest memory")),
        None => Ok(0),
    }
}
const HINT_FLOOR: u64 = 64 << 20;
const BRK_ROOM: u64 = 48 << 20;

pub(crate) fn pie_base(size: u64, (first, last): (u64, u64), span: u64, align: u64) -> u64 {
    let preferred = GUEST_LO.saturating_add(size / 16).saturating_add(align.saturating_sub(1)) & !align.saturating_sub(1);
    // Leave the low two-MiB window at 4 MiB available on ordinary layouts.
    let preferred = if (4 << 20..6 << 20).contains(&preferred) {
        (6u64 << 20).saturating_add(align.saturating_sub(1)) & !align.saturating_sub(1)
    } else {
        preferred
    };
    // Keep room below both the first common hint and the promised address.
    let ceiling = (HINT_FLOOR - BRK_ROOM).saturating_sub(span);
    preferred.min(last.min(ceiling).min(6 << 20) & !align.saturating_sub(1)).max(first)
}

pub(crate) fn program_base(elf: &dyn ElfSource, size: u64, limit: u64) -> Result<u64, (i32, &'static str)> {
    let Some((lo, hi, align)) = dyn_extent(elf, size)? else { return Ok(0) };
    let first = GUEST_LO.saturating_sub(lo).checked_next_multiple_of(align).ok_or((ARMU_ERR_UNMAPPED, "the program does not fit guest memory"))?;
    let last = limit.checked_sub(hi).filter(|&b| b >= first).ok_or((ARMU_ERR_UNMAPPED, "the program does not fit guest memory"))?;
    Ok(pie_base(size, (first, last), page_up(hi), align))
}

#[cfg(kani)]
#[kani::proof]
fn pie_below_hint_floor() {
    let (size, span, align, first): (u64, u64, u64, u64) = kani::any();
    kani::assume(size <= ARMU_LINUX_MEMORY_BYTES_MAX && align.is_power_of_two() && align <= size);
    kani::assume(first & (align - 1) == 0 && first <= HINT_FLOOR - BRK_ROOM && span <= HINT_FLOOR - BRK_ROOM - first);
    let preferred = GUEST_LO.saturating_add(size / 16).saturating_add(align.saturating_sub(1)) & !align.saturating_sub(1);
    let base = pie_base(size, (first, size), span, align);
    assert!(base >= first && base + span + BRK_ROOM <= HINT_FLOOR && base & (align - 1) == 0);
    if preferred >= first && preferred <= size && preferred + span + BRK_ROOM <= HINT_FLOOR && preferred < 4 << 20 {
        assert_eq!(base, preferred);
    }
    kani::cover!(base == preferred);
    kani::cover!(base < preferred);
}

pub(crate) fn default_stack_limit(size: u64) -> u64 {
    (size / 8).min(8 << 20)
}

type Load<T> = Result<T, (i32, String)>;

struct Loaded {
    ranges: [(u64, u64); 2],
    interp: Option<ArmuElfImage>,
    low_end: u64,
}

struct Arguments<'a> {
    argv: &'a [Vec<u8>],
    envp: &'a [Vec<u8>],
    execfn: Option<&'a [u8]>,
}

impl Arguments<'_> {
    fn name(&self) -> &[u8] {
        self.execfn.or_else(|| self.argv.first().map(Vec::as_slice)).unwrap_or_default()
    }
}

struct Stack {
    sp: u64,
    ok: bool,
    words: Vec<u64>,
}

impl Stack {
    // Keep building after a failed string write. The table check reports failure after saving the image metadata.
    fn push(&mut self, p: &mut Proc, data: &[u8], align: u64) -> u64 {
        let len = byte_count(data.len());
        if self.sp.saturating_sub(p.stack_lo) < len.saturating_add(4096) {
            self.ok = false;
            return self.sp;
        }
        self.sp = self.sp.saturating_sub(len) & !align.saturating_sub(1);
        if p.mem.write(self.sp, data).is_none() {
            self.ok = false;
        }
        self.sp
    }
}

impl Proc {
    // Load the program and interpreter, then build strings, auxv, envp, argv and argc down from the top. SP points at argc.
    // A dynamic program starts in its interpreter, which uses AT_BASE, AT_PHDR and AT_ENTRY to link the program.
    #[expect(clippy::too_many_arguments, reason = "shared exec interface for process and ARM callers")]
    pub(crate) fn exec(
        &mut self,
        elf: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        argv: &[Vec<u8>],
        envp: &[Vec<u8>],
        execfn: Option<&[u8]>,
    ) -> Result<(), (i32, String)> {
        let args = Arguments { argv, envp, execfn };
        let top = GUEST_LO.saturating_add(self.size);
        let stack_size = self.stack_size();
        self.reset_image(elf, top, stack_size)?;
        let loaded = self.load_images(elf, interp, top)?;
        self.report_images(elf, interp.zip(loaded.interp), &args)?;
        self.hold_images(&loaded, top, stack_size)?;
        let stack = self.stack_strings(&args, top, loaded.interp)?;
        self.remember_args(&args, elf);
        self.stack_table(stack, loaded.interp)
    }

    fn reset_image(&mut self, _elf: &dyn ElfSource, top: u64, stack_size: u64) -> Load<()> {
        self.stack_lo = top.saturating_sub(stack_size);
        #[cfg(feature = "aarch32")]
        self.select_abi(_elf, top)?;
        if !self.mem.reset(self.stack_lo, stack_size) {
            return Err((ARMU_ERR_NOMEM, "the page map of the core has no memory to take a shared page off it".to_string()));
        }
        // A failed reset leaves the old frames in place. Report that error before loading over them.
        if let Some((_, why)) = self.h.state().source.failure().filter(|_| self.mem.framed()) {
            return Err((ARMU_ERR_NOMEM, why));
        }
        self.maps = Vec::new();
        self.vm.clear();
        self.fork_maps = None;
        self.shared.clear();
        self.shared_ro.clear();
        self.filed.clear();
        self.dontfork.clear();
        self.wipefork.clear();
        self.h.state().shared_maps.borrow_mut().release_process(self.pid);
        Ok(())
    }

    fn load_images(&mut self, elf: &dyn ElfSource, interp: Option<&dyn ElfSource>, top: u64) -> Load<Loaded> {
        let oops = |(code, why): (i32, &str)| (code, why.to_string());
        let mut loaded = [(0u64, 0u64); 2];
        let mut piece = vec![0; program::PIECE];
        let mut load = |this: &mut Proc, file: &dyn ElfSource, base: u64, slot: &mut (u64, u64)| {
            if this.mem.needs_load_mapping() {
                let image = armuser_elf::check_from(file, base).map_err(oops)?;
                if image.lo < this.lo() || image.hi > top {
                    return Err((ARMU_ERR_UNMAPPED, "PT_LOAD segment is outside guest memory".to_string()));
                }
                if !this.mem.prepare_load(image.lo, image.hi.abs_diff(image.lo)) {
                    return Err((ARMU_ERR_NOMEM, "no memory for the frames of the program".to_string()));
                }
                *slot = (image.lo, image.hi);
            }
            armuser_elf::load_from(&this.core.elf_mem(), file, base, &mut piece).map_err(oops)
        };
        let mut interp_image = None;
        if let Some(file) = abi!(self, None, interp) {
            let base = interpreter_base(file, self.size, self.stack_lo).map_err(oops)?;
            let image = load(self, file, base, &mut loaded[0])?;
            interp_image = Some(image);
        }
        let low_end = interp_image.map_or(self.stack_lo, |i| i.lo);
        let base = abi!(self, 0, program_base(elf, self.size, low_end).map_err(oops)?);
        self.image = crate::abi!(self, self.load_arm(elf, interp, &mut interp_image)?, load(self, elf, base, &mut loaded[1])?);
        Ok(Loaded { ranges: loaded, interp: interp_image, low_end })
    }

    fn report_images(&mut self, elf: &dyn ElfSource, interp: Option<(&dyn ElfSource, ArmuElfImage)>, args: &Arguments<'_>) -> Load<()> {
        let named: Rc<[u8]> = Rc::from(args.name());
        // The report reads the headers and the notes again: a source that fails now leaves a program without its mappings.
        let unread = || (ARMU_ERR_HOST, "the program could not be read".to_string());
        if let Some((file, i)) = interp {
            let name = program::interpreter(elf).map_err(|()| unread())?.map(Rc::<[u8]>::from);
            self.map_image(file, i.base, name.as_ref()).map_err(|_| unread())?;
            if let Some(path) = name {
                self.remember_image(i, path);
            }
        }
        self.layout = self.map_image(elf, self.image.base, Some(&named).filter(|n| !n.is_empty())).map_err(|_| unread())?;
        self.mem.hide_all();
        let name = args.name();
        let base_name = name.rsplit(|&c| c == b'/').next().unwrap_or(b"");
        self.th.comm = [0; 16];
        for (d, s) in self.th.comm.iter_mut().take(15).zip(base_name) {
            *d = *s;
        }
        self.brk_lo = self.image.hi;
        self.brk = self.image.hi;
        Ok(())
    }

    fn hold_images(&mut self, loaded: &Loaded, top: u64, stack_size: u64) -> Load<()> {
        let low_end = loaded.low_end;
        let short = || (ARMU_ERR_UNMAPPED, "the program and its stack do not fit guest memory".to_string());
        if self.brk_lo > low_end {
            return Err((ARMU_ERR_UNMAPPED, "the image leaves no room for the stack".to_string()));
        }
        // Alignment holes between load segments and below the stack have no mapping.
        if !abi!(self, true, false) {
            for (lo, seg) in self.vm.each() {
                if !self.mem.hold(lo, seg.end.abs_diff(lo)) {
                    return Err(short());
                }
                self.filed.push((lo, seg.end));
                if lo >= low_end {
                    self.maps.push((lo, seg.end));
                }
            }
        }
        let stack = if self.mem.fresh() {
            self.mem.free_bytes() >= stack_size && self.mem.hold(self.stack_lo, stack_size)
        } else {
            self.mem.take(self.stack_lo, stack_size)
        };
        if !stack {
            return Err(short());
        }
        for (lo, hi) in loaded.ranges {
            self.mem.load_done(lo, hi.saturating_sub(lo));
        }
        #[cfg(feature = "aarch32")]
        self.mem.protect(self.stack_lo, top, if self.image.exec_stack != 0 { 7 } else { 3 });
        self.mem.guard(self.stack_lo, top, if self.image.exec_stack != 0 { 7 } else { 3 });
        self.mem.started();
        Ok(())
    }

    fn stack_strings(&mut self, input: &Arguments<'_>, top: u64, interp_image: Option<ArmuElfImage>) -> Load<Stack> {
        let mut stack = Stack { sp: top, ok: true, words: Vec::new() };
        let (argv, envp, name) = (input.argv, input.envp, input.name());
        let mut random = [0u8; 16];
        if self.h.random(&mut random) < 0 {
            return Err((ARMU_ERR_ARG, "the host has no random bytes for AT_RANDOM".to_string()));
        }
        // The order of Linux, from the top: eight zero bytes, the name of the program, the strings of envp and of argv (ascending from argv[0], one
        // after the other), then below a multiple of 16 the platform and the random bytes.
        stack.push(self, &[0; 8], 1);
        let string = |a: &[u8]| {
            let mut z = a.to_vec();
            z.push(0);
            z
        };
        let at_execfn = stack.push(self, &string(name), 1);
        let mut envs: Vec<u64> = envp.iter().rev().map(|e| stack.push(self, &string(e), 1)).collect();
        envs.reverse();
        let mut args: Vec<u64> = argv.iter().rev().map(|a| stack.push(self, &string(a), 1)).collect();
        args.reverse();
        self.layout.env_end = at_execfn;
        self.layout.env_start = envs.first().copied().unwrap_or(at_execfn);
        self.layout.arg_start = args.first().copied().unwrap_or(self.layout.env_start);
        stack.push(self, &[], 16);
        let at_platform = stack.push(self, abi!(self, b"v8l\0", b"aarch64\0"), 1);
        let at_random = stack.push(self, &random, 1);
        stack.words = [byte_count(argv.len())].into_iter().chain(args).chain([0]).chain(envs).chain([0]).collect();
        let aux = self.auxiliary(interp_image, [at_platform, at_random, at_execfn]);
        stack.words.extend(aux.into_iter().flatten());
        self.auxv = aux.iter().flatten().flat_map(|w| arm_only!(w.to_le_bytes().into_iter().take(abi!(self, 4, 8)), w.to_le_bytes())).collect();
        Ok(stack)
    }

    fn auxiliary(&self, interp_image: Option<ArmuElfImage>, [at_platform, at_random, at_execfn]: [u64; 3]) -> [[u64; 2]; 19] {
        // The hwcaps are the core's answer for this engine (armu_engine_hwcaps), which comes from the feature table that also fills the ID registers, less the
        // bits absent from the reported release. The arm64 compat auxv also omits VFPD32 (bit 19), even with all 32 D registers available.
        let (all, all2) = self.core.hwcaps();
        let (hwcap, hwcap2) = abi!(self, (all & !(1 << 19), all2), table::visible_hwcaps(all, all2));
        [
            [AT_PHDR, self.image.phdr],
            [AT_PHENT, u64::from(self.image.phent)],
            [AT_PHNUM, u64::from(self.image.phnum)],
            [AT_PAGESZ, PAGE],
            [AT_BASE, interp_image.map_or(0, |i| i.base)],
            [AT_FLAGS, 0],
            [AT_ENTRY, self.image.entry],
            [AT_UID, u64::from(identity_state::creds(self)[0].real)],
            [AT_EUID, u64::from(self.uid)],
            [AT_GID, u64::from(identity_state::creds(self)[1].real)],
            [AT_EGID, u64::from(self.gid)],
            [AT_PLATFORM, at_platform],
            [AT_HWCAP, hwcap],
            [AT_CLKTCK, 100],
            [AT_SECURE, u64::from(identity_state::secure(self))],
            [AT_RANDOM, at_random],
            [AT_HWCAP2, hwcap2],
            [AT_EXECFN, at_execfn],
            [AT_NULL, 0],
        ]
    }

    fn remember_args(&mut self, args: &Arguments<'_>, elf: &dyn ElfSource) {
        let (argv, envp, execfn) = (args.argv, args.envp, args.execfn);
        self.psargs = argv.iter().map(|a| a.as_slice()).collect::<Vec<_>>().join(&b' ');
        self.psargs.truncate(80);
        let terminated = |strings: &[Vec<u8>]| -> Rc<[u8]> { strings.iter().flat_map(|s| s.iter().copied().chain([0])).collect::<Vec<u8>>().into() };
        (self.args, self.env) = (terminated(argv), terminated(envp));
        self.exe = if execfn.is_none() { self.exe_of_name(elf.size()) } else { Rc::from(&b""[..]) };
        self.remember_image(self.image, self.exe.clone());
    }

    fn stack_table(&mut self, stack: Stack, interp_image: Option<ArmuElfImage>) -> Load<()> {
        let Stack { sp, ok, words } = stack;
        // AAPCS64: sp is a multiple of 16 at the entry point. The table is not bounded by the strings pushed above (each one takes a byte, its word 8), so
        // the subtraction can run out of stack.
        let no_room = || (ARMU_ERR_UNMAPPED, "the arguments and the environment do not fit on the stack".to_string());
        let table = (byte_count(words.len())).saturating_mul(abi!(self, 4, 8));
        let sp = sp.checked_sub(table).map(|s| s & !15).filter(|&s| ok && s >= self.stack_lo.saturating_add(4096)).ok_or_else(no_room)?;
        let mut bytes = Vec::with_capacity(words.len().saturating_mul(8));
        for w in &words {
            abi!(self, bytes.extend_from_slice(&(uint(*w)).to_le_bytes()), bytes.extend_from_slice(&w.to_le_bytes()));
        }
        self.mem.write(sp, &bytes).ok_or_else(no_room)?;
        self.layout.sp = sp;
        crate::abi!(self, self.core.update_arm(|s| s.r[13] = uint(sp)), self.core.set_sp(sp));
        crate::abi!(self, (), self.core.set_pc(interp_image.map_or(self.image.entry, |i| i.entry)));
        self.record_loader_touches();
        Ok(())
    }
}

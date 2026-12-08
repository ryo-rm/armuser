// The writer of an ELF core file (include/armuser/elf.h, "Core files"): ET_CORE for AArch64, little endian, with the notes of Linux on arm64.
// It holds no part of the file but the piece it hands to the sink, and allocates nothing: the program headers and the notes are computed one at
// a time from the caller's lists, and the contents go a page at a time from the caller's reader. The lists come from the caller and may have been
// shaped by a guest (its mappings, its registers), so every count, offset and sum is checked, and a list the format cannot hold is an error code.
use crate::EngineMem;
use crate::{EHDR_SIZE, EM_AARCH64, PAGE, PHDR_SIZE, PT_LOAD};
use armuser_core::ffi::{RawEngine, ARMU_ERR_ARG, ARMU_ERR_SIZE, ARMU_OK};
use armuser_core::CpuState;
use core::ffi::{c_char, c_void};

const ET_CORE: u16 = 4;
const PT_NOTE: u32 = 4;
const PN_XNUM: u16 = 0xffff;
const SHDR_SIZE: usize = 64;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;
/// `NT_PRSTATUS`: the registers and ids of one thread.
pub const NT_PRSTATUS: u32 = 1;
/// `NT_FPREGSET`: the floating-point and SIMD registers of one thread.
pub const NT_FPREGSET: u32 = 2;
/// `NT_ARM_TLS`: TPIDR_EL0 of one thread, under the name `LINUX`.
pub const NT_ARM_TLS: u32 = 0x401;
// struct elf_prstatus and struct user_fpsimd_state of Linux on arm64.
const PRSTATUS_SIZE: usize = 392;
const PRSTATUS_REG: usize = 112;
const FPREGSET_SIZE: usize = 528;
// A note's name is short in every format a reader knows; a longer one is a mistake of the caller.
const NAME_MAX: usize = 64;

/// The protections of a range (`ARMU_PROT_*` of `mem.h`).
const PROT_ALL: u32 = 7;
/// `ARMU_ELF_CORE_EMPTY`: the range has no contents in the file (`p_filesz` 0).
pub const ARMU_ELF_CORE_EMPTY: u32 = 1;
/// `ARMU_ELF_CORE_ZERO`: what a reader returns for a page that reads as zeros, which the file leaves as a hole.
pub const ARMU_ELF_CORE_ZERO: i32 = 1;

/// One thread of the core: its registers and the ids of its `NT_PRSTATUS`.
#[derive(Clone, Copy)]
pub struct CoreThread<'a> {
    /// The registers.
    pub regs: &'a CpuState,
    /// `pr_pid`, the thread id.
    pub tid: i32,
    /// `pr_ppid`.
    pub ppid: i32,
    /// `pr_pgrp`.
    pub pgrp: i32,
    /// `pr_sid`.
    pub sid: i32,
    /// `pr_cursig` and `si_signo` of `pr_info`: the signal that stopped the thread, 0 for none.
    pub signal: i32,
    /// `si_code` of `pr_info`.
    pub code: i32,
    /// `pr_sigpend`.
    pub pending: u64,
    /// `pr_sighold`.
    pub blocked: u64,
}

/// One range of memory, a `PT_LOAD` segment: page aligned, with the protections of `mem.h`.
#[derive(Clone, Copy)]
pub struct CoreRange {
    /// The first address.
    pub start: u64,
    /// The size in bytes.
    pub size: u64,
    /// `ARMU_PROT_*`.
    pub prot: u32,
    /// `ARMU_ELF_CORE_EMPTY` or 0.
    pub flags: u32,
}

/// A note of the caller's, written after the `NT_PRSTATUS` of the first thread as Linux orders them.
#[derive(Clone, Copy)]
pub struct CoreNote<'a> {
    /// The name without its NUL: `CORE`, `LINUX` or one of the caller's own.
    pub name: &'a [u8],
    /// `n_type`.
    pub kind: u32,
    /// The descriptor.
    pub desc: &'a [u8],
}

/// Where the contents of a range come from.
pub trait CoreMemory {
    /// Fills `out`, one page, with the page at `addr`: `Ok(true)` when it did, `Ok(false)` for a page that reads as zeros (and then `out` is not
    /// looked at), `Err` with a negative code that ends the writing.
    fn page(&mut self, addr: u64, out: &mut [u8]) -> Result<bool, i32>;
}

/// Where the file goes: the bytes at an offset, in increasing order, with zeros between two pieces, and last an empty piece at the size of the
/// file. `Err` with a negative code ends the writing.
pub trait CoreSink {
    /// Takes the bytes of the file at `offset`.
    fn put(&mut self, offset: u64, bytes: &[u8]) -> Result<(), i32>;
}

fn align4(n: u64) -> Option<u64> {
    n.checked_add(3).map(|v| v & !3)
}
// The bytes of a note: its header, its name with the NUL and its descriptor, each padded to 4.
fn note_size(name: usize, desc: usize) -> Option<u64> {
    align4(name as u64 + 1)?.checked_add(align4(desc as u64)?)?.checked_add(12)
}

// The checked plan of a file: where the notes and the contents lie.
struct Plan {
    phnum: u64,
    notes_at: u64,
    notes_size: u64,
    data_at: u64,
    size: u64,
}

// The lists of a file, by index: slices for a Rust caller, the C arrays of the header for the C entry.
struct Lists<'l, 'a> {
    threads: usize,
    thread: &'l dyn Fn(usize) -> CoreThread<'a>,
    ranges: usize,
    range: &'l dyn Fn(usize) -> CoreRange,
    notes: usize,
    note: &'l dyn Fn(usize) -> CoreNote<'a>,
}

fn plan(l: &Lists) -> Result<Plan, i32> {
    if l.threads == 0 {
        return Err(ARMU_ERR_ARG);
    }
    let mut end = 0u64;
    for i in 0..l.ranges {
        let r = (l.range)(i);
        let last = r.start.checked_add(r.size).ok_or(ARMU_ERR_ARG)?;
        if r.size == 0
            || !r.start.is_multiple_of(PAGE)
            || !r.size.is_multiple_of(PAGE)
            || r.prot & !PROT_ALL != 0
            || r.flags & !ARMU_ELF_CORE_EMPTY != 0
        {
            return Err(ARMU_ERR_ARG);
        }
        if i != 0 && r.start < end {
            return Err(ARMU_ERR_ARG);
        }
        end = last;
    }
    let per_thread = note_size(4, PRSTATUS_SIZE).zip(note_size(4, FPREGSET_SIZE)).zip(note_size(5, 8));
    let per_thread = per_thread.and_then(|((a, b), c)| a.checked_add(b)?.checked_add(c)).ok_or(ARMU_ERR_ARG)?;
    let mut notes_size = per_thread.checked_mul(l.threads as u64).ok_or(ARMU_ERR_ARG)?;
    for n in (0..l.notes).map(l.note) {
        if n.name.is_empty() || n.name.len() > NAME_MAX || n.name.contains(&0) || u32::try_from(n.desc.len()).is_err() {
            return Err(ARMU_ERR_ARG);
        }
        notes_size = note_size(n.name.len(), n.desc.len()).and_then(|s| notes_size.checked_add(s)).ok_or(ARMU_ERR_ARG)?;
    }
    let phnum = (l.ranges as u64).checked_add(1).filter(|&n| n <= u32::MAX as u64).ok_or(ARMU_ERR_ARG)?;
    let shdr = if phnum >= PN_XNUM as u64 { SHDR_SIZE as u64 } else { 0 };
    let notes_at = (phnum * PHDR_SIZE as u64).checked_add(EHDR_SIZE as u64 + shdr).ok_or(ARMU_ERR_ARG)?;
    let data_at = notes_at.checked_add(notes_size).and_then(|e| e.checked_add(PAGE - 1)).ok_or(ARMU_ERR_ARG)? & !(PAGE - 1);
    let mut size = data_at;
    for r in (0..l.ranges).map(l.range).filter(|r| r.flags & ARMU_ELF_CORE_EMPTY == 0) {
        size = size.checked_add(r.size).ok_or(ARMU_ERR_ARG)?;
    }
    Ok(Plan { phnum, notes_at, notes_size, data_at, size })
}

// Writes into a buffer at a moving position; the callers size the buffer for what they put.
struct Put<'a> {
    b: &'a mut [u8],
    at: usize,
}
impl Put<'_> {
    fn bytes(&mut self, v: &[u8]) {
        if let Some(d) = self.at.checked_add(v.len()).and_then(|e| self.b.get_mut(self.at..e)) {
            d.copy_from_slice(v);
        }
        self.at = self.at.saturating_add(v.len());
    }
    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
}

// Hands the sink one note: the header, the name and the descriptor, the last two padded to 4. at moves past it.
fn put_note(sink: &mut dyn CoreSink, at: &mut u64, name: &[u8], kind: u32, desc: &[u8]) -> Result<(), i32> {
    let mut head = [0u8; 12 + NAME_MAX + 4];
    let name_room = align4(name.len() as u64 + 1).ok_or(ARMU_ERR_ARG)? as usize;
    let mut p = Put { b: &mut head, at: 0 };
    p.u32(name.len() as u32 + 1);
    p.u32(u32::try_from(desc.len()).map_err(|_| ARMU_ERR_ARG)?);
    p.u32(kind);
    p.bytes(name);
    let head = head.get(..12 + name_room).ok_or(ARMU_ERR_ARG)?;
    sink.put(*at, head)?;
    *at += head.len() as u64;
    if !desc.is_empty() {
        sink.put(*at, desc)?;
    }
    *at = align4(*at + desc.len() as u64).ok_or(ARMU_ERR_ARG)?;
    Ok(())
}

fn prstatus(t: &CoreThread) -> [u8; PRSTATUS_SIZE] {
    let mut b = [0u8; PRSTATUS_SIZE];
    let mut p = Put { b: &mut b, at: 0 };
    p.u32(t.signal as u32);
    p.u32(t.code as u32);
    p.u32(0);
    p.u16(t.signal as u16);
    p.at = 16;
    p.u64(t.pending);
    p.u64(t.blocked);
    for id in [t.tid, t.ppid, t.pgrp, t.sid] {
        p.u32(id as u32);
    }
    p.at = PRSTATUS_REG;
    for x in t.regs.x {
        p.u64(x);
    }
    p.u64(t.regs.pc);
    p.u64(t.regs.pstate as u64);
    p.u32(1);
    b
}

fn fpregset(t: &CoreThread) -> [u8; FPREGSET_SIZE] {
    let mut b = [0u8; FPREGSET_SIZE];
    let mut p = Put { b: &mut b, at: 0 };
    for v in &t.regs.v {
        p.bytes(v);
    }
    p.u32(t.regs.fpsr);
    p.u32(t.regs.fpcr);
    b
}

fn flags_of(prot: u32) -> u32 {
    (if prot & 1 != 0 { PF_R } else { 0 }) | (if prot & 2 != 0 { PF_W } else { 0 }) | (if prot & 4 != 0 { PF_X } else { 0 })
}

/// Writes the core file of `threads` and `ranges`, with the caller's `notes` after the `NT_PRSTATUS` of the first thread, and returns its size.
/// Each thread has `NT_PRSTATUS`, `NT_FPREGSET` and `NT_ARM_TLS`. A range is a `PT_LOAD` segment whose contents `mem` gives page by page, and a page
/// that reads as zeros is a hole of the file, which the sink sees as a gap between two pieces. `Err` is an `ARMU_ERR_*` code, `ARMU_ERR_ARG` for lists
/// the format cannot hold (no thread, ranges that are not page aligned, empty, out of order or overlapping, a note name that is empty, longer than 64
/// bytes or holds a NUL), or the code of the reader or the sink.
pub fn write_core(
    threads: &[CoreThread],
    ranges: &[CoreRange],
    notes: &[CoreNote],
    mem: &mut dyn CoreMemory,
    sink: &mut dyn CoreSink,
) -> Result<u64, i32> {
    let (thread, range, note) = (|i| threads[i], |i| ranges[i], |i| notes[i]);
    let l = Lists { threads: threads.len(), thread: &thread, ranges: ranges.len(), range: &range, notes: notes.len(), note: &note };
    write_lists(&l, mem, sink)
}

fn write_lists(l: &Lists, mem: &mut dyn CoreMemory, sink: &mut dyn CoreSink) -> Result<u64, i32> {
    let plan = plan(l)?;
    let mut head = [0u8; EHDR_SIZE];
    let mut p = Put { b: &mut head, at: 0 };
    p.bytes(b"\x7fELF\x02\x01\x01");
    p.at = 16;
    p.u16(ET_CORE);
    p.u16(EM_AARCH64);
    p.u32(1);
    p.u64(0);
    p.u64(EHDR_SIZE as u64);
    let xnum = plan.phnum >= PN_XNUM as u64;
    p.u64(if xnum { plan.notes_at - SHDR_SIZE as u64 } else { 0 });
    p.u32(0);
    p.u16(EHDR_SIZE as u16);
    p.u16(PHDR_SIZE as u16);
    p.u16(if xnum { PN_XNUM } else { plan.phnum as u16 });
    p.u16(if xnum { SHDR_SIZE as u16 } else { 0 });
    p.u16(xnum as u16);
    p.u16(0);
    sink.put(0, &head)?;
    let mut at = EHDR_SIZE as u64;
    let mut ph = [0u8; PHDR_SIZE];
    let mut phdr = |sink: &mut dyn CoreSink, at: &mut u64, v: [u64; 6], kind: u32, flags: u32| -> Result<(), i32> {
        let mut p = Put { b: &mut ph, at: 0 };
        p.u32(kind);
        p.u32(flags);
        for x in v {
            p.u64(x);
        }
        sink.put(*at, &ph)?;
        *at += PHDR_SIZE as u64;
        Ok(())
    };
    phdr(sink, &mut at, [plan.notes_at, 0, 0, plan.notes_size, 0, 4], PT_NOTE, 0)?;
    let mut data = plan.data_at;
    for r in (0..l.ranges).map(l.range) {
        let filesz = if r.flags & ARMU_ELF_CORE_EMPTY != 0 { 0 } else { r.size };
        phdr(sink, &mut at, [data, r.start, 0, filesz, r.size, PAGE], PT_LOAD, flags_of(r.prot))?;
        data += filesz;
    }
    if xnum {
        // Extended numbering (elf(5), PN_XNUM): section header 0 holds the number of program headers in sh_info.
        let mut sh = [0u8; SHDR_SIZE];
        let mut p = Put { b: &mut sh, at: 44 };
        p.u32(plan.phnum as u32);
        sink.put(at, &sh)?;
        at += SHDR_SIZE as u64;
    }
    for i in 0..l.threads {
        let t = &(l.thread)(i);
        put_note(sink, &mut at, b"CORE", NT_PRSTATUS, &prstatus(t))?;
        if i == 0 {
            for n in (0..l.notes).map(l.note) {
                put_note(sink, &mut at, n.name, n.kind, n.desc)?;
            }
        }
        put_note(sink, &mut at, b"CORE", NT_FPREGSET, &fpregset(t))?;
        put_note(sink, &mut at, b"LINUX", NT_ARM_TLS, &t.regs.tpidr_el0.to_le_bytes())?;
    }
    let mut page = [0u8; PAGE as usize];
    let mut data = plan.data_at;
    for r in (0..l.ranges).map(l.range).filter(|r| r.flags & ARMU_ELF_CORE_EMPTY == 0) {
        let mut off = 0;
        while off < r.size {
            if mem.page(r.start + off, &mut page)? && page.iter().any(|&b| b != 0) {
                sink.put(data + off, &page)?;
            }
            off += PAGE;
        }
        data += r.size;
    }
    sink.put(plan.size, &[])?;
    Ok(plan.size)
}

// The C entry (include/armuser/elf.h, "Core files"): the structures as the header declares them, and pointers made slices here.
type ReadFn = unsafe extern "C" fn(user: *mut c_void, addr: u64, page: *mut c_void) -> i32;
type SinkFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, bytes: *const c_void, n: usize) -> i32;

/// `armu_elf_core_thread`.
#[repr(C)]
pub struct ArmuElfCoreThread {
    state: *const CpuState,
    tid: i32,
    ppid: i32,
    pgrp: i32,
    sid: i32,
    signal: i32,
    code: i32,
    pending: u64,
    blocked: u64,
    reserved: [u64; 4],
}
/// `armu_elf_core_range`.
#[repr(C)]
pub struct ArmuElfCoreRange {
    start: u64,
    size: u64,
    prot: u32,
    flags: u32,
}
/// `armu_elf_core_note`.
#[repr(C)]
pub struct ArmuElfCoreNote {
    name: *const c_char,
    desc: *const c_void,
    size: usize,
    kind: u32,
    reserved: u32,
}
/// `armu_elf_core`.
#[repr(C)]
pub struct ArmuElfCore {
    size: u32,
    reserved: u32,
    threads: *const ArmuElfCoreThread,
    thread_count: usize,
    ranges: *const ArmuElfCoreRange,
    range_count: usize,
    notes: *const ArmuElfCoreNote,
    note_count: usize,
    read: Option<ReadFn>,
    read_user: *mut c_void,
}
const W: usize = core::mem::size_of::<usize>();
const _: () = assert!(
    core::mem::size_of::<ArmuElfCoreThread>() == 80
        && core::mem::offset_of!(ArmuElfCoreThread, pending) == 32
        && core::mem::size_of::<ArmuElfCoreRange>() == 24
        && core::mem::size_of::<ArmuElfCoreNote>() == 3 * W + 8
        && core::mem::size_of::<ArmuElfCore>() == 8 + 8 * W
);
// The most threads, ranges and notes one call takes in a C array: the lists a run can have, with room.
const LIST_MAX: usize = 1 << 24;

// A reader: the caller's function, or armu_mem_read of the engine.
struct CRead {
    read: Option<ReadFn>,
    user: *mut c_void,
    mem: Option<EngineMem>,
}
impl CoreMemory for CRead {
    #[allow(unsafe_code)]
    fn page(&mut self, addr: u64, out: &mut [u8]) -> Result<bool, i32> {
        if let Some(f) = self.read {
            // out is one page of the writer's, which the header promises the function.
            return match unsafe { f(self.user, addr, out.as_mut_ptr() as *mut c_void) } {
                ARMU_OK => Ok(true),
                ARMU_ELF_CORE_ZERO => Ok(false),
                r if r < 0 => Err(r),
                _ => Err(ARMU_ERR_ARG),
            };
        }
        self.mem.as_ref().ok_or(ARMU_ERR_ARG)?.read(addr, out).map(|()| true)
    }
}
struct CSink {
    sink: SinkFn,
    user: *mut c_void,
}
impl CoreSink for CSink {
    #[allow(unsafe_code)]
    fn put(&mut self, offset: u64, bytes: &[u8]) -> Result<(), i32> {
        match unsafe { (self.sink)(self.user, offset, bytes.as_ptr() as *const c_void, bytes.len()) } {
            ARMU_OK => Ok(()),
            r if r < 0 => Err(r),
            _ => Err(ARMU_ERR_ARG),
        }
    }
}

#[allow(unsafe_code)]
unsafe fn list<'a, T>(p: *const T, n: usize) -> Result<&'a [T], i32> {
    match (p.is_null(), n) {
        (_, 0) => Ok(&[]),
        (false, n) if n <= LIST_MAX => Ok(core::slice::from_raw_parts(p, n)),
        _ => Err(ARMU_ERR_ARG),
    }
}

/// `armu_elf_core_write` of `include/armuser/elf.h`.
///
/// # Safety
/// The pointers are as the header says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_elf_core_write(
    e: *mut RawEngine,
    core: *const ArmuElfCore,
    sink: Option<SinkFn>,
    user: *mut c_void,
    size: *mut u64,
) -> i32 {
    let (Some(sink), false) = (sink, core.is_null()) else { return ARMU_ERR_ARG };
    // The structure is read by its size, as armu_so_config is: a member the caller's structure lacks is 0, and a tail past this library's is 0.
    let given = (*core).size as usize;
    let known = core::mem::size_of::<ArmuElfCore>();
    if given < known || given > 65536 {
        return ARMU_ERR_SIZE;
    }
    let raw = core as *const u8;
    if (known..given).any(|i| *raw.add(i) != 0) {
        return ARMU_ERR_SIZE;
    }
    let c = &*core;
    if c.reserved != 0 || (c.read.is_none() && e.is_null()) {
        return ARMU_ERR_ARG;
    }
    let run = || -> Result<u64, i32> {
        let ts = list(c.threads, c.thread_count)?;
        let rs = list(c.ranges, c.range_count)?;
        let ns = list(c.notes, c.note_count)?;
        let mut regs_ok = true;
        for t in ts {
            regs_ok &= !t.state.is_null() && t.reserved == [0; 4];
        }
        for n in ns {
            regs_ok &= !n.name.is_null() && n.reserved == 0 && (n.size == 0 || !n.desc.is_null());
        }
        if !regs_ok {
            return Err(ARMU_ERR_ARG);
        }
        let thread = |i: usize| -> CoreThread {
            let t = &ts[i];
            CoreThread {
                regs: &*t.state,
                tid: t.tid,
                ppid: t.ppid,
                pgrp: t.pgrp,
                sid: t.sid,
                signal: t.signal,
                code: t.code,
                pending: t.pending,
                blocked: t.blocked,
            }
        };
        let range = |i: usize| -> CoreRange {
            let r = &rs[i];
            CoreRange { start: r.start, size: r.size, prot: r.prot, flags: r.flags }
        };
        let note = |i: usize| -> CoreNote {
            let n = &ns[i];
            let mut k = 0;
            while k <= NAME_MAX && *n.name.add(k) != 0 {
                k += 1;
            }
            let desc: &[u8] = if n.size == 0 { &[] } else { core::slice::from_raw_parts(n.desc as *const u8, n.size) };
            // A name longer than NAME_MAX is cut one past it, which the plan refuses.
            CoreNote { name: core::slice::from_raw_parts(n.name as *const u8, k), kind: n.kind, desc }
        };
        let mut mem = CRead { read: c.read, user: c.read_user, mem: (!e.is_null()).then(|| EngineMem::new(e)) };
        let mut out = CSink { sink, user };
        let l = Lists { threads: ts.len(), thread: &thread, ranges: rs.len(), range: &range, notes: ns.len(), note: &note };
        write_lists(&l, &mut mem, &mut out)
    };
    match run() {
        Ok(n) => {
            if !size.is_null() {
                size.write(n);
            }
            ARMU_OK
        }
        Err(code) => code,
    }
}

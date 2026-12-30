// The reader of an ELF core file (include/armuser/elf.h, "Core files"): ET_CORE for AArch64, little endian, as armu_elf_core_write and Linux on arm64
// write it. The file is untrusted and the reader holds none of it: it asks the caller for the bytes at an offset, a header or a note at a time, and
// allocates nothing. open checks the whole structure once (the headers, every segment and every note) so that what the reader hands out later lies
// inside the file and needs no second check: segments page aligned, in increasing order, without overlap, their contents inside the file; notes
// that fit their segment; counts bounded.
use crate::EngineMem;
use crate::{le16, le32, le64, EHDR_SIZE, EM_AARCH64, PAGE, PHDR_SIZE, PT_LOAD};
use armuser_core::ffi::{RawEngine, ARMU_ERR_ARG, ARMU_ERR_FORMAT, ARMU_ERR_UNIMPL, ARMU_OK};
use armuser_core::CpuState;
use core::ffi::c_void;

const ET_CORE: u16 = 4;
const PT_NOTE: u32 = 4;
const PN_XNUM: u16 = 0xffff;
const SHDR_SIZE: u64 = 64;
const PRSTATUS_SIZE: u64 = 392;
const PRSTATUS_REG: usize = 112;
const FPREGSET_SIZE: u64 = 528;
/// The most program headers a core may have: as many as the writer takes in one call.
pub const CORE_SEGMENTS_MAX: u64 = 1 << 24;
/// The most notes a core may have.
pub const CORE_NOTES_MAX: u64 = 1 << 20;
/// The longest note name the reader tells apart; a longer one is handed out with an empty name.
pub const CORE_NAME_MAX: usize = 64;
// The flags of pstate that a cpu state holds (cpu.h): N, Z, C, V and DIT.
const PSTATE_KEPT: u64 = 0xf100_0000;

/// Where a reader gets the bytes of a core file.
pub trait CoreFile {
    /// Fills `out` with the bytes at `offset`; the reader asks only for bytes inside the size it was given. `Err` is a negative code, which the
    /// reader returns as it is.
    fn read(&mut self, offset: u64, out: &mut [u8]) -> Result<(), i32>;
}

/// A `PT_LOAD` segment of a core: a range of memory and where its contents lie in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreSegment {
    /// The first address, a multiple of 4096.
    pub start: u64,
    /// The size in bytes, a multiple of 4096 and not 0.
    pub size: u64,
    /// `ARMU_PROT_*` of `mem.h`, from `p_flags`.
    pub prot: u32,
    /// Where the contents begin in the file.
    pub offset: u64,
    /// The bytes of the range the file holds, from its start (`p_filesz`, at most `size`); the rest reads as zeros.
    pub filesz: u64,
}

/// A note of a core: its name, its type and where its descriptor lies in the file.
#[derive(Clone, Copy)]
pub struct CoreNoteAt {
    name: [u8; CORE_NAME_MAX],
    name_len: usize,
    /// `n_type`.
    pub kind: u32,
    /// Where the descriptor begins in the file.
    pub offset: u64,
    /// The bytes of the descriptor (`n_descsz`).
    pub size: u64,
}
impl CoreNoteAt {
    /// The name without its NUL; empty for a name longer than 64 bytes.
    pub fn name(&self) -> &[u8] {
        self.name.get(..self.name_len).unwrap_or(&[])
    }
}

/// One thread of a core: its registers and what its `NT_PRSTATUS` says.
pub struct CoreThreadState {
    /// x0 to x30, sp, pc and pstate (`NT_PRSTATUS`), v0 to v31, fpsr and fpcr (`NT_FPREGSET`), tpidr_el0 (`NT_ARM_TLS`). A register the core has
    /// no note for is 0; pstate keeps N, Z, C, V and DIT.
    pub regs: CpuState,
    /// `pr_pid`.
    pub tid: i32,
    /// `pr_ppid`.
    pub ppid: i32,
    /// `pr_pgrp`.
    pub pgrp: i32,
    /// `pr_sid`.
    pub sid: i32,
    /// `pr_cursig`.
    pub signal: i32,
    /// `pr_sigpend`.
    pub pending: u64,
    /// `pr_sighold`.
    pub blocked: u64,
}

/// A core file whose structure was checked: what [`CoreReader::open`] found.
#[derive(Clone, Copy)]
pub struct CoreReader {
    size: u64,
    phoff: u64,
    phnum: u64,
    segments: u64,
    notes: u64,
    threads: u64,
}

/// A cpu state of zeros.
pub fn zero_state() -> CpuState {
    CpuState { x: [0; 32], pc: 0, tpidr_el0: 0, tpidrro_el0: 0, pstate: 0, fpcr: 0, fpsr: 0, pad: [0; 3], v: [[0; 16]; 32], reserved: [0; 26] }
}

fn align4(n: u64) -> Option<u64> {
    n.checked_add(3).map(|v| v & !3)
}

fn prot_of(flags: u32) -> u32 {
    (if flags & 4 != 0 { 1 } else { 0 }) | (if flags & 2 != 0 { 2 } else { 0 }) | (if flags & 1 != 0 { 4 } else { 0 })
}

struct Phdr {
    kind: u32,
    flags: u32,
    offset: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
}

impl CoreReader {
    /// Checks the core file of `size` bytes that `f` reads. `Err` is `ARMU_ERR_UNIMPL` for an ELF file that is no little-endian AArch64 ELF64 core,
    /// `ARMU_ERR_FORMAT` for a file that is not one or whose structure is broken (a header, a segment or a note outside the file, segments out of
    /// order, overlapping or not page aligned, contents of more bytes together than the file, more than [`CORE_SEGMENTS_MAX`] program headers or
    /// [`CORE_NOTES_MAX`] notes, no thread, a `NT_PRSTATUS` of another size), or the code of `f`.
    pub fn open(f: &mut dyn CoreFile, size: u64) -> Result<CoreReader, i32> {
        if size < EHDR_SIZE as u64 {
            return Err(ARMU_ERR_FORMAT);
        }
        let mut h = [0u8; EHDR_SIZE];
        f.read(0, &mut h)?;
        if h.get(..4) != Some(&b"\x7fELF"[..]) {
            return Err(ARMU_ERR_FORMAT);
        }
        if h[4] != 2 || h[5] != 1 || le16(&h, 18) != Some(EM_AARCH64) || le16(&h, 16) != Some(ET_CORE) {
            return Err(ARMU_ERR_UNIMPL);
        }
        let phoff = le64(&h, 32).ok_or(ARMU_ERR_FORMAT)?;
        let shoff = le64(&h, 40).ok_or(ARMU_ERR_FORMAT)?;
        let phent = le16(&h, 54).ok_or(ARMU_ERR_FORMAT)?;
        let mut phnum = le16(&h, 56).ok_or(ARMU_ERR_FORMAT)? as u64;
        if phent as usize != PHDR_SIZE {
            return Err(ARMU_ERR_FORMAT);
        }
        if phnum == PN_XNUM as u64 {
            // Extended numbering (elf(5)): section header 0 holds the number in sh_info.
            if le16(&h, 58) != Some(SHDR_SIZE as u16) || shoff.checked_add(SHDR_SIZE).is_none_or(|e| e > size) {
                return Err(ARMU_ERR_FORMAT);
            }
            let mut sh = [0u8; SHDR_SIZE as usize];
            f.read(shoff, &mut sh)?;
            phnum = le32(&sh, 44).ok_or(ARMU_ERR_FORMAT)? as u64;
        }
        if phnum == 0 || phnum > CORE_SEGMENTS_MAX || phnum.checked_mul(PHDR_SIZE as u64).and_then(|n| n.checked_add(phoff)).is_none_or(|e| e > size)
        {
            return Err(ARMU_ERR_FORMAT);
        }
        let mut r = CoreReader { size, phoff, phnum, segments: 0, notes: 0, threads: 0 };
        let mut end = 0u64;
        let (mut segments, mut notes, mut threads) = (0u64, 0u64, 0u64);
        // Contents that share bytes would let the work of a reader pass the size of the file.
        let mut left = size;
        r.phdrs(f, &mut |f, ph| {
            if matches!(ph.kind, PT_LOAD | PT_NOTE) {
                left = left.checked_sub(ph.filesz).ok_or(ARMU_ERR_FORMAT)?;
            }
            match ph.kind {
                PT_LOAD => {
                    let last = ph.vaddr.checked_add(ph.memsz).ok_or(ARMU_ERR_FORMAT)?;
                    let inside = ph.offset.checked_add(ph.filesz).is_some_and(|e| e <= size);
                    if ph.memsz == 0
                        || !ph.vaddr.is_multiple_of(PAGE)
                        || !ph.memsz.is_multiple_of(PAGE)
                        || ph.filesz > ph.memsz
                        || !inside
                        || (segments != 0 && ph.vaddr < end)
                    {
                        return Err(ARMU_ERR_FORMAT);
                    }
                    end = last;
                    segments += 1;
                }
                PT_NOTE => {
                    if ph.offset.checked_add(ph.filesz).is_none_or(|e| e > size) {
                        return Err(ARMU_ERR_FORMAT);
                    }
                    walk(f, ph.offset, ph.filesz, &mut |_, n| {
                        notes += 1;
                        if notes > CORE_NOTES_MAX {
                            return Err(ARMU_ERR_FORMAT);
                        }
                        if n.name() == b"CORE" && n.kind == crate::NT_PRSTATUS {
                            if n.size != PRSTATUS_SIZE {
                                return Err(ARMU_ERR_FORMAT);
                            }
                            threads += 1;
                        }
                        Ok(true)
                    })?;
                }
                _ => {}
            }
            Ok(true)
        })?;
        if threads == 0 {
            return Err(ARMU_ERR_FORMAT);
        }
        (r.segments, r.notes, r.threads) = (segments, notes, threads);
        Ok(r)
    }
    /// The size of the file.
    pub fn size(&self) -> u64 {
        self.size
    }
    /// The number of `PT_LOAD` segments.
    pub fn segments(&self) -> u64 {
        self.segments
    }
    /// The number of notes.
    pub fn notes(&self) -> u64 {
        self.notes
    }
    /// The number of threads: the notes `NT_PRSTATUS` named `CORE`.
    pub fn threads(&self) -> u64 {
        self.threads
    }

    // Calls visit for each program header, reading them sixteen at a time, until it returns Ok(false).
    fn phdrs(&self, f: &mut dyn CoreFile, visit: &mut dyn FnMut(&mut dyn CoreFile, Phdr) -> Result<bool, i32>) -> Result<(), i32> {
        const BATCH: u64 = 16;
        let mut buf = [0u8; BATCH as usize * PHDR_SIZE];
        let mut i = 0u64;
        while i < self.phnum {
            let n = (self.phnum - i).min(BATCH);
            let bytes = buf.get_mut(..n as usize * PHDR_SIZE).ok_or(ARMU_ERR_FORMAT)?;
            f.read(self.phoff + i * PHDR_SIZE as u64, bytes)?;
            for k in 0..n as usize {
                let at = k * PHDR_SIZE;
                let b = &*bytes;
                let ph = (|| {
                    Some(Phdr {
                        kind: le32(b, at)?,
                        flags: le32(b, at + 4)?,
                        offset: le64(b, at + 8)?,
                        vaddr: le64(b, at + 16)?,
                        filesz: le64(b, at + 32)?,
                        memsz: le64(b, at + 40)?,
                    })
                })()
                .ok_or(ARMU_ERR_FORMAT)?;
                if !visit(f, ph)? {
                    return Ok(());
                }
            }
            i += n;
        }
        Ok(())
    }

    /// Calls `visit` for each `PT_LOAD` segment in address order.
    pub fn each_segment(&self, f: &mut dyn CoreFile, visit: &mut dyn FnMut(&mut dyn CoreFile, CoreSegment) -> Result<(), i32>) -> Result<(), i32> {
        self.phdrs(f, &mut |f, ph| {
            if ph.kind == PT_LOAD {
                visit(f, CoreSegment { start: ph.vaddr, size: ph.memsz, prot: prot_of(ph.flags), offset: ph.offset, filesz: ph.filesz })?;
            }
            Ok(true)
        })
    }

    /// Calls `visit` for each note in the order of the file, until it returns `Ok(false)`.
    pub fn each_note(&self, f: &mut dyn CoreFile, visit: &mut dyn FnMut(&mut dyn CoreFile, &CoreNoteAt) -> Result<bool, i32>) -> Result<(), i32> {
        let mut go = true;
        self.phdrs(f, &mut |f, ph| {
            if ph.kind == PT_NOTE {
                walk(f, ph.offset, ph.filesz, &mut |f, n| {
                    go = visit(f, n)?;
                    Ok(go)
                })?;
            }
            Ok(go)
        })
    }

    /// Thread `i`, counted from 0 in the order of the file: its `NT_PRSTATUS` and the `NT_FPREGSET` and `NT_ARM_TLS` that follow it before the
    /// next `NT_PRSTATUS`. `ARMU_ERR_ARG` for an `i` past the last thread; `ARMU_ERR_FORMAT` for a `NT_FPREGSET` shorter than 528 bytes or a
    /// `NT_ARM_TLS` shorter than 8.
    pub fn thread(&self, f: &mut dyn CoreFile, i: u64) -> Result<CoreThreadState, i32> {
        if i >= self.threads {
            return Err(ARMU_ERR_ARG);
        }
        let mut t = zero_thread();
        let mut seen = 0u64;
        self.each_note(f, &mut |f, n| {
            let prstatus = n.name() == b"CORE" && n.kind == crate::NT_PRSTATUS;
            if prstatus {
                seen += 1;
                if seen > i + 1 {
                    return Ok(false);
                }
            }
            if seen != i + 1 {
                return Ok(true);
            }
            thread_note(&mut t, f, n)?;
            Ok(true)
        })?;
        Ok(t)
    }

    /// Calls `visit` for each thread in the order of the file, with what [`CoreReader::thread`] gives, in one walk of the notes.
    pub fn each_thread(&self, f: &mut dyn CoreFile, visit: &mut dyn FnMut(CoreThreadState) -> Result<(), i32>) -> Result<(), i32> {
        let mut cur: Option<CoreThreadState> = None;
        self.each_note(f, &mut |f, n| {
            if n.name() == b"CORE" && n.kind == crate::NT_PRSTATUS {
                if let Some(done) = cur.take() {
                    visit(done)?;
                }
                cur = Some(zero_thread());
            }
            if let Some(t) = cur.as_mut() {
                thread_note(t, f, n)?;
            }
            Ok(true)
        })?;
        match cur {
            Some(last) => visit(last),
            None => Ok(()),
        }
    }
}

fn zero_thread() -> CoreThreadState {
    CoreThreadState { regs: zero_state(), tid: 0, ppid: 0, pgrp: 0, sid: 0, signal: 0, pending: 0, blocked: 0 }
}

// What note n says of the thread t.
fn thread_note(t: &mut CoreThreadState, f: &mut dyn CoreFile, n: &CoreNoteAt) -> Result<(), i32> {
    if n.name() == b"CORE" && n.kind == crate::NT_PRSTATUS {
        let mut b = [0u8; PRSTATUS_SIZE as usize];
        f.read(n.offset, &mut b)?;
        let w = |at: usize| le64(&b, at).unwrap_or(0);
        let d = |at: usize| le32(&b, at).unwrap_or(0) as i32;
        t.signal = le16(&b, 12).unwrap_or(0) as i32;
        (t.pending, t.blocked) = (w(16), w(24));
        (t.tid, t.ppid, t.pgrp, t.sid) = (d(32), d(36), d(40), d(44));
        for (k, x) in t.regs.x.iter_mut().enumerate() {
            *x = w(PRSTATUS_REG + 8 * k);
        }
        t.regs.pc = w(PRSTATUS_REG + 8 * 32);
        t.regs.pstate = (w(PRSTATUS_REG + 8 * 33) & PSTATE_KEPT) as u32;
    } else if n.name() == b"CORE" && n.kind == crate::NT_FPREGSET {
        if n.size < FPREGSET_SIZE {
            return Err(ARMU_ERR_FORMAT);
        }
        let mut b = [0u8; FPREGSET_SIZE as usize];
        f.read(n.offset, &mut b)?;
        for (k, v) in t.regs.v.iter_mut().enumerate() {
            v.copy_from_slice(crate::bytes(&b, 16 * k, 16).ok_or(ARMU_ERR_FORMAT)?);
        }
        t.regs.fpsr = le32(&b, 512).unwrap_or(0);
        t.regs.fpcr = le32(&b, 516).unwrap_or(0);
    } else if n.name() == b"LINUX" && n.kind == crate::NT_ARM_TLS {
        if n.size < 8 {
            return Err(ARMU_ERR_FORMAT);
        }
        let mut b = [0u8; 8];
        f.read(n.offset, &mut b)?;
        t.regs.tpidr_el0 = le64(&b, 0).unwrap_or(0);
    }
    Ok(())
}

// Calls visit for each note of the note segment [offset, offset + size), which lies inside the file. A note that does not fit the segment is
// ARMU_ERR_FORMAT; padding after the last note is allowed.
fn walk(f: &mut dyn CoreFile, offset: u64, size: u64, visit: &mut dyn FnMut(&mut dyn CoreFile, &CoreNoteAt) -> Result<bool, i32>) -> Result<(), i32> {
    let end = offset.checked_add(size).ok_or(ARMU_ERR_FORMAT)?;
    let mut at = offset;
    while end - at >= 12 {
        let mut h = [0u8; 12];
        f.read(at, &mut h)?;
        let (namesz, descsz, kind) = (le32(&h, 0).unwrap_or(0) as u64, le32(&h, 4).unwrap_or(0) as u64, le32(&h, 8).unwrap_or(0));
        let name_at = at + 12;
        let desc_at = align4(namesz).and_then(|n| name_at.checked_add(n)).ok_or(ARMU_ERR_FORMAT)?;
        let desc_end = desc_at.checked_add(descsz).filter(|&e| e <= end).ok_or(ARMU_ERR_FORMAT)?;
        let mut n = CoreNoteAt { name: [0; CORE_NAME_MAX], name_len: 0, kind, offset: desc_at, size: descsz };
        // The name holds its NUL in namesz; a name without one, or longer than the reader tells apart, has no name here.
        if (1..=CORE_NAME_MAX as u64 + 1).contains(&namesz) {
            let mut raw = [0u8; CORE_NAME_MAX + 1];
            let raw = raw.get_mut(..namesz as usize).ok_or(ARMU_ERR_FORMAT)?;
            f.read(name_at, raw)?;
            if let Some((0, name)) = raw.split_last() {
                if !name.contains(&0) {
                    n.name.get_mut(..name.len()).ok_or(ARMU_ERR_FORMAT)?.copy_from_slice(name);
                    n.name_len = name.len();
                }
            }
        }
        if !visit(f, &n)? {
            return Ok(());
        }
        at = align4(desc_end).ok_or(ARMU_ERR_FORMAT)?.min(end);
    }
    Ok(())
}

// The C entry (include/armuser/elf.h, "Core files"): a core used alone, its memory and one thread's registers in an engine.
type FileFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32;

/// The caller's function of a C entry as a [`CoreFile`].
pub struct CFile {
    read: FileFn,
    user: *mut c_void,
}
impl CFile {
    /// The function and its user pointer.
    ///
    /// # Safety
    /// The function must take the user pointer and fill `n` bytes at `dst` while the value is used, as `include/armuser/elf.h` says.
    #[allow(unsafe_code)]
    pub unsafe fn new(read: FileFn, user: *mut c_void) -> CFile {
        CFile { read, user }
    }
}
impl CoreFile for CFile {
    #[allow(unsafe_code)]
    fn read(&mut self, offset: u64, out: &mut [u8]) -> Result<(), i32> {
        if out.is_empty() {
            return Ok(());
        }
        // The function fills the n bytes at dst, which are the caller's buffer of this call (elf.h).
        match unsafe { (self.read)(self.user, offset, out.as_mut_ptr() as *mut c_void, out.len()) } {
            ARMU_OK => Ok(()),
            r if r < 0 => Err(r),
            _ => Err(ARMU_ERR_ARG),
        }
    }
}

// Maps each segment in the engine with its protections and copies the contents the file holds, a page at a time.
fn load(e: &EngineMem, f: &mut dyn CoreFile, r: &CoreReader) -> Result<(), i32> {
    let mut page = [0u8; PAGE as usize];
    r.each_segment(f, &mut |f, s| {
        e.map(s.start, s.size, s.prot)?;
        let mut off = 0u64;
        while off < s.filesz {
            let n = (s.filesz - off).min(PAGE) as usize;
            let part = page.get_mut(..n).ok_or(ARMU_ERR_FORMAT)?;
            f.read(s.offset + off, part)?;
            // The engine's new memory is zero: a page of zeros, a hole of the file, needs no write.
            if part.iter().any(|&b| b != 0) {
                e.write(s.start + off, part)?;
            }
            off += PAGE;
        }
        Ok(())
    })
}

/// `armu_elf_core_load` of `include/armuser/elf.h`.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if a segment map would wait.
///
/// # Safety
/// The pointers are as the header says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_elf_core_load(
    e: *mut RawEngine,
    size: u64,
    read: Option<FileFn>,
    user: *mut c_void,
    thread: u32,
    state: *mut CpuState,
) -> i32 {
    let (Some(read), false, false) = (read, e.is_null(), state.is_null()) else { return ARMU_ERR_ARG };
    let mut f = CFile::new(read, user);
    let mut run = || -> Result<CpuState, i32> {
        let r = CoreReader::open(&mut f, size)?;
        if thread as u64 >= r.threads() {
            return Err(ARMU_ERR_ARG);
        }
        let t = r.thread(&mut f, thread as u64)?;
        // Registers no cpu of the engine can hold (cpu.h), as a core of hardware with features the engine lacks has: refused before the memory.
        let mut features = 0u64;
        match armuser_core::ffi::armu_engine_features(e, &mut features, 1) {
            ARMU_OK if armuser_core::__private::run::state_defined(features, &t.regs) => {}
            ARMU_OK => return Err(ARMU_ERR_UNIMPL),
            code => return Err(code),
        }
        load(&EngineMem::new(e), &mut f, &r)?;
        Ok(t.regs)
    };
    match run() {
        Ok(regs) => {
            state.write(regs);
            ARMU_OK
        }
        Err(code) => code,
    }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). Assumed: usize is 64 bits.
#[cfg(kani)]
mod proofs {
    use super::*;

    // A file of any bytes: asserts that the reader asks only for bytes inside [lo, hi) (CoreFile::read).
    struct File<const N: usize> {
        b: [u8; N],
        lo: u64,
        hi: u64,
    }
    impl<const N: usize> CoreFile for File<N> {
        fn read(&mut self, offset: u64, out: &mut [u8]) -> Result<(), i32> {
            assert!(offset >= self.lo && offset.checked_add(out.len() as u64).is_some_and(|e| e <= self.hi));
            out.copy_from_slice(&self.b[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
    }

    // walk, on a note segment of at most 24 bytes of any content at any place of a file: no panic and no overflow, it reads only the
    // segment, and every note it hands out has its descriptor inside the segment, at most one note for each 12 bytes.
    #[kani::proof]
    #[kani::unwind(13)]
    fn walk_hands_out_notes_inside_the_segment() {
        let (offset, size): (u64, u64) = (kani::any(), kani::any());
        kani::assume(offset <= 24 && size <= 24 - offset);
        let mut f = File::<24> { b: kani::any(), lo: offset, hi: offset + size };
        let (mut seen, mut named) = (0u64, false);
        let r = walk(&mut f, offset, size, &mut |_, n| {
            assert!(n.offset >= offset && n.offset.checked_add(n.size).is_some_and(|e| e <= offset + size));
            named |= n.name() == b"CORE";
            seen += 1;
            Ok(true)
        });
        assert!(seen * 12 <= size);
        kani::cover!(r.is_ok() && seen == 2);
        kani::cover!(r.is_ok() && named);
    }
}

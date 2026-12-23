//! The ELF loaders of armuser, for the guest memory of an `armuser-core` engine: one image without relocation, and shared objects with their links.
//! They know nothing of the guest's operating system.
//!
//! The interface is the C API: `armu_elf_load` of `include/armuser/elf.h` ([`armu_elf_load`] here), and the loader and linker of shared objects of
//! `include/armuser/so.h`, whose `armu_so_*` functions this crate defines for the linker and does not name in Rust. The headers hold the contract; they are in `include/armuser/` of the armuser repository, not in this package.
//!
//! The one piece with a Rust form is the static loader, which the Linux layer uses: [`load`] places a file in the memory of an engine
//! ([`EngineMem`]) and returns its [`ArmuElfImage`]; [`extent`], [`segments`] and [`interpreter`] read a file without loading it. The writer of
//! core files, `armu_elf_core_write`, has a Rust form too: [`write_core`] writes the threads and the memory ranges of a guest as an ELF core file.
//!
//! ```
//! // An ELF header alone names no interpreter, has no segment to load and is refused by name.
//! let mut file = vec![0u8; 64];
//! file[..4].copy_from_slice(b"\x7fELF");
//! assert_eq!(armuser_elf::interpreter(&file), Ok(None));
//! assert!(armuser_elf::extent(&file).is_err());
//! ```
//!
//! The types and the functions of the C API keep their C names (`armu_elf_image` is [`ArmuElfImage`]).
//!
//! A program that depends on this crate sets `[profile.release.package.armuser-elf] overflow-checks = true`: Cargo ignores a dependency's
//! profile, and without it guest-controlled arithmetic wraps instead of stopping.
// This file loads one image and applies no relocation (include/armuser/elf.h); so.rs loads and links shared objects (include/armuser/so.h), and
// so_api.rs is its C entry.
// The file is untrusted: every offset and size read from it is range-checked with checked arithmetic before use, and a bad file is an error code with
// a message, never a panic. Unsafe code is confined to the C entry points and the engine accessor.
#![no_std]
#![deny(unsafe_code)]

#[cfg(feature = "aarch32")]
#[doc(hidden)]
#[path = "a32/mod.rs"]
pub mod __a32;
mod core_file;
mod core_read;
mod profile;
mod profile_api;
mod so;
mod so_api;

pub use core_file::{
    write_core, CoreMemory, CoreNote, CoreRange, CoreSink, CoreThread, ARMU_ELF_CORE_EMPTY, ARMU_ELF_CORE_ZERO, NT_ARM_TLS, NT_FPREGSET, NT_PRSTATUS,
};
pub use core_read::{
    zero_state, CFile, CoreFile, CoreNoteAt, CoreReader, CoreSegment, CoreThreadState, CORE_NAME_MAX, CORE_NOTES_MAX, CORE_SEGMENTS_MAX,
};
mod so_link;

pub use profile::{Profile, Sample, PROFILE_BUILD_ID_MAX, PROFILE_FRAMES_MAX, PROFILE_STRING_MAX, PROFILE_TYPES_MAX};
pub use profile_api::ArmuProfileSample;

use armuser_core::ffi::{RawEngine, ARMU_ERR_ARG, ARMU_ERR_FORMAT, ARMU_ERR_UNIMPL, ARMU_ERR_UNMAPPED, ARMU_OK};

/// A loaded image (`armu_elf_image`). Every address is a guest address of the loaded image: for a position-independent file, the address in the
/// file plus the base.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuElfImage {
    /// The entry point (`e_entry`).
    pub entry: u64,
    /// The program header table inside a loaded segment, or 0 if no segment holds it.
    pub phdr: u64,
    /// The start of the page-aligned range that covers every `PT_LOAD` segment.
    pub lo: u64,
    /// The end of that range, exclusive.
    pub hi: u64,
    /// 0 for an `ET_EXEC` file, the base the caller chose for an `ET_DYN` file.
    pub base: u64,
    /// The size of a program header (`e_phentsize`).
    pub phent: u16,
    /// The number of program headers (`e_phnum`).
    pub phnum: u16,
    /// 1 for an `ET_DYN` file.
    pub pie: u8,
    /// 1 if `PT_GNU_STACK` is absent or has `PF_X`.
    pub exec_stack: u8,
    /// 1 if a `PT_TLS` segment exists.
    pub has_tls: u8,
    /// 1 if a `PT_INTERP` header exists; the caller finds and loads the interpreter.
    pub has_interp: u8,
}
const _: () = assert!(core::mem::size_of::<ArmuElfImage>() == 48);

/// The guest memory of an engine, written through the core's host access (which checks the range and invalidates decoded code).
pub struct EngineMem {
    eng: *mut RawEngine,
}
impl EngineMem {
    /// The memory of the engine with this raw handle (`armuser_core::Engine::as_raw`).
    ///
    /// # Safety
    /// `eng` must be a live engine for as long as the value is used.
    #[allow(unsafe_code)]
    pub unsafe fn new(eng: *mut RawEngine) -> EngineMem {
        EngineMem { eng }
    }
    /// `armu_mem_write`: copies `bytes` to the guest address; `Err` is its `ARMU_ERR_*` code.
    #[allow(unsafe_code)]
    pub fn write(&self, addr: u64, bytes: &[u8]) -> Result<(), i32> {
        let r = unsafe { armuser_core::ffi::armu_mem_write(self.eng, addr, bytes.as_ptr() as *const core::ffi::c_void, bytes.len()) };
        if r == ARMU_OK {
            Ok(())
        } else {
            Err(r)
        }
    }
    /// `armu_mem_map`: zeroed memory of the engine at [addr, addr + size) with the protections `prot`; `Err` is its `ARMU_ERR_*` code.
    #[allow(unsafe_code)]
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the map would wait.
    pub fn map(&self, addr: u64, size: u64, prot: u32) -> Result<(), i32> {
        match unsafe { armuser_core::ffi::armu_mem_map(self.eng, addr, size, prot, core::ptr::null_mut()) } {
            ARMU_OK => Ok(()),
            r => Err(r),
        }
    }
    /// `armu_mem_read`: fills `bytes` from the guest address; `Err` is its `ARMU_ERR_*` code.
    #[allow(unsafe_code)]
    pub fn read(&self, addr: u64, bytes: &mut [u8]) -> Result<(), i32> {
        let r = unsafe { armuser_core::ffi::armu_mem_read(self.eng, addr, bytes.as_mut_ptr() as *mut core::ffi::c_void, bytes.len()) };
        if r == ARMU_OK {
            Ok(())
        } else {
            Err(r)
        }
    }
}

pub(crate) const PAGE: u64 = 4096;
pub(crate) const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_NOTE: u32 = 4;
const NT_GNU_BUILD_ID: u32 = 3;
pub(crate) const PT_TLS: u32 = 7;
const PT_GNU_STACK: u32 = 0x6474_e551;
const PF_X: u32 = 1;
const ET_EXEC: u16 = 2;
pub(crate) const ET_DYN: u16 = 3;
pub(crate) const EM_AARCH64: u16 = 183;
pub(crate) const EHDR_SIZE: usize = 64;
pub(crate) const PHDR_SIZE: usize = 56;

// The n bytes at `at` of b: every field of a header or a note is read through here.
pub(crate) fn bytes(b: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(n)?)
}
pub(crate) fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes(b, at, 2)?.try_into().ok()?))
}
pub(crate) fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes(b, at, 4)?.try_into().ok()?))
}
pub(crate) fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes(b, at, 8)?.try_into().ok()?))
}

// ELF64 program header (System V ABI, gABI chapter 5).
pub(crate) struct Phdr {
    pub(crate) kind: u32,
    pub(crate) flags: u32,
    pub(crate) offset: u64,
    pub(crate) vaddr: u64,
    pub(crate) filesz: u64,
    pub(crate) memsz: u64,
    pub(crate) align: u64,
}
pub(crate) fn phdr(file: &[u8], at: usize) -> Option<Phdr> {
    Some(Phdr {
        kind: le32(file, at)?,
        flags: le32(file, at.checked_add(4)?)?,
        offset: le64(file, at.checked_add(8)?)?,
        vaddr: le64(file, at.checked_add(16)?)?,
        filesz: le64(file, at.checked_add(32)?)?,
        memsz: le64(file, at.checked_add(40)?)?,
        align: le64(file, at.checked_add(48)?)?,
    })
}

const BAD_HEADERS: &str = "ELF program header table is missing or outside the file";
const BAD_SEGMENT: &str = "PT_LOAD segment is outside the file";
const OUTSIDE_MEMORY: &str = "PT_LOAD segment is outside guest memory";

/// The program's interpreter: the path in `PT_INTERP`, without its NUL. `None` for a file without the header, and for a file whose header table is
/// not usable, which the loader reports. `Err` is a `PT_INTERP` header that holds no path.
pub fn interpreter(file: &[u8]) -> Result<Option<&[u8]>, ()> {
    let phoff = le64(file, 32).unwrap_or(0);
    let phnum = le16(file, 56).unwrap_or(0);
    for i in 0..phnum {
        let at = usize::try_from(phoff).ok().and_then(|o| o.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?));
        let Some(ph) = at.and_then(|at| phdr(file, at)) else { return Ok(None) };
        if ph.kind != PT_INTERP {
            continue;
        }
        let bytes =
            usize::try_from(ph.offset).ok().zip(usize::try_from(ph.filesz).ok()).and_then(|(o, n)| file.get(o..o.checked_add(n)?)).ok_or(())?;
        return match bytes.split_last() {
            Some((0, path)) if !path.is_empty() && !path.contains(&0) => Ok(Some(path)),
            _ => Err(()),
        };
    }
    Ok(None)
}

/// The GNU build id of a file: the descriptor of its `NT_GNU_BUILD_ID` note in a `PT_NOTE` segment, 1 to `PROFILE_BUILD_ID_MAX` bytes. `None` for a
/// file without one, or whose headers or notes are not usable.
pub fn build_id(file: &[u8]) -> Option<&[u8]> {
    let phoff = usize::try_from(le64(file, 32)?).ok()?;
    for i in 0..le16(file, 56)? {
        let ph = phdr(file, phoff.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?)?)?;
        if ph.kind != PT_NOTE {
            continue;
        }
        let mut at = usize::try_from(ph.offset).ok()?;
        let end = at.checked_add(usize::try_from(ph.filesz).ok()?)?;
        // Each note: its name's size, its descriptor's size, its type, then the name and the descriptor, each padded to 4 bytes.
        while at.checked_add(12)? <= end {
            let (namesz, descsz) = (usize::try_from(le32(file, at)?).ok()?, usize::try_from(le32(file, at + 4)?).ok()?);
            let name = at + 12;
            let desc = name.checked_add(namesz.checked_add(3)? & !3)?;
            let next = desc.checked_add(descsz.checked_add(3)? & !3)?;
            if next > end {
                break;
            }
            if le32(file, at + 8)? == NT_GNU_BUILD_ID && bytes(file, name, namesz)? == b"GNU\0" && (1..=PROFILE_BUILD_ID_MAX).contains(&descsz) {
                return bytes(file, desc, descsz);
            }
            at = next;
        }
    }
    None
}

/// A `PT_LOAD` segment as the file states it, before any base is added.
#[derive(Clone, Copy)]
pub struct Segment {
    /// Where it goes (`p_vaddr`).
    pub vaddr: u64,
    /// Its size in memory (`p_memsz`).
    pub memsz: u64,
    /// How much of it the file holds (`p_filesz`).
    pub filesz: u64,
    /// Where in the file (`p_offset`).
    pub offset: u64,
    /// Its `PF_*` flags (`p_flags`).
    pub flags: u32,
}

/// Calls `f` for each `PT_LOAD` segment of the file in the order of its header table, for a caller that reports what the loader mapped. A file
/// whose table is unusable has none.
pub fn segments(file: &[u8], mut f: impl FnMut(Segment)) {
    let phoff = le64(file, 32).unwrap_or(0);
    let phnum = le16(file, 56).unwrap_or(0);
    for i in 0..phnum {
        let at = usize::try_from(phoff).ok().and_then(|o| o.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?));
        let Some(ph) = at.and_then(|at| phdr(file, at)) else { return };
        if ph.kind == PT_LOAD && ph.memsz != 0 {
            f(Segment { vaddr: ph.vaddr, memsz: ph.memsz, filesz: ph.filesz, offset: ph.offset, flags: ph.flags });
        }
    }
}

/// The page-aligned extent of the `PT_LOAD` segments before any base is added, as `(lo, hi, align)`: `[lo, hi)` of the addresses in the file, and
/// the largest alignment. A caller that places a position-independent image needs the size before it calls [`load`]. `Err` is an `ARMU_ERR_*`
/// code and the reason.
pub fn extent(file: &[u8]) -> Result<(u64, u64, u64), (i32, &'static str)> {
    let phoff = le64(file, 32).unwrap_or(0);
    let phnum = le16(file, 56).unwrap_or(0);
    let (mut lo, mut hi, mut align) = (u64::MAX, 0u64, PAGE);
    for i in 0..phnum {
        let at = usize::try_from(phoff).ok().and_then(|o| o.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?));
        let ph = at.and_then(|at| phdr(file, at)).ok_or((ARMU_ERR_FORMAT, BAD_HEADERS))?;
        if ph.kind != PT_LOAD || ph.memsz == 0 {
            continue;
        }
        let end =
            ph.vaddr.checked_add(ph.memsz).filter(|&e| e <= u64::MAX - PAGE).ok_or((ARMU_ERR_FORMAT, "PT_LOAD segment wraps the address space"))?;
        lo = lo.min(ph.vaddr & !(PAGE - 1));
        hi = hi.max((end + PAGE - 1) & !(PAGE - 1));
        align = align.max(ph.align);
    }
    if hi == 0 {
        return Err((ARMU_ERR_FORMAT, "ELF file has no PT_LOAD segment"));
    }
    Ok((lo, hi, align))
}

/// What [`load`] checks of the file before it writes a byte, without writing one: the headers, and every segment. `Ok` is the image
/// `load` would return for the same `dyn_base`, except that its entry point is not looked at (a kernel replaces the program for an entry that is inside the address space but outside the segments, and `load` finds it); `Err` is the `ARMU_ERR_*` code and the reason `load` would give, except that a segment that lies outside
/// guest memory is only found by `load`. A caller that must refuse a file before it gives up the program it replaces asks first.
pub fn check(file: &[u8], dyn_base: u64) -> Result<ArmuElfImage, (i32, &'static str)> {
    inspect(file, dyn_base)
}

// The entry point of the file, with the base of the image added, lies in the segments.
fn entry_inside(file: &[u8], im: &ArmuElfImage) -> Result<(), (i32, &'static str)> {
    match le64(file, 24).unwrap_or(0).checked_add(im.base) {
        Some(e) if e >= im.lo && e < im.hi => Ok(()),
        _ => Err((ARMU_ERR_FORMAT, "ELF entry point is outside the loaded segments")),
    }
}

// Everything `check` finds but the entry point: the image with its entry as the file states it.
fn inspect(file: &[u8], dyn_base: u64) -> Result<ArmuElfImage, (i32, &'static str)> {
    let n = file.len() as u64;
    if file.len() < EHDR_SIZE {
        return Err((ARMU_ERR_FORMAT, "not an ELF file: shorter than the ELF header"));
    }
    if file.get(..4) != Some(&b"\x7fELF"[..]) {
        return Err((ARMU_ERR_FORMAT, "not an ELF file: bad magic"));
    }
    let (etype, machine) = (le16(file, 16), le16(file, 18));
    if file.get(4) != Some(&2) || file.get(5) != Some(&1) || machine != Some(EM_AARCH64) {
        return Err((ARMU_ERR_UNIMPL, "not a little-endian AArch64 ELF64 file"));
    }
    let etype = etype.unwrap_or(0);
    if etype != ET_EXEC && etype != ET_DYN {
        return Err((ARMU_ERR_UNIMPL, "ELF type is neither ET_EXEC nor ET_DYN"));
    }
    let entry = le64(file, 24).unwrap_or(0);
    let phoff = le64(file, 32).unwrap_or(0);
    let phentsize = le16(file, 54).unwrap_or(0);
    let phnum = le16(file, 56).unwrap_or(0);
    let table_fits = phoff <= n && (n - phoff) / (PHDR_SIZE as u64) >= phnum as u64;
    if phentsize as usize != PHDR_SIZE || phnum == 0 || !table_fits {
        return Err((ARMU_ERR_FORMAT, BAD_HEADERS));
    }
    let phat = |i: u16| -> Option<Phdr> { phdr(file, usize::try_from(phoff).ok()?.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?)?) };

    let pie = etype == ET_DYN;
    let bias = if pie { dyn_base } else { 0 };
    let mut im = ArmuElfImage { pie: pie as u8, base: bias, exec_stack: 1, phent: phentsize, phnum, lo: u64::MAX, ..Default::default() };
    // First pass: check the segments and find the range of the image.
    for i in 0..phnum {
        let ph = phat(i).ok_or((ARMU_ERR_FORMAT, BAD_HEADERS))?;
        if ph.kind == PT_INTERP {
            im.has_interp = 1;
        }
        if ph.kind == PT_TLS {
            im.has_tls = 1;
        }
        if ph.kind == PT_GNU_STACK {
            im.exec_stack = (ph.flags & PF_X != 0) as u8;
        }
        if ph.kind != PT_LOAD || ph.memsz == 0 {
            continue;
        }
        if ph.filesz > ph.memsz || ph.offset > n || ph.filesz > n - ph.offset {
            return Err((ARMU_ERR_FORMAT, BAD_SEGMENT));
        }
        if pie && ph.align > 1 && dyn_base.checked_rem(ph.align) != Some(0) {
            return Err((ARMU_ERR_ARG, "dyn_base is not a multiple of the segment alignment"));
        }
        // A property of the file, not of the memory: mapping more would not help.
        let wraps = (ARMU_ERR_FORMAT, "PT_LOAD segment wraps the address space");
        let va = ph.vaddr.checked_add(bias).ok_or(wraps)?;
        let end = va.checked_add(ph.memsz).ok_or(wraps)?;
        if end > u64::MAX - PAGE {
            return Err(wraps);
        }
        im.lo = im.lo.min(va & !(PAGE - 1));
        im.hi = im.hi.max((end + PAGE - 1) & !(PAGE - 1));
        if phoff >= ph.offset {
            let within = phoff - ph.offset;
            if within.checked_add(phnum as u64 * PHDR_SIZE as u64).is_some_and(|t| t <= ph.filesz) {
                im.phdr = va.checked_add(within).ok_or(wraps)?;
            }
        }
    }
    if im.hi == 0 {
        return Err((ARMU_ERR_FORMAT, "ELF file has no PT_LOAD segment"));
    }
    im.entry = entry.wrapping_add(bias);
    Ok(im)
}

/// `armu_elf_load`: writes the image into guest memory that is already mapped, with an `ET_DYN` file at `dyn_base`. `Err` is an `ARMU_ERR_*` code
/// and the reason. The file is untrusted: every offset and size is checked before use.
pub fn load(mem: &EngineMem, file: &[u8], dyn_base: u64) -> Result<ArmuElfImage, (i32, &'static str)> {
    let im = inspect(file, dyn_base)?;
    let (phoff, phnum) = (le64(file, 32).unwrap_or(0), le16(file, 56).unwrap_or(0));
    let bias = im.base;
    let phat = |i: u16| -> Option<Phdr> { phdr(file, usize::try_from(phoff).ok()?.checked_add(usize::from(i).checked_mul(PHDR_SIZE)?)?) };
    // Second pass: zero the range, then copy the file bytes of each segment.
    static ZEROS: [u8; PAGE as usize] = [0; PAGE as usize];
    let mut a = im.lo;
    while a < im.hi {
        mem.write(a, &ZEROS).map_err(|_| (ARMU_ERR_UNMAPPED, OUTSIDE_MEMORY))?;
        a = a.checked_add(PAGE).ok_or((ARMU_ERR_UNMAPPED, OUTSIDE_MEMORY))?;
    }
    for i in 0..phnum {
        let ph = phat(i).ok_or((ARMU_ERR_FORMAT, BAD_HEADERS))?;
        if ph.kind != PT_LOAD {
            continue;
        }
        // The first pass validated only the segments with memsz != 0, so an empty segment must not reach the copy below.
        if ph.memsz == 0 {
            continue;
        }
        let start = usize::try_from(ph.offset).map_err(|_| (ARMU_ERR_FORMAT, BAD_SEGMENT))?;
        let len = usize::try_from(ph.filesz).map_err(|_| (ARMU_ERR_FORMAT, BAD_SEGMENT))?;
        let bytes = start.checked_add(len).and_then(|e| file.get(start..e)).ok_or((ARMU_ERR_FORMAT, BAD_SEGMENT))?;
        let va = ph.vaddr.checked_add(bias).ok_or((ARMU_ERR_UNMAPPED, OUTSIDE_MEMORY))?;
        mem.write(va, bytes).map_err(|_| (ARMU_ERR_UNMAPPED, OUTSIDE_MEMORY))?;
    }
    entry_inside(file, &im)?;
    Ok(im)
}

pub(crate) fn put_message(err: &mut [u8], text: &str) {
    let Some(room) = err.len().checked_sub(1) else { return };
    let k = text.len().min(room);
    for (d, s) in err.iter_mut().zip(text.as_bytes().iter().take(k)) {
        *d = *s;
    }
    if let Some(end) = err.get_mut(k) {
        *end = 0;
    }
}

/// `armu_elf_load` of `include/armuser/elf.h`: [`load`] for a C caller, with the reason of a failure copied to `err`.
///
/// # Safety
/// The pointers are as the header says: a live engine, `n` readable bytes at `file`, room for the image at `out` and `err_n` writable bytes at `err`.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_elf_load(
    e: *mut RawEngine,
    file: *const u8,
    n: usize,
    dyn_base: u64,
    out: *mut ArmuElfImage,
    err: *mut u8,
    err_n: usize,
) -> i32 {
    let err: &mut [u8] = if err.is_null() { &mut [] } else { core::slice::from_raw_parts_mut(err, err_n) };
    if e.is_null() || out.is_null() || (file.is_null() && n != 0) {
        put_message(err, "bad argument");
        return ARMU_ERR_ARG;
    }
    let file: &[u8] = if n == 0 { &[] } else { core::slice::from_raw_parts(file, n) };
    match load(&EngineMem::new(e), file, dyn_base) {
        Ok(image) => {
            out.write(image);
            ARMU_OK
        }
        Err((code, text)) => {
            put_message(err, text);
            code
        }
    }
}

#[cfg(all(armuser_freestanding, not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    armuser_core::__private::abort()
}
// As in the core: a no_std static library defines it for a native link.
#[cfg(all(armuser_freestanding, not(test), not(target_family = "wasm")))]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn rust_eh_personality() {}

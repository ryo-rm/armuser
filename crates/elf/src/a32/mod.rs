//! Little-endian ELF32 ARM executables of any nonzero EABI version with ordered, page-disjoint PT_LOAD segments.
use super::{copy, fill, inside, le16, le32, ElfSource};
use crate::source::{Window, WINDOW};
use armuser_core::{
    __private::a32::{Engine, State},
    Prot,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    Header,
    OldAbi,
    Segment,
    Entry,
    Memory,
    Interpreter,
    Dynamic,
    /// The source of the file failed.
    Unread,
}

fn protections(flags: u32) -> Option<Prot> {
    if flags & !7 != 0 {
        return None;
    }
    let mut p = Prot::NONE;
    for (mask, perm) in [(1, Prot::X), (2, Prot::W), (4, Prot::R)] {
        if flags & mask != 0 {
            p = p | perm;
        }
    }
    Some(p)
}

fn read<const N: usize, S: ElfSource + ?Sized>(file: &S, at: u64, missing: LoadError) -> Result<[u8; N], LoadError> {
    let mut b = [0; N];
    if fill(file, at, &mut b).map_err(|_| LoadError::Unread)? {
        Ok(b)
    } else {
        Err(missing)
    }
}

fn every<S: ElfSource + ?Sized>(file: &S, offset: u64, len: u64, mut f: impl FnMut(u64, &[u8]) -> bool) -> Result<bool, LoadError> {
    let mut entries = [[0; 8]; WINDOW / 8];
    let piece = entries.as_flattened_mut();
    Ok(copy(file, offset, len, piece, |done, part| f(done, part).then_some(()).ok_or(())).map_err(|_| LoadError::Unread)?.is_ok())
}

// Sections are not mapped. Validate the table and the string table the ELF header names.
fn section_table<S: ElfSource + ?Sized>(file: &S, h: &[u8], phoff: u64, phsize: u64) -> Result<(), LoadError> {
    use LoadError::Header;
    let offset = u64::from(le32(h, 32).ok_or(Header)?);
    let size = le16(h, 46).ok_or(Header)?;
    let count = le16(h, 48).ok_or(Header)?;
    let names = le16(h, 50).ok_or(Header)?;
    if count == 0 {
        return if (offset, size, names) == (0, 0, 0) { Ok(()) } else { Err(Header) };
    }
    if offset < 52 || offset & 3 != 0 || size != 40 || count >= 0xff00 || names >= count {
        return Err(Header);
    }
    let table = u64::from(count) * 40;
    if !inside(file, offset, table) {
        return Err(Header);
    }
    // Both table ranges have already been checked against the file length.
    if offset < phoff + phsize && phoff < offset + table {
        return Err(Header);
    }
    if read::<40, S>(file, offset, Header)? != [0; 40] {
        return Err(Header);
    }
    if names != 0 {
        let s: [u8; 40] = read(file, offset + u64::from(names) * 40, Header)?;
        let at = u64::from(le32(&s, 16).ok_or(Header)?);
        let len = u64::from(le32(&s, 20).ok_or(Header)?);
        if !inside(file, at, len) || le32(&s, 4) != Some(3) || len == 0 {
            return Err(Header);
        }
        if read::<1, S>(file, at, Header)? != [0] || read::<1, S>(file, at + len - 1, Header)? != [0] {
            return Err(Header);
        }
    }
    Ok(())
}

/// Inspected image with page-disjoint load ranges. Entry includes instruction-set state.
pub struct Image<'a, S: ElfSource + ?Sized = [u8]> {
    file: &'a S,
    phoff: u64,
    count: u16,
    /// The bytes of the file that hold the interpreter's path, without its NUL, as `(offset, length)`.
    pub interpreter: Option<(u64, u64)>,
    pub align: u64,
    pub pie: bool,
    pub entry: State,
    pub info: super::ArmuElfImage,
}

/// A validated PT_LOAD and its containing pages. The file holds its bytes at `mapping.offset`, `mapping.filesz` of them.
pub struct Segment {
    pub mapping: super::Segment,
    pub addr: u32,
    pub page: u32,
    pub end: u64,
    pub prot: Prot,
}

fn segment<S: ElfSource + ?Sized>(file: &S, p: &[u8; 32]) -> Result<Segment, LoadError> {
    let bad = LoadError::Segment;
    let offset = le32(p, 4).ok_or(bad)?;
    let addr = le32(p, 8).ok_or(bad)?;
    let filesz = le32(p, 16).ok_or(bad)?;
    let memsz = le32(p, 20).ok_or(bad)?;
    let prot = protections(le32(p, 24).ok_or(bad)?).ok_or(bad)?;
    let align = le32(p, 28).ok_or(bad)?;
    if filesz > memsz || memsz == 0 || (addr ^ offset) & 4095 != 0 || align > 1 && (!align.is_power_of_two() || (addr ^ offset) & (align - 1) != 0) {
        return Err(bad);
    }
    if !inside(file, offset.into(), filesz.into()) {
        return Err(bad);
    }
    let end = (u64::from(addr) + u64::from(memsz) + 4095) & !4095;
    if end > 1 << 32 {
        return Err(bad);
    }
    Ok(Segment {
        mapping: super::Segment {
            vaddr: addr.into(),
            memsz: memsz.into(),
            filesz: filesz.into(),
            offset: offset.into(),
            flags: le32(p, 24).ok_or(bad)?,
        },
        addr,
        page: addr & !4095,
        end,
        prot,
    })
}

fn program_header<S: ElfSource + ?Sized>(table: &mut Window, file: &S, phoff: u64, i: u16) -> Result<[u8; 32], LoadError> {
    let bytes = table.get(file, phoff + u64::from(i) * 32, 32).map_err(|_| LoadError::Unread)?;
    bytes.and_then(|b| b.try_into().ok()).ok_or(LoadError::Header)
}

impl<'a, S: ElfSource + ?Sized> Image<'a, S> {
    /// The file that was inspected.
    pub fn source(&self) -> &'a S {
        self.file
    }

    pub fn segments(&self) -> impl Iterator<Item = Result<Segment, LoadError>> + '_ {
        let mut table = Window::new();
        (0..self.count).filter_map(move |i| match program_header(&mut table, self.file, self.phoff, i) {
            Ok(p) => (le32(&p, 0) == Some(1)).then(|| segment(self.file, &p)),
            Err(e) => Some(Err(e)),
        })
    }

    /// Populate the caller's space, rolling back this image's mappings on failure.
    pub fn load_into(&self, space: &mut Engine) -> Result<(), LoadError> {
        let mut mapped = 0;
        let result = self.segments().try_for_each(|s| {
            let s = s?;
            space.map_vacant(s.page, s.end - u64::from(s.page), s.prot).map_err(|_| LoadError::Memory)?;
            mapped += 1;
            let at = u64::from(s.addr);
            copy(self.file, s.mapping.offset, s.mapping.filesz, &mut [0; 256], |done, bytes| {
                space.write(at + done, bytes).map_err(|_| LoadError::Memory)
            })
            .map_err(|_| LoadError::Unread)?
        });
        let Err(failed) = result else { return Ok(()) };
        for s in self.segments().take(mapped) {
            let s = s?;
            space.unmap(u64::from(s.page), s.end - u64::from(s.page)).map_err(|_| LoadError::Memory)?;
        }
        Err(if failed == LoadError::Unread { failed } else { LoadError::Memory })
    }
}

pub fn inspect(file: &[u8]) -> Result<Image<'_>, LoadError> {
    inspect_headers(file, false)
}

/// [`inspect`] of a file that is read in pieces.
pub fn inspect_from<S: ElfSource + ?Sized>(file: &S) -> Result<Image<'_, S>, LoadError> {
    inspect_headers(file, false)
}

/// A Linux executable or its ET_DYN interpreter, before applying the load bias.
pub fn linux_image(file: &[u8]) -> Result<Image<'_>, LoadError> {
    inspect_headers(file, true)
}

/// [`linux_image`] of a file that is read in pieces.
pub fn linux_image_from<S: ElfSource + ?Sized>(file: &S) -> Result<Image<'_, S>, LoadError> {
    inspect_headers(file, true)
}

fn inspect_headers<S: ElfSource + ?Sized>(file: &S, linux: bool) -> Result<Image<'_, S>, LoadError> {
    use LoadError::*;
    let header: [u8; 52] = read(file, 0, Header)?;
    let h = &header[..];
    let dynamic = linux && le16(h, 16) == Some(3);
    if !h.starts_with(b"\x7fELF\x01\x01\x01")
        || !(h[7] == 0 || linux && h[7] == 3)
        || h[8..16] != [0; 8]
        || (!dynamic && le16(h, 16) != Some(2))
        || le16(h, 18) != Some(40)
        || le32(h, 20) != Some(1)
        || le16(h, 40) != Some(52)
        || le16(h, 42) != Some(32)
    {
        return Err(Header);
    }
    if le32(h, 36).ok_or(Header)? >> 24 == 0 {
        return Err(OldAbi);
    }
    let entry = le32(h, 24).ok_or(Header)?;
    let phoff = u64::from(le32(h, 28).ok_or(Header)?);
    let count = le16(h, 44).ok_or(Header)?;
    if phoff < 52 || phoff & 3 != 0 || count == 0 || count == u16::MAX {
        return Err(Header);
    }
    let table = u64::from(count) * 32;
    if !inside(file, phoff, table) {
        return Err(Header);
    }
    section_table(file, h, phoff, table)?;
    let thumb = entry & 1 != 0;
    let pc = entry & !1;
    let mut r = [0; 16];
    r[15] = pc;
    let mut state = State::default();
    state.restore(r, if thumb { 0x30 } else { 0x10 }).map_err(|_| Entry)?;
    let mut info = super::ArmuElfImage { entry: u64::from(entry), phent: 32, phnum: count, lo: u64::MAX, exec_stack: 1, ..Default::default() };
    let mut tls = None;
    let mut interp = None;
    let mut align = 4096;
    let mut dynamic_table = false;
    let mut executable_entry = false;
    let mut table_window = Window::new();
    for i in 0..count {
        let header = program_header(&mut table_window, file, phoff, i)?;
        let p = &header;
        match le32(p, 0) {
            // PT_NULL, PT_NOTE, PT_PHDR, PT_GNU_EH_FRAME and PT_ARM_EXIDX need no loader action.
            Some(0 | 4 | 6 | 0x6474_e550 | 0x7000_0001) => continue,
            Some(2) if linux => {
                let size = le32(p, 16).ok_or(Segment)?;
                let at = u64::from(le32(p, 4).ok_or(Segment)?);
                if !inside(file, at, size.into()) || dynamic_table || size > le32(p, 20).ok_or(Segment)? || !size.is_multiple_of(8) {
                    return Err(Segment);
                }
                if every(file, at, size.into(), |_, data| data.as_chunks::<8>().0.iter().all(|entry| le32(entry, 0) != Some(0)))? {
                    return Err(Segment);
                }
                dynamic_table = true;
                continue;
            }
            Some(3) if linux => {
                let at = u64::from(le32(p, 4).ok_or(Header)?);
                let len = u64::from(le32(p, 16).ok_or(Header)?);
                if !inside(file, at, len) || interp.is_some() || !(2..=4096).contains(&len) {
                    return Err(Header);
                }
                if !every(file, at, len, |done, piece| piece.iter().enumerate().all(|(k, &c)| (c == 0) == (done + k as u64 == len - 1)))? {
                    return Err(Header);
                }
                interp = Some((at, len - 1));
                info.has_interp = 1;
                continue;
            }
            Some(7) if linux => {
                let offset = le32(p, 4).ok_or(Segment)?;
                let addr = le32(p, 8).ok_or(Segment)?;
                let filesz = le32(p, 16).ok_or(Segment)?;
                let memsz = le32(p, 20).ok_or(Segment)?;
                let align = le32(p, 28).ok_or(Segment)?;
                if tls.is_some()
                    || filesz > memsz
                    || u64::from(addr) + u64::from(memsz) > 1 << 32
                    || (align > 1 && (!align.is_power_of_two() || (addr ^ offset) & (align - 1) != 0))
                {
                    return Err(Segment);
                }
                tls = Some((offset, addr, filesz));
                info.has_tls = 1;
                continue;
            }
            Some(0x6474_e551) if linux => {
                info.exec_stack = (le32(p, 24).ok_or(Segment)? & 1) as u8;
                continue;
            }
            Some(0x6474_e552) if linux => continue,
            Some(1) => (),
            _ => return Err(Segment),
        }
        let s = segment(file, p)?;
        align = align.max(u64::from(le32(p, 28).ok_or(Segment)?));
        if u64::from(s.page) < info.hi {
            return Err(Segment);
        }
        info.lo = info.lo.min(u64::from(s.page));
        info.hi = s.end;
        if let Some(delta) = phoff.checked_sub(s.mapping.offset) {
            if delta.checked_add(table).is_some_and(|end| end <= s.mapping.filesz) {
                info.phdr = u64::from(s.addr) + delta;
            }
        }
        executable_entry |=
            s.prot.bits() & Prot::X.bits() != 0 && pc >= s.addr && u64::from(pc) + if thumb { 2 } else { 4 } <= u64::from(s.addr) + s.mapping.filesz;
    }
    if !executable_entry {
        return Err(Entry);
    }
    // libc copies the initialized TLS bytes from the loaded image, using the address in PT_TLS.
    if let Some((offset, addr, len)) = tls.filter(|t| t.2 != 0) {
        let mut held = false;
        for i in 0..count {
            let p = program_header(&mut table_window, file, phoff, i)?;
            if le32(&p, 0) != Some(1) {
                continue;
            }
            let delta = u64::from(addr).checked_sub(u64::from(le32(&p, 8).unwrap_or(0)));
            held |= delta.is_some_and(|d| {
                d + u64::from(le32(&p, 4).unwrap_or(0)) == u64::from(offset) && d + u64::from(len) <= u64::from(le32(&p, 16).unwrap_or(0))
            });
        }
        if !held {
            return Err(Segment);
        }
    }
    if interp.is_some() && info.phdr == 0 {
        return Err(Interpreter);
    }
    if dynamic_table && !dynamic && interp.is_none() {
        return Err(Dynamic);
    }
    Ok(Image { file, phoff, count, entry: state, info, interpreter: interp, align, pie: dynamic })
}

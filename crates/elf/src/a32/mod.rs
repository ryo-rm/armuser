//! Little-endian ELF32 ARM executables of any nonzero EABI version with ordered, page-disjoint PT_LOAD segments.
use super::{bytes, le16, le32};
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

// Sections are not mapped. Validate the table and the string table the ELF header names.
fn section_table(file: &[u8], h: &[u8], phoff: usize, phsize: usize) -> Result<(), LoadError> {
    use LoadError::Header;
    let offset = le32(h, 32).ok_or(Header)? as usize;
    let size = le16(h, 46).ok_or(Header)?;
    let count = le16(h, 48).ok_or(Header)?;
    let names = le16(h, 50).ok_or(Header)?;
    if count == 0 {
        return if (offset, size, names) == (0, 0, 0) { Ok(()) } else { Err(Header) };
    }
    if offset < 52 || offset & 3 != 0 || size != 40 || count >= 0xff00 || names >= count {
        return Err(Header);
    }
    let table = bytes(file, offset, usize::from(count) * 40).ok_or(Header)?;
    // Both table ranges have already been checked against the file length.
    if offset < phoff + phsize && phoff < offset + table.len() {
        return Err(Header);
    }
    let sections = table.as_chunks::<40>().0;
    if sections.first() != Some(&[0; 40]) {
        return Err(Header);
    }
    if names != 0 {
        let s = sections.get(usize::from(names)).ok_or(Header)?;
        let strings = bytes(file, le32(s, 16).ok_or(Header)? as usize, le32(s, 20).ok_or(Header)? as usize).ok_or(Header)?;
        if le32(s, 4) != Some(3) || strings.first() != Some(&0) || strings.last() != Some(&0) {
            return Err(Header);
        }
    }
    Ok(())
}

/// Inspected image with page-disjoint load ranges. Entry includes instruction-set state.
pub struct Image<'a> {
    file: &'a [u8],
    headers: &'a [[u8; 32]],
    pub interpreter: Option<&'a [u8]>,
    pub align: u64,
    pub pie: bool,
    pub entry: State,
    pub info: super::ArmuElfImage,
}

/// A validated PT_LOAD and its containing pages.
pub struct Segment<'a> {
    pub mapping: super::Segment,
    pub addr: u32,
    pub page: u32,
    pub end: u64,
    pub prot: Prot,
    pub data: &'a [u8],
}

fn segment<'a>(file: &'a [u8], p: &[u8; 32]) -> Result<Segment<'a>, LoadError> {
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
    let data = bytes(file, offset as usize, filesz as usize).ok_or(bad)?;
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
        data,
    })
}

impl Image<'_> {
    pub fn segments(&self) -> impl Iterator<Item = Result<Segment<'_>, LoadError>> {
        self.headers.iter().filter(|p| le32(*p, 0) == Some(1)).map(|p| segment(self.file, p))
    }

    /// Populate the caller's space, rolling back this image's mappings on failure.
    pub fn load_into(&self, space: &mut Engine) -> Result<(), LoadError> {
        let mut mapped = 0;
        let result = self.segments().try_for_each(|s| {
            let s = s?;
            space.map_vacant(s.page, s.end - u64::from(s.page), s.prot).map_err(|_| LoadError::Memory)?;
            mapped += 1;
            space.write(u64::from(s.addr), s.data).map_err(|_| LoadError::Memory)
        });
        if result.is_ok() {
            return Ok(());
        }
        for s in self.segments().take(mapped) {
            let s = s?;
            space.unmap(u64::from(s.page), s.end - u64::from(s.page)).map_err(|_| LoadError::Memory)?;
        }
        Err(LoadError::Memory)
    }
}

pub fn inspect(file: &[u8]) -> Result<Image<'_>, LoadError> {
    inspect_headers(file, false)
}

/// A Linux executable or its ET_DYN interpreter, before applying the load bias.
pub fn linux_image(file: &[u8]) -> Result<Image<'_>, LoadError> {
    inspect_headers(file, true)
}

fn inspect_headers(file: &[u8], linux: bool) -> Result<Image<'_>, LoadError> {
    use LoadError::*;
    let h = file.get(..52).ok_or(Header)?;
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
    let phoff = le32(h, 28).ok_or(Header)? as usize;
    let count = le16(h, 44).ok_or(Header)?;
    if phoff < 52 || phoff & 3 != 0 || count == 0 || count == u16::MAX {
        return Err(Header);
    }
    let headers = bytes(file, phoff, usize::from(count) * 32).ok_or(Header)?;
    section_table(file, h, phoff, headers.len())?;
    let headers = headers.as_chunks::<32>().0;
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
    for p in headers {
        match le32(p, 0) {
            // PT_NULL, PT_NOTE, PT_PHDR, PT_GNU_EH_FRAME and PT_ARM_EXIDX need no loader action.
            Some(0 | 4 | 6 | 0x6474_e550 | 0x7000_0001) => continue,
            Some(2) if linux => {
                let size = le32(p, 16).ok_or(Segment)?;
                let data = bytes(file, le32(p, 4).ok_or(Segment)? as usize, size as usize).ok_or(Segment)?;
                if dynamic_table
                    || size > le32(p, 20).ok_or(Segment)?
                    || !size.is_multiple_of(8)
                    || !data.as_chunks::<8>().0.iter().any(|entry| le32(entry, 0) == Some(0))
                {
                    return Err(Segment);
                }
                dynamic_table = true;
                continue;
            }
            Some(3) if linux => {
                let path = bytes(file, le32(p, 4).ok_or(Header)? as usize, le32(p, 16).ok_or(Header)? as usize).ok_or(Header)?;
                if interp.is_some() || !(2..=4096).contains(&path.len()) || path.last() != Some(&0) || path[..path.len() - 1].contains(&0) {
                    return Err(Header);
                }
                interp = Some(&path[..path.len() - 1]);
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
        let offset = le32(p, 4).ok_or(Segment)? as usize;
        if let Some(delta) = phoff.checked_sub(offset) {
            if delta.checked_add(usize::from(count) * 32).is_some_and(|end| end <= s.data.len()) {
                info.phdr = u64::from(s.addr) + delta as u64;
            }
        }
        executable_entry |= s.prot.bits() & Prot::X.bits() != 0
            && pc >= s.addr
            && u64::from(pc) + if thumb { 2 } else { 4 } <= u64::from(s.addr) + s.data.len() as u64;
    }
    if !executable_entry {
        return Err(Entry);
    }
    // libc copies the initialized TLS bytes from the loaded image, using the address in PT_TLS.
    if let Some((offset, addr, len)) = tls.filter(|t| t.2 != 0) {
        if !headers.iter().filter(|p| le32(*p, 0) == Some(1)).any(|p| {
            let delta = u64::from(addr).checked_sub(u64::from(le32(p, 8).unwrap_or(0)));
            delta.is_some_and(|d| {
                d + u64::from(le32(p, 4).unwrap_or(0)) == u64::from(offset) && d + u64::from(len) <= u64::from(le32(p, 16).unwrap_or(0))
            })
        }) {
            return Err(Segment);
        }
    }
    if interp.is_some() && info.phdr == 0 {
        return Err(Interpreter);
    }
    if dynamic_table && !dynamic && interp.is_none() {
        return Err(Dynamic);
    }
    Ok(Image { file, headers, entry: state, info, interpreter: interp, align, pie: dynamic })
}

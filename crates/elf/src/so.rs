// The loader of shared objects: the contract is in include/armuser/so.h. This file reads a file into an Object and keeps the set; so_link.rs looks
// symbols up and relocates.
//
// The file is untrusted. What the loader keeps of it is a copy of its dynamic tables in one block (Object::blob), each table checked to lie in the
// file when it is copied, so that nothing later reads the file again or trusts an offset twice. Every read of the copy goes through slice::get, and
// every sum that a file value takes part in is checked or, for guest addresses, wraps as the address space does.
use crate::{le16, le32, le64, phdr, EngineMem, Phdr, EHDR_SIZE, EM_AARCH64, ET_DYN, PAGE, PHDR_SIZE, PT_LOAD, PT_TLS};
use armuser_core::__private::engine::{Block, Zeroed};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_FORMAT, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNMAPPED};

pub const ARMU_SO_NONE: i32 = 1;
pub const ANY: u32 = u32::MAX;
pub const GLOBAL: u32 = 0;

// Why a call failed: the code it returns, the text of armu_so_message, and what the text is about (a number, or a symbol by object and st_name).
#[derive(Clone, Copy)]
pub struct Fail {
    pub code: i32,
    pub text: &'static str,
    pub num: Option<u64>,
    pub sym: Option<(u32, u32)>,
}
pub(crate) const fn bad(text: &'static str) -> Fail {
    Fail { code: ARMU_ERR_ARG, text, num: None, sym: None }
}
// A file the loader refuses: malformed, or asking for what a shared object cannot have here.
pub(crate) const fn malformed(text: &'static str) -> Fail {
    Fail { code: ARMU_ERR_FORMAT, text, num: None, sym: None }
}
// Valid arguments at a moment the call is not allowed.
pub(crate) const fn stale(text: &'static str) -> Fail {
    Fail { code: ARMU_ERR_STATE, text, num: None, sym: None }
}
pub(crate) const fn range(text: &'static str) -> Fail {
    Fail { code: ARMU_ERR_UNMAPPED, text, num: None, sym: None }
}
pub(crate) const NO_MEMORY: Fail = Fail { code: ARMU_ERR_NOMEM, text: "no memory for the loader's tables", num: None, sym: None };
pub(crate) const OUTSIDE: Fail = range("the object is outside mapped guest memory");
const NO_OBJECT: Fail = bad("no such object");

// A block that grows by copying into a larger one: the lists whose length is known only at the end (unresolved names, resolvers to run).
pub(crate) struct Grow<T: Zeroed> {
    b: Block<T>,
    n: usize,
}
impl<T: Zeroed> Grow<T> {
    pub(crate) const fn new() -> Grow<T> {
        Grow { b: Block::empty(), n: 0 }
    }
    pub(crate) fn items(&self) -> &[T] {
        self.b.get(..self.n).unwrap_or(&[])
    }
    pub(crate) fn items_mut(&mut self) -> &mut [T] {
        self.b.get_mut(..self.n).unwrap_or(&mut [])
    }
    pub(crate) fn truncate(&mut self, n: usize) {
        self.n = self.n.min(n);
    }
    pub(crate) fn push(&mut self, items: &[T]) -> Result<(), Fail> {
        let need = self.n.checked_add(items.len()).ok_or(NO_MEMORY)?;
        if need > self.b.len() {
            let room = need.max(self.b.len().saturating_mul(2)).max(16);
            let mut larger = Block::zeroed(room).ok_or(NO_MEMORY)?;
            for (to, from) in larger.iter_mut().zip(self.items()) {
                *to = *from;
            }
            self.b = larger;
        }
        for (to, from) in self.b.iter_mut().skip(self.n).zip(items) {
            *to = *from;
        }
        self.n = need;
        Ok(())
    }
}

const PT_DYNAMIC: u32 = 2;
const PT_GNU_EH_FRAME: u32 = 0x6474_e550;
const PF_W: u32 = 2;
pub(crate) const SYM_SIZE: usize = 24;

// Dynamic tags (gABI chapter 5, the GNU hash and version tags, and Android's packed relocations).
const DT_NEEDED: u64 = 1;
const DT_PLTRELSZ: u64 = 2;
const DT_HASH: u64 = 4;
const DT_STRTAB: u64 = 5;
const DT_SYMTAB: u64 = 6;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_STRSZ: u64 = 10;
const DT_SYMENT: u64 = 11;
const DT_INIT: u64 = 12;
const DT_FINI: u64 = 13;
const DT_SONAME: u64 = 14;
const DT_SYMBOLIC: u64 = 16;
const DT_REL: u64 = 17;
const DT_RELSZ: u64 = 18;
const DT_RELENT: u64 = 19;
const DT_PLTREL: u64 = 20;
const DT_TEXTREL: u64 = 22;
const DT_JMPREL: u64 = 23;
const DT_INIT_ARRAY: u64 = 25;
const DT_FINI_ARRAY: u64 = 26;
const DT_INIT_ARRAYSZ: u64 = 27;
const DT_FINI_ARRAYSZ: u64 = 28;
const DT_FLAGS: u64 = 30;
const DT_RELRSZ: u64 = 35;
const DT_RELR: u64 = 36;
const DT_RELRENT: u64 = 37;
const DT_ANDROID_REL: u64 = 0x6000_000f;
const DT_ANDROID_RELSZ: u64 = 0x6000_0010;
const DT_ANDROID_RELA: u64 = 0x6000_0011;
const DT_ANDROID_RELASZ: u64 = 0x6000_0012;
// DT_RELR under the tags it had on Android before the gABI took it: the same table.
const DT_ANDROID_RELR: u64 = 0x6fff_e000;
const DT_ANDROID_RELRSZ: u64 = 0x6fff_e001;
const DT_ANDROID_RELRENT: u64 = 0x6fff_e003;
const DT_GNU_HASH: u64 = 0x6fff_fef5;
const DT_VERSYM: u64 = 0x6fff_fff0;
const DF_SYMBOLIC: u64 = 2;
const DF_TEXTREL: u64 = 4;

// The tables of an object inside its blob, in this order.
pub(crate) const NAME: usize = 0;
pub(crate) const PHDRS: usize = 1;
pub(crate) const DYNAMIC: usize = 2;
pub(crate) const SYMTAB: usize = 3;
pub(crate) const STRTAB: usize = 4;
pub(crate) const HASH: usize = 5;
pub(crate) const GNU_HASH: usize = 6;
pub(crate) const VERSYM: usize = 7;
pub(crate) const RELA: usize = 8;
pub(crate) const REL: usize = 9;
pub(crate) const JMPREL: usize = 10;
pub(crate) const RELR: usize = 11;
pub(crate) const PACKED: usize = 12;
const TABLES: usize = 13;

#[derive(Clone, Copy, Default)]
struct Table {
    at: usize,
    len: usize,
}

#[derive(Clone, Copy)]
pub struct Tls {
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
    pub module: u32,
    pub offset: u64, // from the thread pointer
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum State {
    Added,
    Relocated,
    Failed,
}

#[derive(Clone, Copy)]
pub(crate) struct Sym {
    pub(crate) name: u32,
    pub(crate) info: u8,
    pub(crate) other: u8,
    pub(crate) shndx: u16,
    pub(crate) value: u64,
    pub(crate) size: u64,
}
impl Sym {
    pub(crate) fn bind(&self) -> u8 {
        self.info >> 4
    }
    pub(crate) fn kind(&self) -> u8 {
        self.info & 15
    }
}

pub struct Object {
    blob: Block<u8>,
    tables: [Table; TABLES],
    // The writable PT_LOAD segments as pairs [lo, hi) of file addresses, ascending: where a relocation may write.
    writable: Block<u64>,
    pub(crate) bias: u64,
    pub(crate) lo: u64, // guest addresses
    pub(crate) hi: u64,
    pub(crate) nsyms: usize,
    pub(crate) jmprel_rela: bool,
    pub(crate) packed_rela: bool,
    pub(crate) symbolic: bool,
    pub(crate) scope: u32,
    soname: Option<u64>,
    init: Option<u64>,
    fini: Option<u64>,
    init_array: (u64, u64), // file address and bytes
    fini_array: (u64, u64),
    pub(crate) tls: Option<Tls>,
    phdr_vaddr: Option<u64>,
    dynamic_vaddr: u64,
    eh_frame_hdr: (u64, u64),
    pub(crate) state: State,
    // The position of the object among those whose initialisers were listed: the finalisers run in the reverse of it, whatever the set holds then.
    init_seq: Option<u64>,
    // The position in the order the objects were added: a slot freed by a removal is reused, so the index does not say which object is older.
    pub(crate) seq: u64,
}

// What the program headers say, before anything is placed.
struct Layout {
    phoff: usize,
    phnum: usize,
    lo: u64, // file addresses, multiples of the page
    hi: u64,
    align: u64,
    writable: usize, // how many PT_LOAD segments are writable
}

fn ph(file: &[u8], l: &Layout, i: usize) -> Option<Phdr> {
    phdr(file, l.phoff.checked_add(i.checked_mul(PHDR_SIZE)?)?)
}

fn layout(file: &[u8]) -> Result<Layout, Fail> {
    let n = file.len() as u64;
    if file.len() < EHDR_SIZE {
        return Err(malformed("not an ELF file: shorter than the ELF header"));
    }
    if file.get(..4) != Some(&b"\x7fELF"[..]) {
        return Err(malformed("not an ELF file: bad magic"));
    }
    if file.get(4) != Some(&2) || file.get(5) != Some(&1) || le16(file, 18) != Some(EM_AARCH64) {
        return Err(malformed("not a little-endian AArch64 ELF64 file"));
    }
    if le16(file, 16) != Some(ET_DYN) {
        return Err(malformed("not a shared object: the ELF type is not ET_DYN"));
    }
    let phoff = le64(file, 32).unwrap_or(0);
    let phnum = le16(file, 56).unwrap_or(0);
    const BAD_HEADERS: Fail = malformed("the program header table is missing or outside the file");
    if le16(file, 54) != Some(PHDR_SIZE as u16) || phnum == 0 || phoff > n || (n - phoff) / (PHDR_SIZE as u64) < phnum as u64 {
        return Err(BAD_HEADERS);
    }
    let mut l = Layout { phoff: usize::try_from(phoff).map_err(|_| BAD_HEADERS)?, phnum: phnum as usize, lo: 0, hi: 0, align: PAGE, writable: 0 };
    let mut end_of_last = None;
    for i in 0..l.phnum {
        let p = ph(file, &l, i).ok_or(BAD_HEADERS)?;
        if p.kind != PT_LOAD || p.memsz == 0 {
            continue;
        }
        if p.filesz > p.memsz || p.offset > n || p.filesz > n - p.offset {
            return Err(malformed("a PT_LOAD segment is outside the file"));
        }
        if p.align > 1 && !p.align.is_power_of_two() {
            return Err(malformed("the alignment of a PT_LOAD segment is not a power of two"));
        }
        let end = p.vaddr.checked_add(p.memsz).filter(|&e| e <= u64::MAX - PAGE).ok_or(malformed("a PT_LOAD segment wraps the address space"))?;
        match end_of_last {
            None => l.lo = p.vaddr & !(PAGE - 1),
            // The gABI orders the segments by address; the search for the segment of a relocation relies on it.
            Some(last) if p.vaddr < last => return Err(malformed("the PT_LOAD segments overlap or are not in ascending order")),
            Some(_) => {}
        }
        end_of_last = Some(end);
        l.hi = (end + PAGE - 1) & !(PAGE - 1);
        l.align = l.align.max(p.align);
        l.writable += (p.flags & PF_W != 0) as usize;
    }
    if end_of_last.is_none() {
        return Err(malformed("the file has no PT_LOAD segment"));
    }
    Ok(l)
}

// The size of the range a file occupies and the alignment its address needs.
pub fn measure(file: &[u8]) -> Result<(u64, u64), Fail> {
    let l = layout(file)?;
    Ok((l.hi - l.lo, l.align))
}

// The bytes of the file that a PT_LOAD segment loads at [vaddr, vaddr + len), or with len None from vaddr to the end of the segment's file bytes.
fn file_at<'a>(file: &'a [u8], l: &Layout, vaddr: u64, len: Option<u64>) -> Option<&'a [u8]> {
    for i in 0..l.phnum {
        let p = ph(file, l, i)?;
        if p.kind != PT_LOAD || vaddr < p.vaddr || vaddr - p.vaddr > p.filesz {
            continue;
        }
        let within = vaddr - p.vaddr;
        let len = len.unwrap_or(p.filesz - within);
        if len > p.filesz - within {
            continue;
        }
        let start = usize::try_from(p.offset.checked_add(within)?).ok()?;
        return file.get(start..start.checked_add(usize::try_from(len).ok()?)?);
    }
    None
}

// The length in bytes of a DT_GNU_HASH table and the number of symbols it describes. A table has no field for the length of its chains: with the
// count known from DT_HASH the chains cover the symbols from symoffset on; without it the last symbol is the end of the chain of the highest bucket.
fn gnu_hash_extent(t: &[u8], known: Option<usize>) -> Option<(usize, usize)> {
    let nbuckets = le32(t, 0)? as usize;
    let symoffset = le32(t, 4)? as usize;
    let bloom = le32(t, 8)? as usize;
    if !bloom.is_power_of_two() {
        return None;
    }
    let buckets = 16usize.checked_add(bloom.checked_mul(8)?)?;
    let chains = buckets.checked_add(nbuckets.checked_mul(4)?)?;
    let nsyms = match known {
        Some(n) => n,
        None => {
            let mut highest = 0usize;
            for b in 0..nbuckets {
                highest = highest.max(le32(t, buckets.checked_add(b.checked_mul(4)?)?)? as usize);
            }
            if highest < symoffset {
                symoffset // every bucket is empty: the table holds no symbol
            } else {
                let mut i = highest;
                while le32(t, chains.checked_add((i - symoffset).checked_mul(4)?)?)? & 1 == 0 {
                    i = i.checked_add(1)?;
                }
                i.checked_add(1)?
            }
        }
    };
    let len = chains.checked_add(nsyms.checked_sub(symoffset)?.checked_mul(4)?)?;
    t.get(..len)?;
    Some((len, nsyms))
}

impl Object {
    // Read the file. name is the embedder's name for the object. The object is not placed yet: bias, lo and hi are of address 0.
    fn parse(file: &[u8], name: &[u8]) -> Result<(Object, Layout), Fail> {
        let l = layout(file)?;
        let mut parts: [&[u8]; TABLES] = [&[]; TABLES];
        // The name is kept with its NUL, so that a C caller gets a pointer to a string.
        let mut name_z = [0u8; 256];
        let kept = name.len().min(255);
        for (to, from) in name_z.iter_mut().zip(name.iter().take(kept)) {
            *to = *from;
        }
        parts[NAME] = name_z.get(..=kept).unwrap_or(&[0]);
        parts[PHDRS] = l
            .phnum
            .checked_mul(PHDR_SIZE)
            .and_then(|n| file.get(l.phoff..l.phoff.checked_add(n)?))
            .ok_or(malformed("the program header table is outside the file"))?;
        let mut o = Object {
            blob: Block::empty(),
            tables: [Table::default(); TABLES],
            writable: Block::zeroed(l.writable.checked_mul(2).ok_or(NO_MEMORY)?).ok_or(NO_MEMORY)?,
            bias: 0u64.wrapping_sub(l.lo),
            lo: 0,
            hi: l.hi - l.lo,
            nsyms: 0,
            jmprel_rela: true,
            packed_rela: true,
            symbolic: false,
            scope: GLOBAL,
            soname: None,
            init: None,
            fini: None,
            init_array: (0, 0),
            fini_array: (0, 0),
            tls: None,
            phdr_vaddr: None,
            dynamic_vaddr: 0,
            eh_frame_hdr: (0, 0),
            state: State::Added,
            init_seq: None,
            seq: 0,
        };
        let inside = |vaddr: u64, len: u64| vaddr >= l.lo && vaddr.checked_add(len).is_some_and(|e| e <= l.hi);
        let mut dynamic: Option<Phdr> = None;
        let mut w = 0;
        for i in 0..l.phnum {
            let p = ph(file, &l, i).ok_or(malformed("the program header table is outside the file"))?;
            match p.kind {
                PT_LOAD if p.memsz != 0 => {
                    if p.flags & PF_W != 0 {
                        // layout checked the end and counted the segments.
                        for (slot, v) in o.writable.iter_mut().skip(w).zip([p.vaddr, p.vaddr.wrapping_add(p.memsz)]) {
                            *slot = v;
                        }
                        w += 2;
                    }
                    let table = (l.phoff as u64)
                        .checked_sub(p.offset)
                        .filter(|within| within.checked_add(parts[PHDRS].len() as u64).is_some_and(|e| e <= p.filesz));
                    if let Some(within) = table {
                        o.phdr_vaddr = p.vaddr.checked_add(within);
                    }
                }
                PT_DYNAMIC => {
                    if dynamic.is_some() {
                        return Err(malformed("more than one PT_DYNAMIC segment"));
                    }
                    dynamic = Some(p);
                }
                PT_TLS => {
                    if o.tls.is_some() {
                        return Err(malformed("more than one PT_TLS segment"));
                    }
                    let align = p.align.max(1);
                    if !align.is_power_of_two() || align > 65536 {
                        return Err(malformed("the alignment of the PT_TLS segment is not a power of two of at most 65536"));
                    }
                    if p.filesz > p.memsz || p.memsz > u32::MAX as u64 || !inside(p.vaddr, p.filesz) {
                        return Err(malformed("the PT_TLS segment is outside the object or larger than 4 GiB"));
                    }
                    o.tls = Some(Tls { vaddr: p.vaddr, filesz: p.filesz, memsz: p.memsz, align, module: 0, offset: 0 });
                }
                PT_GNU_EH_FRAME if inside(p.vaddr, p.memsz) => o.eh_frame_hdr = (p.vaddr, p.memsz),
                _ => {}
            }
        }
        let Some(dynamic) = dynamic else { return Err(malformed("the file has no PT_DYNAMIC segment")) };
        o.dynamic_vaddr = dynamic.vaddr;
        const BAD_DYNAMIC: Fail = malformed("the dynamic section is outside the file or has no DT_NULL");
        let section = usize::try_from(dynamic.offset)
            .ok()
            .zip(usize::try_from(dynamic.filesz).ok())
            .and_then(|(at, n)| file.get(at..at.checked_add(n)?))
            .ok_or(BAD_DYNAMIC)?;
        // One pass over the entries; a tag given twice keeps its last value, except DT_NEEDED, which armu_so_needed reads from the copy.
        let mut tag = Tags::default();
        let mut entries = 0usize;
        loop {
            let at = entries.checked_mul(16).ok_or(BAD_DYNAMIC)?;
            let (t, v) = le64(section, at).zip(le64(section, at + 8)).ok_or(BAD_DYNAMIC)?;
            entries += 1;
            if t == 0 {
                break;
            }
            tag.take(t, v);
        }
        parts[DYNAMIC] = section.get(..entries * 16).ok_or(BAD_DYNAMIC)?;
        if tag.textrel {
            return Err(malformed("the object has text relocations (DT_TEXTREL)"));
        }
        o.symbolic = tag.symbolic;

        let table = |vaddr: Option<u64>, len: Option<u64>, what: Fail| -> Result<&[u8], Fail> {
            match (vaddr, len) {
                (None, _) | (_, Some(0)) => Ok(&[]),
                (Some(v), len) => file_at(file, &l, v, len).ok_or(what),
            }
        };
        const BAD_STRINGS: Fail = malformed("the string table is outside the file or does not end with a NUL");
        parts[STRTAB] = table(tag.strtab, Some(tag.strsz.unwrap_or(0)), BAD_STRINGS)?;
        if parts[STRTAB].last().is_some_and(|&c| c != 0) {
            return Err(BAD_STRINGS);
        }
        const BAD_HASH: Fail = malformed("a symbol hash table is outside the file or malformed");
        let mut nsyms = None;
        if let Some(v) = tag.hash {
            let t = file_at(file, &l, v, None).ok_or(BAD_HASH)?;
            let (nbucket, nchain) = le32(t, 0).zip(le32(t, 4)).ok_or(BAD_HASH)?;
            let len =
                (nbucket as usize).checked_add(nchain as usize).and_then(|n| n.checked_mul(4)).and_then(|n| n.checked_add(8)).ok_or(BAD_HASH)?;
            parts[HASH] = t.get(..len).ok_or(BAD_HASH)?;
            nsyms = Some(nchain as usize);
        }
        if let Some(v) = tag.gnu_hash {
            let t = file_at(file, &l, v, None).ok_or(BAD_HASH)?;
            let (len, n) = gnu_hash_extent(t, nsyms).ok_or(BAD_HASH)?;
            parts[GNU_HASH] = t.get(..len).ok_or(BAD_HASH)?;
            nsyms = Some(n);
        }
        // Without a hash table nothing says how many symbols there are: the object then has none, and a relocation that names one fails.
        o.nsyms = nsyms.unwrap_or(0);
        const BAD_SYMBOLS: Fail = malformed("the symbol table is outside the file or its entries are not 24 bytes");
        if o.nsyms != 0 {
            if tag.syment != Some(SYM_SIZE as u64) {
                return Err(BAD_SYMBOLS);
            }
            let bytes = (o.nsyms as u64).checked_mul(SYM_SIZE as u64).ok_or(BAD_SYMBOLS)?;
            parts[SYMTAB] = table(Some(tag.symtab.ok_or(BAD_SYMBOLS)?), Some(bytes), BAD_SYMBOLS)?;
            // The version indexes only choose among definitions of one name: a table that is not where the tag says is left out.
            parts[VERSYM] = tag.versym.and_then(|v| file_at(file, &l, v, Some(o.nsyms as u64 * 2))).unwrap_or(&[]);
        }
        const BAD_RELOCATIONS: Fail = malformed("a relocation table is outside the file or its size is not a multiple of its entry size");
        let relocations = |vaddr: Option<u64>, bytes: Option<u64>, ent: Option<u64>, want: u64| -> Result<&[u8], Fail> {
            let bytes = bytes.unwrap_or(0);
            if vaddr.is_none() || bytes == 0 {
                return Ok(&[]);
            }
            if ent.is_some_and(|e| e != want) || !bytes.is_multiple_of(want) {
                return Err(BAD_RELOCATIONS);
            }
            table(vaddr, Some(bytes), BAD_RELOCATIONS)
        };
        parts[RELA] = relocations(tag.rela, tag.relasz, tag.relaent, 24)?;
        parts[REL] = relocations(tag.rel, tag.relsz, tag.relent, 16)?;
        parts[RELR] = relocations(tag.relr, tag.relrsz, tag.relrent, 8)?;
        o.jmprel_rela = match tag.pltrel {
            None | Some(DT_RELA) => true,
            Some(DT_REL) => false,
            Some(_) => return Err(malformed("DT_PLTREL is neither DT_RELA nor DT_REL")),
        };
        parts[JMPREL] = relocations(tag.jmprel, tag.pltrelsz, None, if o.jmprel_rela { 24 } else { 16 })?;
        if tag.android_rel.is_some() && tag.android_rela.is_some() {
            return Err(malformed("both DT_ANDROID_REL and DT_ANDROID_RELA"));
        }
        o.packed_rela = tag.android_rel.is_none();
        parts[PACKED] = match (tag.android_rela, tag.android_rel) {
            (Some(v), _) => table(Some(v), Some(tag.android_relasz.unwrap_or(0)), BAD_RELOCATIONS)?,
            (None, v) => table(v, Some(tag.android_relsz.unwrap_or(0)), BAD_RELOCATIONS)?,
        };

        // The arrays are read from guest memory once the object is relocated, so they only have to lie inside it.
        let array = |vaddr: Option<u64>, bytes: Option<u64>| -> Result<(u64, u64), Fail> {
            match (vaddr, bytes.unwrap_or(0)) {
                (None, _) | (_, 0) => Ok((0, 0)),
                (Some(v), n) if n % 8 == 0 && inside(v, n) => Ok((v, n)),
                _ => Err(malformed("DT_INIT_ARRAY or DT_FINI_ARRAY is outside the object or not a multiple of 8 bytes")),
            }
        };
        o.init_array = array(tag.init_array, tag.init_arraysz)?;
        o.fini_array = array(tag.fini_array, tag.fini_arraysz)?;
        o.init = tag.init;
        o.fini = tag.fini;
        o.soname = tag.soname;

        let total = parts.iter().try_fold(0usize, |sum, p| sum.checked_add(p.len())).ok_or(NO_MEMORY)?;
        o.blob = Block::zeroed(total).ok_or(NO_MEMORY)?;
        let mut at = 0;
        for (t, part) in o.tables.iter_mut().zip(parts) {
            *t = Table { at, len: part.len() };
            for (to, from) in o.blob.iter_mut().skip(at).zip(part) {
                *to = *from;
            }
            at += part.len();
        }
        Ok((o, l))
    }

    pub(crate) fn table(&self, which: usize) -> &[u8] {
        let t = self.tables.get(which).copied().unwrap_or_default();
        t.at.checked_add(t.len).and_then(|end| self.blob.get(t.at..end)).unwrap_or(&[])
    }
    pub fn name(&self) -> &[u8] {
        self.name_z().split_last().map_or(&[], |(_, name)| name)
    }
    pub(crate) fn name_z(&self) -> &[u8] {
        self.table(NAME)
    }
    // The string at an offset of the string table, with its NUL (a C caller gets a pointer to it).
    pub(crate) fn string_z(&self, at: u64) -> Option<&[u8]> {
        let rest = self.table(STRTAB).get(usize::try_from(at).ok()?..)?;
        rest.get(..rest.iter().position(|&c| c == 0)?.checked_add(1)?)
    }
    pub(crate) fn string(&self, at: u64) -> Option<&[u8]> {
        self.string_z(at).and_then(|s| s.split_last()).map(|(_, s)| s)
    }
    fn is_named(&self, name: &[u8]) -> bool {
        self.name() == name || self.soname() == Some(name)
    }
    pub fn soname(&self) -> Option<&[u8]> {
        self.string(self.soname?)
    }
    pub(crate) fn soname_z(&self) -> Option<&[u8]> {
        self.string_z(self.soname?)
    }
    pub fn needed(&self, i: u32) -> Option<&[u8]> {
        self.needed_z(i).and_then(|s| s.split_last()).map(|(_, s)| s)
    }
    // With the NUL.
    pub(crate) fn needed_z(&self, i: u32) -> Option<&[u8]> {
        let d = self.table(DYNAMIC);
        let mut seen = 0u32;
        for at in (0..d.len()).step_by(16) {
            if le64(d, at) == Some(DT_NEEDED) {
                if seen == i {
                    return self.string_z(le64(d, at.checked_add(8)?)?);
                }
                seen += 1;
            }
        }
        None
    }
    pub(crate) fn sym(&self, i: usize) -> Option<Sym> {
        if i >= self.nsyms {
            return None;
        }
        let t = self.table(SYMTAB);
        let at = i.checked_mul(SYM_SIZE)?;
        Some(Sym {
            name: le32(t, at)?,
            info: *t.get(at + 4)?,
            other: *t.get(at + 5)?,
            shndx: le16(t, at + 6)?,
            value: le64(t, at + 8)?,
            size: le64(t, at + 16)?,
        })
    }
    // The guest address of len bytes at a file address, if a writable segment of this object holds them all.
    pub(crate) fn writable_at(&self, vaddr: u64, len: u64) -> Option<u64> {
        let end = vaddr.checked_add(len)?;
        let pairs = self.writable.len() / 2;
        // The segments ascend: the one that may hold vaddr is the last that starts at or below it.
        let (mut lo, mut hi) = (0usize, pairs);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if *self.writable.get(mid * 2)? <= vaddr {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i = lo.checked_sub(1)?;
        (end <= *self.writable.get(i * 2 + 1)?).then(|| self.bias.wrapping_add(vaddr))
    }
    pub(crate) fn contains(&self, addr: u64) -> bool {
        addr >= self.lo && addr < self.hi
    }
    fn phnum(&self) -> usize {
        self.table(PHDRS).len() / PHDR_SIZE
    }
}

#[derive(Default)]
struct Tags {
    strtab: Option<u64>,
    strsz: Option<u64>,
    symtab: Option<u64>,
    syment: Option<u64>,
    hash: Option<u64>,
    gnu_hash: Option<u64>,
    versym: Option<u64>,
    rela: Option<u64>,
    relasz: Option<u64>,
    relaent: Option<u64>,
    rel: Option<u64>,
    relsz: Option<u64>,
    relent: Option<u64>,
    relr: Option<u64>,
    relrsz: Option<u64>,
    relrent: Option<u64>,
    jmprel: Option<u64>,
    pltrelsz: Option<u64>,
    pltrel: Option<u64>,
    android_rel: Option<u64>,
    android_relsz: Option<u64>,
    android_rela: Option<u64>,
    android_relasz: Option<u64>,
    init: Option<u64>,
    fini: Option<u64>,
    init_array: Option<u64>,
    init_arraysz: Option<u64>,
    fini_array: Option<u64>,
    fini_arraysz: Option<u64>,
    soname: Option<u64>,
    symbolic: bool,
    textrel: bool,
}
impl Tags {
    fn take(&mut self, tag: u64, v: u64) {
        let slot = match tag {
            DT_STRTAB => &mut self.strtab,
            DT_STRSZ => &mut self.strsz,
            DT_SYMTAB => &mut self.symtab,
            DT_SYMENT => &mut self.syment,
            DT_HASH => &mut self.hash,
            DT_GNU_HASH => &mut self.gnu_hash,
            DT_VERSYM => &mut self.versym,
            DT_RELA => &mut self.rela,
            DT_RELASZ => &mut self.relasz,
            DT_RELAENT => &mut self.relaent,
            DT_REL => &mut self.rel,
            DT_RELSZ => &mut self.relsz,
            DT_RELENT => &mut self.relent,
            DT_RELR | DT_ANDROID_RELR => &mut self.relr,
            DT_RELRSZ | DT_ANDROID_RELRSZ => &mut self.relrsz,
            DT_RELRENT | DT_ANDROID_RELRENT => &mut self.relrent,
            DT_JMPREL => &mut self.jmprel,
            DT_PLTRELSZ => &mut self.pltrelsz,
            DT_PLTREL => &mut self.pltrel,
            DT_ANDROID_REL => &mut self.android_rel,
            DT_ANDROID_RELSZ => &mut self.android_relsz,
            DT_ANDROID_RELA => &mut self.android_rela,
            DT_ANDROID_RELASZ => &mut self.android_relasz,
            DT_INIT => &mut self.init,
            DT_FINI => &mut self.fini,
            DT_INIT_ARRAY => &mut self.init_array,
            DT_INIT_ARRAYSZ => &mut self.init_arraysz,
            DT_FINI_ARRAY => &mut self.fini_array,
            DT_FINI_ARRAYSZ => &mut self.fini_arraysz,
            DT_SONAME => &mut self.soname,
            DT_SYMBOLIC => {
                self.symbolic = true;
                return;
            }
            DT_TEXTREL => {
                self.textrel = true;
                return;
            }
            DT_FLAGS => {
                self.symbolic |= v & DF_SYMBOLIC != 0;
                self.textrel |= v & DF_TEXTREL != 0;
                return;
            }
            _ => return,
        };
        *slot = Some(v);
    }
}

#[derive(Clone, Copy, Default)]
pub struct Config {
    pub unresolved_lo: u64,
    pub unresolved_size: u64,
    pub tlsdesc: u64,
    pub tls_reserved: u64,    // 0 = TLS_CONTROL
    pub tls_block: u64,       // 0 = the layout grows until it is given out
    pub tls_block_align: u64, // with tls_block
}

// The embedder's answer for a symbol no object defines. name_z is the name with its NUL; info is the st_info of the reference.
pub trait Resolver {
    fn resolve(&mut self, referrer: u32, name_z: &[u8], info: u8) -> Option<u64>;
}

// The symbols the resolver declined: the k-th has the address unresolved_lo + 4 * k. An entry is the offset of its name in the pool; the names end with a NUL.
pub(crate) struct Unresolved {
    pub(crate) entries: Grow<u64>,
    pub(crate) pool: Grow<u8>,
}
impl Unresolved {
    pub(crate) fn name(&self, k: usize) -> Option<&[u8]> {
        self.name_z(k).and_then(|s| s.split_last()).map(|(_, s)| s)
    }
    pub(crate) fn name_z(&self, k: usize) -> Option<&[u8]> {
        let at = usize::try_from(*self.entries.items().get(k)?).ok()?;
        let rest = self.pool.items().get(at..)?;
        rest.get(..rest.iter().position(|&c| c == 0)?.checked_add(1)?)
    }
}

pub const TLS_CONTROL: u64 = 16; // the two words at the thread pointer that the AArch64 ABI reserves

// The offset of a thread-local block of memsz bytes for a segment at file address vaddr: the lowest at or above end that is congruent to vaddr
// modulo align, a power of two, such that the block ends at or below limit. None if there is none.
fn place(end: u64, vaddr: u64, align: u64, memsz: u64, limit: u64) -> Option<u64> {
    let offset = end.checked_add(vaddr.wrapping_sub(end) & (align - 1))?;
    offset.checked_add(memsz).filter(|&e| e <= limit)?;
    Some(offset)
}

// As place, at the lowest such offset at or above start whose block overlaps none of blocks, each an offset and a size, in the order of their
// offsets: a block that was passed over cannot reach the candidate again.
fn place_free(start: u64, vaddr: u64, align: u64, memsz: u64, limit: u64, blocks: impl Iterator<Item = (u64, u64)>) -> Option<u64> {
    let mut offset = place(start, vaddr, align, memsz, limit)?;
    for (from, size) in blocks {
        let (end, to) = (offset.checked_add(memsz)?, from.saturating_add(size));
        if offset.max(from) < end.min(to) {
            offset = place(to, vaddr, align, memsz, limit)?;
        }
    }
    Some(offset)
}

const TLS_UNMAPPED: Fail = range("the thread-local block or an initial image is outside mapped guest memory");

// Copy the initial image of an object to guest address to, which the caller has checked does not wrap.
fn copy_image(mem: &EngineMem, o: &Object, t: Tls, to: u64) -> Result<(), Fail> {
    let mut buf = [0u8; 256];
    let mut done = 0;
    while done < t.filesz {
        let n = (t.filesz - done).min(buf.len() as u64) as usize;
        let chunk = buf.get_mut(..n).unwrap_or(&mut []);
        mem.read(o.bias.wrapping_add(t.vaddr).wrapping_add(done), chunk).map_err(|_| TLS_UNMAPPED)?;
        mem.write(to.wrapping_add(done), chunk).map_err(|_| TLS_UNMAPPED)?;
        done += n as u64;
    }
    Ok(())
}

fn zero(mem: &EngineMem, at: u64, len: u64) -> Result<(), Fail> {
    let zeros = [0u8; 256];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(zeros.len() as u64) as usize;
        mem.write(at.wrapping_add(done), zeros.get(..n).unwrap_or(&[])).map_err(|_| TLS_UNMAPPED)?;
        done += n as u64;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct Info {
    pub bias: u64,
    pub lo: u64,
    pub hi: u64,
    pub phdr: u64,
    pub dynamic: u64,
    pub eh_frame_hdr: u64,
    pub eh_frame_hdr_size: u64,
    pub tls_offset: u64,
    pub tls_size: u64,
    pub tls_module: u32,
    pub phnum: u32,
}

#[derive(Clone, Copy)]
pub struct Symbol {
    pub addr: u64,
    pub size: u64,
    pub object: u32,
    pub kind: u8,
    pub bind: u8,
    pub name: u32, // st_name in the object's string table
}

pub struct Message {
    text: [u8; 200],
    pub sym: Option<(u32, u32)>,
}
impl Message {
    fn new(sym: Option<(u32, u32)>) -> Self {
        Self { text: [0; 200], sym }
    }
    pub fn as_bytes_z(&self) -> &[u8] {
        &self.text
    }
    fn append(&mut self, bytes: &[u8]) {
        let used = self.text.iter().position(|&c| c == 0).unwrap_or(self.text.len());
        // The last byte stays 0: the text is read as a C string.
        let room = self.text.len().saturating_sub(used + 1);
        for (to, from) in self.text.iter_mut().skip(used).zip(bytes.iter().take(room)) {
            *to = *from;
        }
    }
    fn append_number(&mut self, mut n: u64) {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            if let Some(d) = digits.get_mut(at) {
                *d = b'0' + (n % 10) as u8;
            }
            n /= 10;
            if n == 0 || at == 0 {
                break;
            }
        }
        self.append(digits.get(at..).unwrap_or(&[]));
    }
}

// The objects in the order they were added, with their indexes. No allocation: each step picks the lowest sequence number past the last one.
pub(crate) fn in_order(objs: &[Option<Object>]) -> impl Iterator<Item = (usize, &Object)> {
    let mut last: Option<u64> = None;
    core::iter::from_fn(move || {
        let next = objs
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.as_ref().map(|o| (i, o)))
            .filter(|(_, o)| last.is_none_or(|l| o.seq > l))
            .min_by_key(|(_, o)| o.seq)?;
        last = Some(next.1.seq);
        Some(next)
    })
}

pub(crate) fn visible<'a>(objs: &'a [Option<Object>], sees: &'a [u64], scope: u32) -> impl Iterator<Item = (usize, &'a Object)> {
    let mut own = (scope != GLOBAL).then(|| in_order(objs).filter(move |(_, o)| o.scope == scope)).into_iter().flatten().peekable();
    let mut seen = sees
        .as_chunks::<3>()
        .0
        .iter()
        .filter(move |&&[_, by, _]| by == scope as u64)
        .filter_map(move |&[seq, _, i]| Some((seq, i as usize, objs.get(i as usize)?.as_ref()?)))
        .peekable();
    let list = core::iter::from_fn(move || match (own.peek(), seen.peek()) {
        (Some((_, o)), Some(&(seq, ..))) if o.seq < seq => own.next(),
        (_, Some(_)) => seen.next().map(|(_, i, o)| (i, o)),
        (_, None) => own.next(),
    });
    in_order(objs).filter(|(_, o)| o.scope == GLOBAL).chain(list)
}

pub struct Set<'a> {
    pub(crate) objs: &'a mut [Option<Object>],
    pub(crate) cfg: Config,
    pub(crate) unresolved: Unresolved,
    // The resolvers left to run, three words each: the guest address the result goes to, the resolver, and 1 once applied.
    pub(crate) ifuncs: Grow<u64>,
    pub(crate) sees: Grow<u64>,
    // With tls_block = 0, the end of the layout: no block is placed below an earlier one. Else where the first block may start.
    tls_end: u64,
    tls_align: u64,
    tls_modules: u32,
    tls_closed: bool,
    next_seq: u64,
    next_init_seq: u64,
    pub message: Message,
}

impl<'a> Set<'a> {
    // objs is the room for the objects, every slot None.
    pub fn new(objs: &'a mut [Option<Object>], cfg: Config) -> Set<'a> {
        let tls_end = cfg.tls_reserved.max(TLS_CONTROL);
        let tls_align = if cfg.tls_block == 0 { TLS_CONTROL } else { cfg.tls_block_align };
        Set {
            objs,
            cfg,
            unresolved: Unresolved { entries: Grow::new(), pool: Grow::new() },
            ifuncs: Grow::new(),
            sees: Grow::new(),
            tls_end,
            tls_align,
            tls_modules: 0,
            tls_closed: false,
            next_seq: 0,
            next_init_seq: 0,
            message: Message::new(None),
        }
    }
    // Drop every object: the slots are the caller's memory and are not dropped with the set.
    pub fn clear(&mut self) {
        for o in self.objs.iter_mut() {
            *o = None;
        }
    }

    // Record why a call failed and return its code.
    pub(crate) fn fail(&mut self, f: Fail) -> i32 {
        let Set { message, objs, .. } = self;
        *message = Message::new(f.sym);
        if let Some((obj, _)) = f.sym {
            if let Some(Some(o)) = objs.get(obj as usize) {
                message.append(o.name());
                message.append(b": ");
            }
        }
        message.append(f.text.as_bytes());
        if let Some(n) = f.num {
            message.append(b" ");
            message.append_number(n);
        }
        if let Some((obj, name)) = f.sym {
            if let Some(name) = objs.get(obj as usize).and_then(|o| o.as_ref()).and_then(|o| o.string(name as u64)) {
                message.append(b": ");
                message.append(name);
            }
        }
        f.code
    }
    pub fn message_symbol_z(&self) -> Option<(u32, &[u8])> {
        let (object, name) = self.message.sym?;
        Some((object, self.object(object).ok()?.string_z(u64::from(name))?))
    }
    pub(crate) fn object(&self, i: u32) -> Result<&Object, Fail> {
        self.objs.get(i as usize).and_then(|o| o.as_ref()).ok_or(NO_OBJECT)
    }

    pub fn measure(&mut self, file: &[u8]) -> Result<(u64, u64), i32> {
        measure(file).map_err(|f| self.fail(f))
    }

    // The lowest multiple of align in [lo, hi) where size bytes overlap no object. Each object can push the candidate up once, past its end.
    pub fn propose(&self, size: u64, align: u64, lo: u64, hi: u64) -> Result<Option<u64>, Fail> {
        if size == 0 || !align.is_power_of_two() {
            return Err(bad("the size is 0 or the alignment is not a power of two"));
        }
        let up = |a: u64| a.checked_add(align - 1).map(|a| a & !(align - 1));
        let Some(mut at) = up(lo) else { return Ok(None) };
        loop {
            let Some(end) = at.checked_add(size).filter(|&e| e <= hi) else { return Ok(None) };
            // The lowest object that overlaps the candidate: the next candidate is past it, and no object is skipped that way.
            let blocker = self.objs.iter().flatten().filter(|o| o.lo < end && at < o.hi).map(|o| o.hi).min();
            match blocker.map(up) {
                None => return Ok(Some(at)),
                Some(None) => return Ok(None),
                Some(Some(next)) => at = next,
            }
        }
    }

    pub fn add(&mut self, mem: &EngineMem, file: &[u8], name: &[u8], addr: u64, scope: u32) -> Result<u32, i32> {
        self.add_object(mem, file, name, addr, scope).map_err(|f| self.fail(f))
    }
    fn add_object(&mut self, mem: &EngineMem, file: &[u8], name: &[u8], addr: u64, scope: u32) -> Result<u32, Fail> {
        let slot = self.objs.iter().position(|o| o.is_none()).ok_or(bad("the set is full (armu_so_config.max_objects)"))?;
        let (mut o, l) = Object::parse(file, name)?;
        let size = l.hi - l.lo;
        if !addr.is_multiple_of(l.align) {
            return Err(bad("the address is not a multiple of the object's alignment"));
        }
        let end = addr.checked_add(size).ok_or(range("the object wraps the address space"))?;
        if self.objs.iter().flatten().any(|other| other.lo < end && addr < other.hi) {
            return Err(bad("the range overlaps an object of the set"));
        }
        o.seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        o.bias = addr.wrapping_sub(l.lo);
        o.lo = addr;
        o.hi = end;
        o.scope = scope;
        if let Some(t) = o.tls.as_mut() {
            let fixed = self.cfg.tls_block != 0;
            if self.tls_closed {
                return Err(stale("the object has a PT_TLS segment and the thread-local layout is closed (armu_so_tls_layout)"));
            }
            if fixed && t.align > self.tls_align {
                return Err(stale(
                    "the alignment of the object's PT_TLS segment is above that of the thread-local block (armu_so_config.tls_block_align)",
                ));
            }
            // Congruent to the segment's address modulo its alignment: the block of a thread is aligned to the largest alignment, so the variables
            // then have in every thread the alignment the linker gave them.
            let (limit, full) = if fixed {
                (self.cfg.tls_block, stale("the object's PT_TLS segment does not fit the thread-local block (armu_so_config.tls_block)"))
            } else {
                (u64::MAX, bad("the thread-local blocks are too large"))
            };
            t.offset = if fixed {
                let block = |slot: u64| self.objs.get(slot as usize).and_then(|o| o.as_ref()?.tls);
                let mut slots = Grow::<u64>::new();
                for (slot, _) in self.objs.iter().enumerate().filter(|(_, o)| o.as_ref().is_some_and(|o| o.tls.is_some())) {
                    slots.push(&[slot as u64])?;
                }
                slots.items_mut().sort_unstable_by_key(|&slot| block(slot).map(|b| b.offset));
                let blocks = slots.items().iter().filter_map(|&slot| block(slot)).map(|b| (b.offset, b.memsz));
                place_free(self.tls_end, t.vaddr, t.align, t.memsz, limit, blocks)
            } else {
                place(self.tls_end, t.vaddr, t.align, t.memsz, limit)
            }
            .ok_or(full)?;
            t.module = self.tls_modules.checked_add(1).ok_or(bad("too many objects with thread-local storage"))?;
        }
        static ZEROS: [u8; PAGE as usize] = [0; PAGE as usize];
        let mut a = addr;
        while a < end {
            mem.write(a, &ZEROS).map_err(|_| OUTSIDE)?;
            a = a.wrapping_add(PAGE);
        }
        for i in 0..l.phnum {
            let p = ph(file, &l, i).ok_or(malformed("the program header table is outside the file"))?;
            if p.kind != PT_LOAD || p.memsz == 0 {
                continue;
            }
            // layout checked that the bytes are in the file and that the segment is inside [lo, hi).
            let bytes = usize::try_from(p.offset).ok().zip(usize::try_from(p.filesz).ok()).and_then(|(at, n)| file.get(at..at.checked_add(n)?));
            mem.write(o.bias.wrapping_add(p.vaddr), bytes.ok_or(malformed("a PT_LOAD segment is outside the file"))?).map_err(|_| OUTSIDE)?;
        }
        if let Some(t) = o.tls {
            if self.cfg.tls_block == 0 {
                self.tls_end = t.offset.checked_add(t.memsz).ok_or(bad("the thread-local blocks are too large"))?;
            }
            self.tls_align = self.tls_align.max(t.align);
            self.tls_modules = t.module;
        }
        if let Some(room) = self.objs.get_mut(slot) {
            *room = Some(o);
        }
        Ok(slot as u32)
    }

    pub fn see(&mut self, scope: u32, object: u32) -> Result<(), i32> {
        self.see_object(scope, object).map_err(|f| self.fail(f))
    }
    fn see_object(&mut self, scope: u32, object: u32) -> Result<(), Fail> {
        let own = self.object(object)?.scope;
        if scope == GLOBAL {
            return Err(bad("the global scope sees only its own objects"));
        }
        let entries = self.sees.items().as_chunks::<3>().0;
        if own == GLOBAL || own == scope || entries.iter().any(|&[_, by, seen]| by == scope as u64 && seen == object as u64) {
            return Err(bad("the scope already searches the object"));
        }
        // An entry is dropped with the last object of its scope, so one made before the first would outlive a load that never came.
        if !self.objs.iter().flatten().any(|o| o.scope == scope) {
            return Err(bad("the scope holds no object"));
        }
        self.sees.push(&[self.next_seq, scope as u64, object as u64])?;
        self.next_seq = self.next_seq.saturating_add(1);
        Ok(())
    }

    pub fn count(&self) -> u32 {
        self.objs.iter().rposition(|o| o.is_some()).map_or(0, |i| i as u32 + 1)
    }
    pub fn find(&self, name: &[u8]) -> Option<u32> {
        self.objs.iter().position(|o| o.as_ref().is_some_and(|o| o.is_named(name))).map(|i| i as u32)
    }

    pub fn tls_layout(&mut self) -> (u64, u64) {
        if self.cfg.tls_block != 0 {
            return (self.cfg.tls_block, self.tls_align);
        }
        self.tls_closed = true;
        (self.tls_end, self.tls_align)
    }
    pub fn tls_init(&mut self, mem: &EngineMem, block: u64) -> Result<(), i32> {
        self.tls_fill(mem, block).map_err(|f| self.fail(f))
    }
    fn tls_fill(&self, mem: &EngineMem, block: u64) -> Result<(), Fail> {
        let ends = self.objs.iter().flatten().filter_map(|o| o.tls).map(|t| t.offset.saturating_add(t.memsz));
        let end = if self.cfg.tls_block == 0 { self.tls_end } else { ends.fold(self.tls_end, u64::max) };
        if !block.is_multiple_of(self.tls_align) || block.checked_add(end).is_none() {
            return Err(bad("the thread-local block is not aligned or wraps the address space"));
        }
        zero(mem, block, end)?;
        for o in self.objs.iter().flatten() {
            let Some(t) = o.tls else { continue };
            // add_object placed the block inside [TLS_CONTROL, end), and filesz is at most memsz.
            copy_image(mem, o, t, block.wrapping_add(t.offset))?;
        }
        Ok(())
    }
    // false: the object has no PT_TLS segment.
    pub fn tls_init_object(&mut self, mem: &EngineMem, object: u32, at: u64) -> Result<bool, i32> {
        self.tls_fill_object(mem, object, at).map_err(|f| self.fail(f))
    }
    fn tls_fill_object(&self, mem: &EngineMem, object: u32, at: u64) -> Result<bool, Fail> {
        let o = self.object(object)?;
        let Some(t) = o.tls else { return Ok(false) };
        if at & (t.align - 1) != t.vaddr & (t.align - 1) || at.checked_add(t.memsz).is_none() {
            return Err(bad("the address of the object's thread-local block is not congruent to p_vaddr or wraps the address space"));
        }
        copy_image(mem, o, t, at)?;
        // parse checked that filesz is at most memsz.
        zero(mem, at.wrapping_add(t.filesz), t.memsz - t.filesz)?;
        Ok(true)
    }

    // The objects in the order their initialisers run: each after the objects it needs. out receives object indexes; the result is how many.
    // A depth-first walk of the DT_NEEDED names from each object in the order added, without recursion: the stack holds an object and the
    // number of its names already followed, and no object is pushed twice.
    fn init_order(&self, out: &mut [u64], stack: &mut [u64], seen: &mut [u64]) -> usize {
        let (mut n, mut depth) = (0usize, 0usize);
        for (root, _) in in_order(self.objs) {
            if seen.get(root).is_none_or(|&s| s != 0) {
                continue;
            }
            if let Some(s) = seen.get_mut(root) {
                *s = 1;
            }
            if let Some(top) = stack.get_mut(0..2) {
                top.copy_from_slice(&[root as u64, 0]);
                depth = 1;
            }
            while depth > 0 {
                let Some(&[obj, next]) = stack.get((depth - 1) * 2..depth * 2).and_then(|s| <&[u64; 2]>::try_from(s).ok()) else { break };
                let needed = self.objs.get(obj as usize).and_then(|o| o.as_ref()).and_then(|o| o.needed(next as u32).map(|name| (name, o.scope)));
                let Some((name, scope)) = needed else {
                    if let Some(slot) = out.get_mut(n) {
                        *slot = obj;
                        n += 1;
                    }
                    depth -= 1;
                    continue;
                };
                if let Some(count) = stack.get_mut((depth - 1) * 2 + 1) {
                    *count = next + 1;
                }
                let Some((dep, _)) = visible(self.objs, self.sees.items(), scope).find(|(_, o)| o.is_named(name)) else { continue };
                if seen.get(dep).is_some_and(|&s| s == 0) {
                    if let Some(s) = seen.get_mut(dep) {
                        *s = 1;
                    }
                    if let Some(top) = stack.get_mut(depth * 2..depth * 2 + 2) {
                        top.copy_from_slice(&[dep as u64, 0]);
                        depth += 1;
                    }
                }
            }
        }
        n
    }
    fn order(&self) -> Result<(Block<u64>, usize), Fail> {
        let room = self.objs.len();
        let mut out = Block::zeroed(room).ok_or(NO_MEMORY)?;
        let mut stack = Block::zeroed(room.checked_mul(2).ok_or(NO_MEMORY)?).ok_or(NO_MEMORY)?;
        let mut seen = Block::zeroed(room).ok_or(NO_MEMORY)?;
        let n = self.init_order(&mut out, &mut stack, &mut seen);
        Ok((out, n))
    }

    // Append the functions of one array of an object, read from guest memory, forward or backward.
    fn array(mem: &EngineMem, o: &Object, array: (u64, u64), backward: bool, out: &mut [u64], n: &mut usize) -> Result<(), Fail> {
        let entries = array.1 / 8;
        for i in 0..entries {
            let at = if backward { entries - 1 - i } else { i };
            let mut word = [0u8; 8];
            mem.read(o.bias.wrapping_add(array.0).wrapping_add(at * 8), &mut word).map_err(|_| OUTSIDE)?;
            let f = u64::from_le_bytes(word);
            // A null entry is not a function: linkers leave one where a section was discarded.
            if f != 0 {
                Self::list(f, out, n);
            }
        }
        Ok(())
    }
    fn list(f: u64, out: &mut [u64], n: &mut usize) {
        if let Some(slot) = out.get_mut(*n) {
            *slot = f;
        }
        *n = n.saturating_add(1);
    }

    pub fn init_list(&mut self, mem: &EngineMem, out: &mut [u64]) -> Result<usize, i32> {
        self.inits(mem, out).map_err(|f| self.fail(f))
    }
    fn inits(&mut self, mem: &EngineMem, out: &mut [u64]) -> Result<usize, Fail> {
        let (order, objects) = self.order()?;
        let mut n = 0;
        let due = |o: &Object| o.state == State::Relocated && o.init_seq.is_none();
        for &i in order.iter().take(objects) {
            let Some(Some(o)) = self.objs.get(i as usize) else { continue };
            if !due(o) {
                continue;
            }
            if let Some(f) = o.init {
                Self::list(o.bias.wrapping_add(f), out, &mut n);
            }
            Self::array(mem, o, o.init_array, false, out, &mut n)?;
        }
        if n <= out.len() {
            for &i in order.iter().take(objects) {
                if let Some(Some(o)) = self.objs.get_mut(i as usize) {
                    if due(o) {
                        o.init_seq = Some(self.next_init_seq);
                        self.next_init_seq = self.next_init_seq.saturating_add(1);
                    }
                }
            }
        }
        Ok(n)
    }
    pub fn fini_list(&mut self, mem: &EngineMem, object: u32, out: &mut [u64]) -> Result<usize, i32> {
        self.finis(mem, object, out).map_err(|f| self.fail(f))
    }
    fn finis(&self, mem: &EngineMem, object: u32, out: &mut [u64]) -> Result<usize, Fail> {
        if object != ANY {
            self.object(object)?;
        }
        let mut n = 0;
        let mut before = u64::MAX;
        // No allocation: each step picks the highest init_seq below the last one.
        while let Some((i, o, seq)) = self
            .objs
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.as_ref().and_then(|o| o.init_seq.map(|seq| (i, o, seq))))
            .filter(|&(_, _, seq)| seq < before)
            .max_by_key(|&(_, _, seq)| seq)
        {
            before = seq;
            if object != ANY && object as usize != i {
                continue;
            }
            Self::array(mem, o, o.fini_array, true, out, &mut n)?;
            if let Some(f) = o.fini {
                Self::list(o.bias.wrapping_add(f), out, &mut n);
            }
        }
        Ok(n)
    }

    pub fn info(&self, object: u32) -> Result<Info, Fail> {
        let o = self.object(object)?;
        let at = |vaddr: u64| o.bias.wrapping_add(vaddr);
        Ok(Info {
            bias: o.bias,
            lo: o.lo,
            hi: o.hi,
            phdr: o.phdr_vaddr.map_or(0, at),
            dynamic: at(o.dynamic_vaddr),
            eh_frame_hdr: if o.eh_frame_hdr.1 == 0 { 0 } else { at(o.eh_frame_hdr.0) },
            eh_frame_hdr_size: o.eh_frame_hdr.1,
            tls_offset: o.tls.map_or(0, |t| t.offset),
            tls_size: o.tls.map_or(0, |t| t.memsz),
            tls_module: o.tls.map_or(0, |t| t.module),
            phnum: o.phnum() as u32,
        })
    }
    pub fn phdr(&self, object: u32, i: u32) -> Result<&[u8], Fail> {
        let t = self.object(object)?.table(PHDRS);
        (i as usize).checked_mul(PHDR_SIZE).and_then(|at| t.get(at..at.checked_add(PHDR_SIZE)?)).ok_or(bad("no such program header"))
    }

    // dladdr. None: no object occupies addr. The symbol has name u32::MAX when the object has none that covers addr.
    pub fn addr(&self, addr: u64) -> Option<Symbol> {
        let (i, o) = self.objs.iter().enumerate().find_map(|(i, o)| o.as_ref().filter(|o| o.contains(addr)).map(|o| (i, o)))?;
        let mut best = Symbol { addr: 0, size: 0, object: i as u32, kind: 0, bind: 0, name: u32::MAX };
        for s in 0..o.nsyms {
            let Some(sym) = o.sym(s) else { break };
            // Defined symbols that name memory: not a thread-local one (its value is an offset), a section or a file.
            if sym.shndx == 0 || sym.shndx >= 0xff00 || !matches!(sym.kind(), 0 | 1 | 2 | 10) {
                continue;
            }
            let at = o.bias.wrapping_add(sym.value);
            let covers = addr == at || (addr > at && addr - at < sym.size);
            if covers && (best.name == u32::MAX || at > best.addr) {
                best = Symbol { addr: at, size: sym.size, object: i as u32, kind: sym.kind(), bind: sym.bind(), name: sym.name };
            }
        }
        Some(best)
    }
    // The name of the symbol with its NUL; a lone NUL when it has none.
    pub fn symbol_name_z(&self, s: &Symbol) -> &[u8] {
        self.objs.get(s.object as usize).and_then(|o| o.as_ref()).and_then(|o| o.string_z(s.name as u64)).unwrap_or(&[0])
    }

    // With the NUL.
    pub fn unresolved_name_z(&self, addr: u64) -> Option<&[u8]> {
        let k = addr.checked_sub(self.cfg.unresolved_lo)? / 4;
        self.unresolved.name_z(usize::try_from(k).ok()?)
    }

    pub fn remove(&mut self, object: u32) -> Result<(u64, u64), Fail> {
        let o = self.object(object)?;
        let (range, scope) = ((o.lo, o.hi), o.scope);
        // The resolvers of the object that were not run have nowhere to go.
        for [target, _, done] in self.ifuncs.items_mut().as_chunks_mut::<3>().0 {
            if *target >= range.0 && *target < range.1 {
                *done = 1;
            }
        }
        if let Some(slot) = self.objs.get_mut(object as usize) {
            *slot = None;
        }
        if self.message.sym.is_some_and(|(from, _)| from == object) {
            self.message.sym = None;
        }
        // The index will name another object, and a scope without objects of its own is over: the number may be used for a new load.
        let over = !self.objs.iter().flatten().any(|o| o.scope == scope);
        let entries = self.sees.items_mut();
        let mut kept = 0;
        for i in (0..entries.len()).step_by(3) {
            let Some(&[seq, by, seen]) = entries.get(i..i + 3).and_then(|e| <&[u64; 3]>::try_from(e).ok()) else { break };
            if seen != object as u64 && !(over && by == scope as u64) {
                if let Some(to) = entries.get_mut(kept..kept + 3) {
                    to.copy_from_slice(&[seq, by, seen]);
                }
                kept += 3;
            }
        }
        self.sees.truncate(kept);
        Ok(range)
    }
}

#[cfg(kani)]
mod proofs {
    use super::{place, place_free};

    // Any power of two an object's PT_TLS segment or the block may have.
    fn alignment() -> u64 {
        let shift: u32 = kani::any();
        kani::assume(shift <= 16);
        1 << shift
    }

    // The placement of a thread-local block for any p_vaddr, p_memsz and p_align of a file and any limit: what it gives is inside the limit, at
    // the lowest congruent offset, and apart from the next; what it refuses has no place.
    #[kani::proof]
    fn a_thread_local_block_is_placed_without_wrapping_or_refused() {
        let (end, vaddr, memsz, limit): (u64, u64, u64, u64) = (kani::any(), kani::any(), kani::any(), kani::any());
        let align = alignment();
        let congruent = |o: u64| o & (align - 1) == vaddr & (align - 1);
        match place(end, vaddr, align, memsz, limit) {
            Some(offset) => {
                assert!(offset >= end && offset - end < align && congruent(offset));
                assert!(offset.checked_add(memsz).is_some_and(|e| e <= limit));
                let (next_vaddr, next_memsz): (u64, u64) = (kani::any(), kani::any());
                if let Some(next) = place(offset + memsz, next_vaddr, alignment(), next_memsz, limit) {
                    assert!(next >= offset + memsz);
                }
                kani::cover!(offset > end && memsz > 0);
            }
            None => {
                let other: u64 = kani::any();
                kani::assume(other >= end && congruent(other));
                assert!(!other.checked_add(memsz).is_some_and(|e| e <= limit));
                kani::cover!(other.checked_add(memsz).is_some());
            }
        }
    }

    // The placement among any three blocks in the order of their offsets: what it gives is inside the limit, congruent, apart from each and the lowest such offset; what it
    // refuses has no such place.
    #[kani::proof]
    #[kani::unwind(5)]
    fn a_thread_local_block_is_placed_apart_from_the_others_or_refused() {
        let (start, vaddr, memsz, limit): (u64, u64, u64, u64) = (kani::any(), kani::any(), kani::any(), kani::any());
        let align = alignment();
        let blocks: [(u64, u64); 3] = kani::any();
        kani::assume(blocks[0].0 <= blocks[1].0 && blocks[1].0 <= blocks[2].0);
        let free = |o: u64| {
            o >= start
                && o & (align - 1) == vaddr & (align - 1)
                && o.checked_add(memsz)
                    .is_some_and(|e| e <= limit && blocks.iter().all(|&(from, size)| o.max(from) >= e.min(from.saturating_add(size))))
        };
        let other: u64 = kani::any();
        match place_free(start, vaddr, align, memsz, limit, blocks.iter().copied()) {
            Some(offset) => {
                assert!(free(offset));
                assert!(other >= offset || !free(other));
                let [(low, low_size), (high, high_size), _] = blocks;
                let below = low_size > 0 && low.checked_add(low_size).is_some_and(|e| e <= offset);
                kani::cover!(below && high_size > 0 && memsz > 0 && offset + memsz <= high);
            }
            None => {
                assert!(!free(other));
                kani::cover!(other >= start && other.checked_add(memsz).is_some_and(|e| e <= limit));
            }
        }
    }
}

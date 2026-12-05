// Symbol lookup and relocation of the objects of a set (include/armuser/so.h). Written from the System V gABI (symbol table, hash table, dynamic
// relocation), the GNU hash table (DT_GNU_HASH as described on the binutils mailing list in 2006) and RELR descriptions that accompany it, the ELF for the Arm 64-bit Architecture ABI (relocation types, the
// thread-local models and descriptors) and the published description of Android's packed relocation encoding.
use crate::so::*;
use crate::{le32, le64, EngineMem};

const R_AARCH64_NONE: u32 = 0;
const R_AARCH64_ABS64: u32 = 257;
const R_AARCH64_COPY: u32 = 1024;
const R_AARCH64_GLOB_DAT: u32 = 1025;
const R_AARCH64_JUMP_SLOT: u32 = 1026;
const R_AARCH64_RELATIVE: u32 = 1027;
// The ABI leaves it to the platform which of 1028 and 1029 is which; this is the assignment of the GNU and LLVM tools.
const R_AARCH64_TLS_DTPMOD64: u32 = 1028;
const R_AARCH64_TLS_DTPREL64: u32 = 1029;
const R_AARCH64_TLS_TPREL64: u32 = 1030;
const R_AARCH64_TLSDESC: u32 = 1031;
const R_AARCH64_IRELATIVE: u32 = 1032;

const STB_LOCAL: u8 = 0;
const STB_GLOBAL: u8 = 1;
const STB_WEAK: u8 = 2;
const STB_GNU_UNIQUE: u8 = 10;
const STT_TLS: u8 = 6;
const STT_GNU_IFUNC: u8 = 10;
const SHN_UNDEF: u16 = 0;
const SHN_ABS: u16 = 0xfff1;
const STV_DEFAULT: u8 = 0;
const STV_PROTECTED: u8 = 3;
const VERSYM_HIDDEN: u16 = 0x8000;

const BAD_TARGET: Fail = malformed("a relocation changes a word outside the writable segments of its object");
const BAD_SYMBOL: Fail = malformed("a relocation names a symbol outside the symbol table");
const BAD_PACKED: Fail = malformed("the packed relocation table is malformed");

fn sysv_hash(name: &[u8]) -> u32 {
    let mut h = 0u32;
    for &c in name {
        h = (h << 4).wrapping_add(c as u32);
        let g = h & 0xf000_0000;
        h ^= g >> 24;
        h &= !g;
    }
    h
}
fn gnu_hash(name: &[u8]) -> u32 {
    name.iter().fold(5381u32, |h, &c| h.wrapping_mul(33).wrapping_add(c as u32))
}

// A name and its two hashes, computed once for a search of every object.
#[derive(Clone, Copy)]
pub(crate) struct Name<'a> {
    bytes: &'a [u8],
    sysv: u32,
    gnu: u32,
}
impl<'a> Name<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Name<'a> {
        Name { bytes, sysv: sysv_hash(bytes), gnu: gnu_hash(bytes) }
    }
}

impl Object {
    // Whether symbol i is a definition other objects may bind to, by this name.
    fn defines(&self, i: usize, name: &[u8]) -> Option<Sym> {
        let s = self.sym(i)?;
        let visible = matches!(s.other & 3, STV_DEFAULT | STV_PROTECTED) && matches!(s.bind(), STB_GLOBAL | STB_WEAK | STB_GNU_UNIQUE);
        // Types 0 to 2, 5, 6 and 10: no type, object, function, common, thread-local, indirect function. A section or a file names nothing.
        let named = matches!(s.kind(), 0 | 1 | 2 | 5 | 6 | 10);
        (s.shndx != SHN_UNDEF && visible && named && self.string(s.name as u64) == Some(name)).then_some(s)
    }
    // Of the definitions of a name in one object, the default version wins; a hidden version (one a versioned reference alone would bind to) is
    // taken when there is no other.
    fn hidden(&self, i: usize) -> bool {
        i.checked_mul(2).and_then(|at| crate::le16(self.table(VERSYM), at)).is_some_and(|v| v & VERSYM_HIDDEN != 0)
    }

    // The definition of a name in this object: its symbol index.
    pub(crate) fn lookup(&self, name: &Name) -> Option<(usize, Sym)> {
        let mut fallback = None;
        let mut consider = |i: usize| -> Option<(usize, Sym)> {
            let s = self.defines(i, name.bytes)?;
            if self.hidden(i) {
                fallback = fallback.or(Some((i, s)));
                return None;
            }
            Some((i, s))
        };
        let t = self.table(GNU_HASH);
        if !t.is_empty() {
            let (nbuckets, symoffset, bloom_size, shift) = (le32(t, 0)? as usize, le32(t, 4)? as usize, le32(t, 8)? as usize, le32(t, 12)?);
            // The filter: two bits of one 64-bit word, chosen by the hash, are set for every name in the table.
            let word = le64(t, 16usize.checked_add(((name.gnu as usize / 64) & bloom_size.checked_sub(1)?).checked_mul(8)?)?)?;
            let bits = 1u64 << (name.gnu % 64) | 1u64 << (name.gnu.checked_shr(shift).unwrap_or(0) % 64);
            if word & bits != bits || nbuckets == 0 {
                return None;
            }
            let buckets = 16usize.checked_add(bloom_size.checked_mul(8)?)?;
            let chains = buckets.checked_add(nbuckets.checked_mul(4)?)?;
            let mut i = le32(t, buckets.checked_add((name.gnu as usize % nbuckets).checked_mul(4)?)?)? as usize;
            if i < symoffset {
                return None;
            }
            // A chain is a run of symbols that ends at the entry with bit 0 set; the table was copied up to the last symbol, so the walk ends there at the latest.
            while i < self.nsyms {
                let h = le32(t, chains.checked_add((i - symoffset).checked_mul(4)?)?)?;
                if h | 1 == name.gnu | 1 {
                    if let Some(found) = consider(i) {
                        return Some(found);
                    }
                }
                if h & 1 != 0 {
                    break;
                }
                i += 1;
            }
            return fallback;
        }
        let t = self.table(HASH);
        let (nbucket, nchain) = (le32(t, 0)? as usize, le32(t, 4)? as usize);
        if nbucket == 0 {
            return None;
        }
        let chain_at = |i: usize| 8usize.checked_add(nbucket.checked_add(i)?.checked_mul(4)?);
        let mut i = le32(t, 8usize.checked_add((name.sysv as usize % nbucket).checked_mul(4)?)?)? as usize;
        // A chain visits each symbol once at most: more steps than symbols is a loop in a damaged table.
        let mut steps = 0;
        while i != 0 && i < nchain && steps < nchain {
            if let Some(found) = consider(i) {
                return Some(found);
            }
            i = le32(t, chain_at(i)?)? as usize;
            steps += 1;
        }
        fallback
    }
}

// What a reference resolved to.
#[derive(Clone, Copy)]
enum Bound {
    Null,                          // a weak reference nobody defines
    Address(u64),                  // the embedder's address, the unresolved address, or an absolute symbol
    Def { object: u32, sym: Sym }, // a definition in an object of the set
}

struct Link<'s, 'r> {
    objs: &'s [Option<Object>],
    cfg: Config,
    unresolved: &'s mut Unresolved,
    ifuncs: &'s mut Grow<u64>,
    mem: &'s EngineMem,
    resolver: &'r mut dyn Resolver,
    // The last reference bound, by object and symbol index: the relocations of one symbol come together.
    last: Option<(u32, u64, Bound)>,
}

impl<'s> Link<'s, '_> {
    // The reference lives as long as the set's objects, not as this borrow of the link: a relocation reads an object's tables while it writes the lists.
    fn obj(&self, i: u32) -> Result<&'s Object, Fail> {
        let objs: &'s [Option<Object>] = self.objs;
        objs.get(i as usize).and_then(|o| o.as_ref()).ok_or(bad("no such object"))
    }

    // The definition of a name in the set: the referencing object first if it was linked with DT_SYMBOLIC, then every object in the order added.
    fn search(&self, from: u32, name: &Name) -> Option<(u32, Sym)> {
        if let Ok(o) = self.obj(from) {
            if o.symbolic {
                if let Some((_, s)) = o.lookup(name) {
                    return Some((from, s));
                }
            }
        }
        crate::so::in_order(self.objs).find_map(|(i, o)| o.lookup(name).map(|(_, s)| (i as u32, s)))
    }

    // The address of an unresolved symbol: the one it has if it was met before, else the next of the range.
    fn unresolved_address(&mut self, from: u32, sym: &Sym, name: &[u8]) -> Result<u64, Fail> {
        let undefined = Fail { code: armuser_core::ffi::ARMU_ERR_ARG, text: "undefined symbol", num: None, sym: Some((from, sym.name)) };
        let mut k = 0usize;
        while let Some(known) = self.unresolved.name(k) {
            if known == name {
                break;
            }
            k += 1;
        }
        let address = (k as u64).checked_mul(4).filter(|&at| at < self.cfg.unresolved_size).and_then(|at| self.cfg.unresolved_lo.checked_add(at));
        let Some(address) = address else {
            return Err(if self.cfg.unresolved_size == 0 {
                undefined
            } else {
                Fail { text: "the unresolved range is full at the symbol", ..undefined }
            });
        };
        if self.unresolved.name(k).is_none() {
            let at = self.unresolved.pool.items().len() as u64;
            self.unresolved.pool.push(name)?;
            self.unresolved.pool.push(&[0])?;
            self.unresolved.entries.push(&[at])?;
        }
        Ok(address)
    }

    fn bind(&mut self, from: u32, index: u64) -> Result<Bound, Fail> {
        if let Some((o, i, b)) = self.last {
            if o == from && i == index {
                return Ok(b);
            }
        }
        let o = self.obj(from)?;
        let sym = usize::try_from(index).ok().and_then(|i| o.sym(i)).ok_or(BAD_SYMBOL)?;
        let own = Bound::Def { object: from, sym };
        let bound = if sym.shndx == SHN_ABS {
            Bound::Address(sym.value)
        } else if sym.bind() == STB_LOCAL || (sym.shndx != SHN_UNDEF && sym.other & 3 != STV_DEFAULT) {
            // A local symbol, and one that other objects cannot preempt, is the object's own.
            if sym.shndx == SHN_UNDEF {
                Bound::Null
            } else {
                own
            }
        } else {
            let name_z = o.string_z(sym.name as u64).ok_or(malformed("a symbol name is outside the string table"))?;
            let name = name_z.split_last().map_or(&[][..], |(_, n)| n);
            match self.search(from, &Name::new(name)) {
                Some((_, sym)) if sym.shndx == SHN_ABS => Bound::Address(sym.value),
                Some((object, sym)) => Bound::Def { object, sym },
                None => match self.resolver.resolve(name_z, sym.info) {
                    Some(address) => Bound::Address(address),
                    None if sym.bind() == STB_WEAK => Bound::Null,
                    None => Bound::Address(self.unresolved_address(from, &sym, name)?),
                },
            }
        };
        self.last = Some((from, index, bound));
        Ok(bound)
    }

    fn put(&self, addr: u64, value: u64) -> Result<(), Fail> {
        self.mem.write(addr, &value.to_le_bytes()).map_err(|_| OUTSIDE)
    }
    fn get(&self, addr: u64) -> Result<u64, Fail> {
        let mut word = [0u8; 8];
        self.mem.read(addr, &mut word).map_err(|_| OUTSIDE)?;
        Ok(u64::from_le_bytes(word))
    }

    // The offset from the thread pointer, or the module and the offset in its block, of the thread-local symbol a relocation names. Symbol 0 is
    // the object's own block, as the local-dynamic model uses it.
    fn tls(&mut self, from: u32, index: u64) -> Result<(Tls, u64), Fail> {
        const NO_TLS: Fail = malformed("a thread-local relocation names a symbol that is not thread-local, or an object without a PT_TLS segment");
        let (object, value) = if index == 0 {
            (from, 0)
        } else {
            match self.bind(from, index)? {
                Bound::Def { object, sym } if sym.kind() == STT_TLS => (object, sym.value),
                Bound::Null | Bound::Address(_) => {
                    let name = self.obj(from)?.sym(index as usize).map_or(0, |s| s.name);
                    return Err(Fail { sym: Some((from, name)), ..bad("a thread-local relocation names an undefined symbol") });
                }
                Bound::Def { .. } => return Err(NO_TLS),
            }
        };
        Ok((self.obj(object)?.tls.ok_or(NO_TLS)?, value))
    }

    // One relocation of object `from`: the word at file address offset, the type and symbol of info, and the addend, which a table without
    // addends keeps in the word itself.
    fn apply(&mut self, from: u32, offset: u64, info: u64, addend: Option<u64>) -> Result<(), Fail> {
        let kind = info as u32;
        let index = info >> 32;
        match kind {
            R_AARCH64_NONE => return Ok(()),
            R_AARCH64_RELATIVE
            | R_AARCH64_IRELATIVE
            | R_AARCH64_ABS64
            | R_AARCH64_GLOB_DAT
            | R_AARCH64_JUMP_SLOT
            | R_AARCH64_TLS_TPREL64
            | R_AARCH64_TLS_DTPMOD64
            | R_AARCH64_TLS_DTPREL64
            | R_AARCH64_TLSDESC => {}
            R_AARCH64_COPY => return Err(malformed("R_AARCH64_COPY is a relocation of an executable, not of a shared object")),
            other => return Err(Fail { num: Some(other as u64), ..malformed("unsupported relocation type") }),
        }
        let o = self.obj(from)?;
        let bias = o.bias;
        let at = o.writable_at(offset, if kind == R_AARCH64_TLSDESC { 16 } else { 8 }).ok_or(BAD_TARGET)?;
        // The addend of a descriptor without one is in its second word.
        let implicit = if kind == R_AARCH64_TLSDESC { at.wrapping_add(8) } else { at };
        // A PLT slot has no addend: in a REL table its word holds the lazy-binding target, not a value to add.
        let addend = match addend {
            Some(a) => a,
            None if kind == R_AARCH64_JUMP_SLOT => 0,
            None => self.get(implicit)?,
        };
        match kind {
            R_AARCH64_RELATIVE => self.put(at, bias.wrapping_add(addend)),
            R_AARCH64_IRELATIVE => self.ifuncs.push(&[at, bias.wrapping_add(addend), 0]),
            R_AARCH64_ABS64 | R_AARCH64_GLOB_DAT | R_AARCH64_JUMP_SLOT => match self.bind(from, index)? {
                Bound::Null => self.put(at, addend),
                Bound::Address(a) => self.put(at, a.wrapping_add(addend)),
                Bound::Def { object, sym } => {
                    let address = self.obj(object)?.bias.wrapping_add(sym.value);
                    if sym.kind() == STT_GNU_IFUNC {
                        // The value of the symbol is its resolver; the word gets what the resolver returns. No tool emits an addend here.
                        self.ifuncs.push(&[at, address, 0])
                    } else {
                        self.put(at, address.wrapping_add(addend))
                    }
                }
            },
            R_AARCH64_TLS_TPREL64 => {
                let (t, value) = self.tls(from, index)?;
                self.put(at, t.offset.wrapping_add(value).wrapping_add(addend))
            }
            R_AARCH64_TLS_DTPMOD64 => {
                let (t, _) = self.tls(from, index)?;
                self.put(at, t.module as u64)
            }
            R_AARCH64_TLS_DTPREL64 => {
                let (_, value) = self.tls(from, index)?;
                self.put(at, value.wrapping_add(addend))
            }
            R_AARCH64_TLSDESC => {
                if self.cfg.tlsdesc == 0 {
                    return Err(bad("the object has TLS descriptors and the set has no resolver for them (armu_so_config.tlsdesc)"));
                }
                let (t, value) = self.tls(from, index)?;
                self.put(at, self.cfg.tlsdesc)?;
                self.put(at.wrapping_add(8), t.offset.wrapping_add(value).wrapping_add(addend))
            }
            _ => Ok(()),
        }
    }

    // DT_RELA, DT_REL and DT_JMPREL: entries of 24 bytes with an addend or of 16 without.
    fn table(&mut self, from: u32, which: usize, with_addend: bool) -> Result<(), Fail> {
        let size = if with_addend { 24 } else { 16 };
        let mut at = 0usize;
        loop {
            let t = self.obj(from)?.table(which);
            let Some((offset, info)) = le64(t, at).zip(at.checked_add(8).and_then(|a| le64(t, a))) else { return Ok(()) };
            let addend = if with_addend { Some(at.checked_add(16).and_then(|a| le64(t, a)).ok_or(BAD_TARGET)?) } else { None };
            self.apply(from, offset, info, addend)?;
            at += size;
        }
    }

    // DT_RELR: relative relocations without addends, packed. An even entry is the address of one word and sets where the next bitmap starts,
    // one word further; an odd entry is a bitmap whose bits 1 to 63 select the words of the next 63 to relocate.
    fn relr(&mut self, from: u32) -> Result<(), Fail> {
        let mut at = 0usize;
        let mut next: Option<u64> = None;
        loop {
            let o = self.obj(from)?;
            let Some(entry) = le64(o.table(RELR), at) else { return Ok(()) };
            at += 8;
            let bias = o.bias;
            let relocate = |link: &Self, vaddr: u64| -> Result<(), Fail> {
                let word = link.obj(from)?.writable_at(vaddr, 8).ok_or(BAD_TARGET)?;
                link.put(word, link.get(word)?.wrapping_add(bias))
            };
            if entry & 1 == 0 {
                relocate(self, entry)?;
                next = entry.checked_add(8);
            } else {
                let start = next.ok_or(malformed("the DT_RELR table starts with a bitmap or leaves the address space"))?;
                for bit in 1..64u64 {
                    if entry >> bit & 1 != 0 {
                        relocate(self, start.checked_add((bit - 1) * 8).ok_or(BAD_TARGET)?)?;
                    }
                }
                next = start.checked_add(63 * 8);
            }
        }
    }

    // Android's packed table: "APS2", then signed LEB128 numbers: the count of relocations and the first offset, then groups. A group is its
    // size and flags, then the fields its flags say all its relocations share, then per relocation the fields they do not share. Offsets and
    // addends are deltas from the relocation before.
    fn packed(&mut self, from: u32, with_addend: bool) -> Result<(), Fail> {
        const BY_INFO: u64 = 1;
        const BY_OFFSET_DELTA: u64 = 2;
        const BY_ADDEND: u64 = 4;
        const HAS_ADDEND: u64 = 8;
        let o = self.obj(from)?;
        if o.table(PACKED).is_empty() {
            return Ok(());
        }
        if o.table(PACKED).get(..4) != Some(&b"APS2"[..]) {
            return Err(BAD_PACKED);
        }
        // A relocation that shares every field with its group takes no byte of the table, so the table does not bound the count it claims: the
        // object does, since two relocations of one word serve no purpose.
        let most = o.hi.wrapping_sub(o.lo);
        let mut at = 4usize;
        let mut number = |link: &Self| -> Result<u64, Fail> {
            let t = link.obj(from)?.table(PACKED);
            let (mut value, mut shift) = (0u64, 0u32);
            loop {
                let byte = *t.get(at).ok_or(BAD_PACKED)?;
                at += 1;
                if shift >= 64 {
                    return Err(BAD_PACKED);
                }
                value |= ((byte & 0x7f) as u64) << shift;
                shift += 7;
                if byte & 0x80 == 0 {
                    // Sign-extend from the last bit read.
                    if shift < 64 && byte & 0x40 != 0 {
                        value |= u64::MAX << shift;
                    }
                    return Ok(value);
                }
            }
        };
        let count = number(self)?;
        if count > most {
            return Err(BAD_PACKED);
        }
        let mut offset = number(self)?;
        let mut addend = 0u64;
        let mut done = 0u64;
        while done < count {
            let size = number(self)?;
            let flags = number(self)?;
            if size == 0 || size > count - done {
                return Err(BAD_PACKED);
            }
            let offset_delta = if flags & BY_OFFSET_DELTA != 0 { Some(number(self)?) } else { None };
            let group_info = if flags & BY_INFO != 0 { Some(number(self)?) } else { None };
            if flags & HAS_ADDEND == 0 {
                addend = 0;
            } else if flags & BY_ADDEND != 0 {
                addend = addend.wrapping_add(number(self)?);
            }
            for _ in 0..size {
                offset = offset.wrapping_add(match offset_delta {
                    Some(d) => d,
                    None => number(self)?,
                });
                let info = match group_info {
                    Some(i) => i,
                    None => number(self)?,
                };
                if flags & HAS_ADDEND != 0 && flags & BY_ADDEND == 0 {
                    addend = addend.wrapping_add(number(self)?);
                }
                self.apply(from, offset, info, with_addend.then_some(addend))?;
            }
            done += size;
        }
        Ok(())
    }

    fn object(&mut self, from: u32) -> Result<(), Fail> {
        let o = self.obj(from)?;
        let (jmprel_rela, packed_rela) = (o.jmprel_rela, o.packed_rela);
        self.relr(from)?;
        self.table(from, REL, false)?;
        self.table(from, RELA, true)?;
        self.packed(from, packed_rela)?;
        self.table(from, JMPREL, jmprel_rela)
    }
}

impl Set<'_> {
    pub fn relocate(&mut self, mem: &EngineMem, resolver: &mut dyn Resolver) -> Result<(), i32> {
        self.link(mem, resolver).map_err(|f| self.fail(f))
    }
    fn link(&mut self, mem: &EngineMem, resolver: &mut dyn Resolver) -> Result<(), Fail> {
        // Drop the resolvers that were applied; the ones still to run keep their place in the order.
        let mut kept = 0;
        let entries = self.ifuncs.items_mut();
        for i in (0..entries.len()).step_by(3) {
            let Some(&[target, f, done]) = entries.get(i..i + 3).and_then(|e| <&[u64; 3]>::try_from(e).ok()) else { break };
            if done == 0 {
                if let Some(to) = entries.get_mut(kept..kept + 3) {
                    to.copy_from_slice(&[target, f, done]);
                }
                kept += 3;
            }
        }
        self.ifuncs.truncate(kept);
        if self.objs.iter().flatten().any(|o| o.state == State::Failed) {
            return Err(stale("an object of the set failed to relocate: remove it"));
        }
        for from in 0..self.objs.len() {
            if self.objs.get(from).and_then(|o| o.as_ref()).is_none_or(|o| o.state != State::Added) {
                continue;
            }
            let mut link =
                Link { objs: self.objs, cfg: self.cfg, unresolved: &mut self.unresolved, ifuncs: &mut self.ifuncs, mem, resolver, last: None };
            let result = link.object(from as u32);
            if let Some(Some(o)) = self.objs.get_mut(from) {
                o.state = if result.is_ok() { State::Relocated } else { State::Failed };
            }
            result?;
        }
        Ok(())
    }

    pub fn ifunc_count(&self) -> usize {
        self.ifuncs.items().len() / 3
    }
    pub fn ifunc(&self, i: usize) -> Option<u64> {
        self.ifuncs.items().get(i.checked_mul(3)?.checked_add(1)?).copied()
    }
    pub fn ifunc_apply(&mut self, mem: &EngineMem, i: usize, value: u64) -> Result<(), i32> {
        let entry = i.checked_mul(3).and_then(|at| self.ifuncs.items_mut().get_mut(at..at.checked_add(3)?));
        let Some([target, _, done]) = entry else { return Err(self.fail(bad("no such indirect function"))) };
        // The target was checked to be a writable word of its object when the relocation was read.
        let written = *done != 0 || mem.write(*target, &value.to_le_bytes()).is_ok();
        *done = 1;
        if written {
            Ok(())
        } else {
            Err(self.fail(OUTSIDE))
        }
    }

    // dlsym: in one object, or in every object in the order added.
    pub fn sym(&self, object: u32, name: &[u8]) -> Result<Option<Symbol>, Fail> {
        let name = Name::new(name);
        let found = if object == ANY {
            crate::so::in_order(self.objs).find_map(|(i, o)| o.lookup(&name).map(|(_, s)| (i as u32, s)))
        } else {
            self.object(object)?.lookup(&name).map(|(_, s)| (object, s))
        };
        let Some((object, s)) = found else { return Ok(None) };
        let o = self.object(object)?;
        let addr = match (s.kind(), o.tls) {
            (STT_TLS, Some(t)) => t.offset.wrapping_add(s.value),
            _ if s.shndx == SHN_ABS => s.value,
            _ => o.bias.wrapping_add(s.value),
        };
        Ok(Some(Symbol { addr, size: s.size, object, kind: s.kind(), bind: s.bind(), name: s.name }))
    }
}

// brk and mmap bookkeeping: the areas of the direct region, and the lazy areas above it (linux.h, "Memory"). The pages are kept by GuestMem.
use crate::guest::MAX_AREAS;
use crate::host::{
    ARMU_ERRNO_EACCES, ARMU_ERRNO_EBADF, ARMU_ERRNO_EEXIST, ARMU_ERRNO_EFAULT, ARMU_ERRNO_EINVAL, ARMU_ERRNO_ENOMEM, ARMU_ERRNO_EOVERFLOW,
    ARMU_ERRNO_EPERM, ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET,
};
use crate::report::{Seg, PROT_EXEC, PROT_READ, PROT_WRITE};
use crate::shared::{span, Object, ObjectAt};
use crate::shared_file::{self, Backing};
use crate::syscall::calls::identity_state;
use crate::syscall::O_PATH;
use crate::{page_up, Proc, GUEST_LO, PAGE};
use crate::{ARMU_STOP_HOST, ARMU_STOP_MEMORY};
use std::collections::BTreeMap;

// errno numbers only this file uses (the Linux values).
const ARMU_ERRNO_ENODEV: i32 = 19;
use crate::syscall::ARMU_ERRNO_EOPNOTSUPP;
// Linux mmap constants (include/uapi/asm-generic/mman-common.h values, the ABI of AArch64).
pub(crate) const MAP_SHARED: u64 = 1;
const MAP_PRIVATE: u64 = 2;
const MAP_FIXED: u64 = 0x10;
pub(crate) const MAP_FIXED_NOREPLACE: u64 = 0x10_0000;
const MAP_ANONYMOUS: u64 = 0x20;
// A kernel ignores it. The loader of glibc sets it on the reservation that it maps the image of a library into.
const MAP_DENYWRITE: u64 = 0x800;
const MAP_GROWSDOWN: u64 = 0x100;
const MAP_NORESERVE: u64 = 0x4000;
const MAP_HUGETLB: u64 = 0x4_0000;
const MAP_HUGE_SHIFT: u32 = 26;
// The flags MAP_SHARED_VALIDATE takes: every MAP_* of Linux but MAP_SYNC.
const MAP_KNOWN: u64 = 0x3f << 26 | 0x17_f933;
const MREMAP_MAYMOVE: u64 = 1;
const MREMAP_FIXED: u64 = 2;
// No user address space of AArch64 Linux is larger (52 address bits).
const USER_SPACE: u64 = 1 << 52;
// The end of the address space of a process on a kernel with 48 bits of it: no fixed mapping passes it.
const TASK_SIZE: u64 = 1 << 48;
// A private anonymous mapping of this many bytes or more is a lazy area: a program maps that much to use a part of it (a heap to grow into, a pool
// of stacks, an arena), and what it does not touch then takes no memory. Below it a mapping is used whole as a rule (a block of malloc, a
// thread stack of musl) and stays in the direct region, the fast path of every access.
const LAZY_MIN: u64 = 1 << 20;
// The most mappings a process has (Proc::vm), each a record the layer keeps: the limit of a kernel (MAX_AREAS), which the areas count without the
// pieces of the program and of its interpreter (report.rs, map_image), and room for those.
const MAPPINGS_MOST: usize = MAX_AREAS + 16;
// No mapping that grows down comes within this many bytes of an accessible one below it (the stack guard gap of Linux).
const GUARD_GAP: u64 = 256 * PAGE;
const PROT_GROWSDOWN: u64 = 0x0100_0000;
const GROW_ROOM: u64 = 1 << 32;
// A move by mremap may make up to this many mappings more; a kernel refuses one with fewer left below its limit.
const MOVE_ROOM: usize = 3;

// Ranges [start, end) by start, disjoint, with the ones that touch joined: the lists this file keeps of the mappings (Proc::filed, shared,
// shared_ro, dontfork, wipefork). A call looks only at the ranges that meet its own range, so its cost does not grow with the number of ranges
// the process has made.
#[derive(Clone, Default)]
pub(crate) struct Ranges(BTreeMap<u64, u64>);

impl Ranges {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn iter(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().map(|(&a, &b)| (a, b))
    }
    // The ranges that hold a byte of [lo, hi), whole, in address order.
    pub fn within(&self, lo: u64, hi: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let first = self.0.range(..lo).next_back().filter(|r| *r.1 > lo).map_or(lo, |r| *r.0);
        self.0.range(first..hi.max(first)).map(|(&a, &b)| (a, b))
    }
    pub fn overlaps(&self, lo: u64, hi: u64) -> bool {
        self.within(lo, hi).next().is_some()
    }
    // Adds [lo, hi), joined with the ranges it overlaps or touches.
    pub fn push(&mut self, (lo, hi): (u64, u64)) {
        if lo >= hi {
            return;
        }
        let first = self.0.range(..lo).next_back().filter(|r| *r.1 >= lo).map_or(lo, |r| *r.0);
        let met: Vec<(u64, u64)> = self.0.range(first..=hi).map(|(&a, &b)| (a, b)).collect();
        let (mut a, mut b) = (lo, hi);
        for (s, e) in met {
            self.0.remove(&s);
            (a, b) = (a.min(s), b.max(e));
        }
        self.0.insert(a, b);
    }
    pub fn extend(&mut self, more: impl IntoIterator<Item = (u64, u64)>) {
        for r in more {
            self.push(r);
        }
    }
    // Takes [lo, hi) out.
    pub fn cut(&mut self, lo: u64, hi: u64) {
        let met: Vec<(u64, u64)> = self.within(lo, hi).collect();
        for (s, e) in met {
            self.0.remove(&s);
            if s < lo {
                self.0.insert(s, lo);
            }
            if e > hi {
                self.0.insert(hi, e);
            }
        }
    }
}

// What mmap has read of a file before it maps it (Proc::read_first).
struct FirstPiece {
    hfd: i32,
    was: i64,
    chunk: Vec<u8>,
    got: usize,
}

impl Proc {
    pub(crate) fn sys_brk(&mut self, addr: u64) -> i64 {
        let limit = self.maps.first().map_or(self.stack_lo, |m| m.0);
        if addr < self.brk_lo || addr > limit {
            return self.brk as i64; // Linux reports a refused request by returning the unchanged break
        }
        let (old, new) = (page_up(self.brk), page_up(addr));
        if addr > self.brk {
            // The new pages are taken zeroed. The rest of the last page keeps its bytes: a kernel keeps the page a break came down into.
            if !identity_state::address_space(self, addr - self.brk) || (new > old && !self.mem.take(old, new - old)) {
                return self.brk as i64;
            }
        } else if new < old {
            // What was mapped at a fixed address inside the heap goes with the pages, as a kernel unmaps the range the break leaves.
            self.mem.give(new, old - new);
            self.forget(new, old);
        }
        // What the break grows over can be written, the rest of the last page of the image too.
        if addr > self.brk {
            self.mem.unguard(self.brk, new);
        }
        #[cfg(feature = "aarch32")]
        if new > old {
            self.mem.protect(old, new, 3);
        }
        self.brk = addr;
        self.brk as i64
    }

    pub(crate) fn sys_mmap(&mut self, addr: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> i64 {
        self.map(addr, len, prot, flags, fd, offset, false)
    }

    // mmap, for the system call and for a kind of descriptor that maps itself as anonymous memory and then writes its contents there (a memory
    // file): with contents the mapping takes its pages whatever its protection. A mapping that has contents is never a reservation, whose pages
    // belong to nobody until mprotect opens them, zeroed.
    pub(crate) fn map(&mut self, addr: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64, contents: bool) -> i64 {
        // In the order of the arm64 kernel: the offset, then the descriptor, then the map type and the length, then what the file allows.
        if !offset.is_multiple_of(PAGE) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        let file = if flags & MAP_ANONYMOUS == 0 {
            let Some(f) =
                self.fds.get(usize::try_from(fd).unwrap_or(usize::MAX)).and_then(|d| d.file.clone()).filter(|f| f.status.get() as u64 & O_PATH == 0)
            else {
                return -(ARMU_ERRNO_EBADF as i64);
            }; // an O_PATH descriptor maps nothing
            Some(f)
        } else {
            None
        };
        // The type of the mapping is the low two bits: 1 shared, 2 private, 3 shared with the flags checked, which the call table already did.
        if flags & (MAP_PRIVATE | MAP_SHARED) == 0 {
            return -(ARMU_ERRNO_EINVAL as i64); // neither private nor shared
        }
        let shared = flags & MAP_SHARED != 0;
        // MAP_SHARED_VALIDATE refuses what it cannot honour: a flag the kernel does not know, and MAP_SYNC, which no file system here has.
        if flags & (MAP_PRIVATE | MAP_SHARED) == MAP_PRIVATE | MAP_SHARED {
            if file.is_none() {
                return -(ARMU_ERRNO_EINVAL as i64);
            }
            if flags & !MAP_KNOWN != 0 {
                return -(ARMU_ERRNO_EOPNOTSUPP as i64);
            }
        }
        let grows = flags & MAP_GROWSDOWN != 0;
        if len == 0 || (grows && shared) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if flags & MAP_HUGETLB != 0 {
            return self.map_hugetlb(addr, len, flags, file.is_some());
        }
        // A character device of the host maps as pages of the process that the host reads and writes between steps (device.rs).
        let device = file.as_ref().is_some_and(|f| self.is_mappable_device(f));
        if let Some(f) = &file {
            // A descriptor of a group's kind maps itself (calls/hooks.rs).
            if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
                return kind.mmap(self, f, addr, len, prot, flags, offset);
            }
            // Of the devices only /dev/zero maps: as memory of zeros, which is what a fresh anonymous mapping is.
            if f.pipe.is_some() || f.dir || (f.chr && f.rdev != crate::syscall::RDEV_ZERO && !device) {
                return -(ARMU_ERRNO_ENODEV as i64);
            }
            if f.status.get() & 3 == 1 {
                return -(ARMU_ERRNO_EACCES as i64); // a file opened to write only cannot be read into a mapping
            }
            if offset.checked_add(page_up(len)).is_none_or(|e| e > i64::MAX as u64) {
                return -(ARMU_ERRNO_EOVERFLOW as i64);
            }
            if shared && prot & 2 != 0 && f.status.get() & 3 != 2 {
                return -(ARMU_ERRNO_EACCES as i64); // a shared mapping that can be written needs a file that is open for reading and writing
            }
            // The kernel's answer to a private mapping of a device varies by driver, so the layer does not guess one.
            if device && !shared {
                return self.limit("mmap", "a private mapping of a device of the host", "");
            }
        }
        // No address space holds more. What the process may hold is not asked here: a kernel grants a mapping its memory cannot back (linux.h).
        if len > USER_SPACE {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let len = page_up(len);
        if !identity_state::address_space(self, len) {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        // A kernel refuses a mapping while the process has more than its limit of them; a fixed one may cut those it replaces.
        if self.vm.len() > MAPPINGS_MOST {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        // A shared mapping of a regular file is the file itself, which a shared object holds (shared_file.rs). Where there is none for it, a mapping
        // is a copy: one that can be written stops the run, and so does a write to the file while the copy lives (write_stales).
        let key = file.as_ref().filter(|_| shared && !contents && !device).and_then(|f| shared_file::key(f));
        let written = shared && prot & 2 != 0 && !device && file.as_ref().is_some_and(|f| !f.chr);
        if written && key.is_none() {
            let unnamed = file.as_ref().is_some_and(|f| f.reopen && f.file_identity.is_some());
            return self.limit("mmap", "a shared mapping of a file that can be written", if unnamed { "that the host does not name" } else { "" });
        }
        let fd_is_file = file.is_some();
        let file_is_zero = file.as_ref().is_some_and(|f| f.chr);
        // Of /dev/zero only a descriptor that is open for writing shares. Through any other the mapping is zero memory that can never be written.
        let read_only = shared && !device && file.as_ref().is_some_and(|f| f.chr && f.status.get() & 3 != 2);
        // A reservation (PROT_NONE, private, anonymous) is address space only: the pages are handed out when mprotect opens them (linux.h, "Memory
        // report").
        let reserve = prot & 7 == 0 && !fd_is_file && !shared && !contents;
        // A guard page or an arena to open later. The image of a library is none: its text and data stay where their accesses are fastest.
        let guards = reserve && flags & MAP_DENYWRITE == 0;
        if fd_is_file && self.filed.len() >= MAX_AREAS {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let path = file.as_ref().filter(|f| f.reopen).map(|f| f.path()).unwrap_or_default();
        // MAP_FIXED_NOREPLACE is MAP_FIXED that fails with EEXIST where a page is mapped, so that the mapping it makes replaces nothing. An address that is no
        // page is EINVAL first, as for MAP_FIXED.
        let fixed = flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0;
        if flags & MAP_FIXED_NOREPLACE != 0 && addr.is_multiple_of(PAGE) && addr.checked_add(len).is_some_and(|end| self.overlaps(addr, end)) {
            return -(ARMU_ERRNO_EEXIST as i64);
        }
        if let Some(f) = file.as_ref().filter(|_| device) {
            if let Err(r) = self.ask_mappable(f, offset, len, prot) {
                return r;
            }
        }
        // The first bytes of a file are read before anything is mapped: a host that does not have them at hand says so here ("fetch first",
        // host.h), where the call has changed nothing and can be made again. Any other failure is answered
        // after the placement.
        let replaces = fixed && addr.checked_add(len).is_some_and(|end| self.overlaps(addr, end));
        // The handle and the size of a shared object are asked before anything is mapped. Its pages are read at their first use, so the first one
        // alone is read here, and a host that has to fetch is asked for the whole mapping.
        let backing = match file.as_ref().zip(key) {
            Some((f, key)) => {
                let mut st = crate::host::ArmuHostStat::default();
                let hfd = f.handle();
                let r = if hfd < 0 { hfd } else { self.h.fstat(hfd, &mut st) };
                if r < 0 {
                    return r as i64;
                }
                match self.writing_handle(f, &key, prot & 2 != 0) {
                    Ok(handle) => Some((handle, key, st.size)),
                    Err(r) => return r,
                }
            }
            None => None,
        };
        // A private mapping is a copy of the file with what its shared mappings stored.
        if let Some(f) = file.as_ref().filter(|f| !shared && !f.chr) {
            let r = self.file_settle(f);
            if r < 0 {
                return r;
            }
        }
        let probe = if backing.is_some() { PAGE } else { len };
        let first = match file.as_ref().filter(|f| !f.chr).map(|f| self.read_first(f, probe, len, offset)) {
            Some(Err(r)) if r == crate::fetch::AGAIN as i64 => return r,
            other => other,
        };
        // Shared memory of no file is a shared object (shared.rs), which lies in the lazy areas whatever its size: a mapping of /dev/zero is one too.
        // At a fixed address inside the direct region it is the process's own memory, which a fork cannot share.
        let object = shared && !contents && !device && !read_only && file.as_ref().is_none_or(|_| file_is_zero || backing.is_some());
        // A mapping of a file that can be written has to share it: it cannot at a fixed address inside the direct region, which the page map cannot
        // overlap, or without room among the lazy areas.
        if written && fixed && !addr.checked_add(len).is_some_and(|end| self.mem.lazy_range(addr, end)) {
            return self.limit("mmap", "a shared mapping of a file that can be written", "at a fixed address inside the direct region");
        }
        if written && !fixed && self.mem.lazy_gap(len).is_none() {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let hint = if fixed { None } else { self.hinted(addr, len, object || guards || grows || (file.is_none() && len >= LAZY_MIN), reserve) };
        let (addr, fixed) = hint.map_or((addr, fixed), |at| (at, true));
        let prefer_direct = self.h.state().direct_mmap.get()
            && addr == 0
            && !shared
            && prot == u64::from(PROT_READ | PROT_WRITE)
            && flags & MAP_NORESERVE == 0
            && !contents
            && !self.mem.recording()
            && !self.mem.framed();
        let at = if fixed && addr.checked_add(len).is_some_and(|end| self.mem.lazy_range(addr, end)) {
            if !addr.is_multiple_of(PAGE) {
                return -(ARMU_ERRNO_EINVAL as i64);
            }
            // What was there goes, and the pages read as zeros.
            if self.sys_munmap(addr, len) != 0 || !self.mem.lazy_map(addr, addr + len) {
                return -(ARMU_ERRNO_ENOMEM as i64);
            }
            addr
        } else if !fixed && grows {
            match self.place_growing(len) {
                Some(at) => at,
                None => return -(ARMU_ERRNO_ENOMEM as i64),
            }
        // Such a reservation is lazy whatever its size: there its pages have the protection they are given.
        } else if !fixed && (((object || guards) && self.mem.lazy_gap(len).is_some()) || (file.is_none() && len >= LAZY_MIN && !prefer_direct)) {
            match self.place_lazy(len) {
                Some(at) => at,
                None => return -(ARMU_ERRNO_ENOMEM as i64),
            }
        } else {
            match self.place(addr, len, fixed, reserve) {
                Ok(at) => at,
                // A mapping that finds no room or no pages in the direct region is lazy: its pages are asked for one by one. A shared one of a file
                // or a device too: no other process has its pages (a fork of its holder stops the run), so it is the process's own memory.
                Err(r) if r == -(ARMU_ERRNO_ENOMEM as i64) && !fixed && self.stopped.is_none() => match self.place_lazy(len) {
                    Some(at) => at,
                    None => return r,
                },
                Err(r) => return r,
            }
        };
        if at < self.mem.lazy_lo() {
            self.core.invalidate(at, len);
        }
        // The new mapping is filled whatever its protection, which it gets below.
        self.mem.unguard(at, at + len);
        // A private copy of a file in a lazy area ends where the file does: an access to a page past it is SIGBUS.
        let held = if shared || contents || device || at < self.mem.lazy_lo() { None } else { self.held_of(file.as_deref(), offset) };
        if let Some(first) = first.filter(|first| backing.is_none() || at < self.mem.lazy_lo() || first.is_err()) {
            #[cfg(feature = "aarch32")]
            self.mem.protect(at, at + len, 2);
            let r = match first {
                Ok(first) => self.read_into(first, at, len, offset),
                Err(r) => r,
            };
            if r < 0 {
                self.sys_munmap(at, len);
                // A fetch after replacing a mapping cannot restart the call. The old mapping is already gone.
                if r == crate::fetch::AGAIN as i64 && replaces {
                    return self.stop(ARMU_STOP_HOST, "mmap: the host answered ARMU_HOST_FETCH_FIRST for a part of the file after its first bytes, when the mapping had replaced another (linux.h, \"Fetch\")");
                }
                // The copy of the file found no free page: the mapping fails, and the process goes on.
                return if self.mem.take_short() { -(ARMU_ERRNO_ENOMEM as i64) } else { r };
            }
        }
        if let Some(held) = held.filter(|&held| held < len) {
            self.mem.guard_beyond(at + held, at + len);
        }
        let of_file = backing.is_some() && at >= self.mem.lazy_lo();
        let read_only = read_only || (of_file && file.as_ref().is_some_and(|f| f.status.get() & 3 != 2));
        let object = (object && at >= self.mem.lazy_lo()).then(|| {
            let shared_object = match backing {
                Some((handle, key, size)) => match shared_file::object_of(self.h, &key) {
                    Some(o) => {
                        o.offer(&handle);
                        o
                    }
                    None => {
                        let o = Object::of_file(self.h, self.size, Backing::new(handle, size, key));
                        self.h.state().files.borrow_mut().insert(key, std::rc::Rc::downgrade(&o));
                        o
                    }
                },
                None => Object::new(self.h, self.size, len),
            };
            ObjectAt { object: shared_object, offset: if fd_is_file { offset } else { 0 } }
        });
        if let Some(o) = &object {
            self.mem.share(at, at + len, o.clone(), prot as u8 & PROT_EXEC != 0, !read_only);
        }
        if shared && object.is_none() {
            if prot & 2 != 0 { &mut self.shared } else { &mut self.shared_ro }.push((at, at + len));
            // A mapping of /dev/zero that shares no object is zero memory, which no write to a file shows in.
            if let Some(f) = file.as_ref().filter(|f| f.reopen && !device && !f.chr) {
                // Settled here, so that a later open for O_TRUNC finds it by the path without links. A name that leads nowhere stays.
                if let Some(name) = f.name.as_ref() {
                    let _ = self.settle_name(name);
                }
                self.h.state().shared_maps.borrow_mut().add(f, self.pid, at, at + len);
            }
        }
        #[cfg(feature = "aarch32")]
        self.mem.protect(at, at + len, prot as u8 & 7);
        if fd_is_file && !file_is_zero && !of_file {
            self.filed.push((at, at + len));
        }
        let name: Option<std::rc::Rc<[u8]>> =
            if path.is_empty() || (object.is_some() && !of_file) { None } else { Some(std::rc::Rc::from(path.as_slice())) };
        let dev = file.as_ref().filter(|_| device).map(|f| crate::report::DevMap {
            rdev: f.rdev,
            ino: f.ino,
            granted: (prot & 7) as u8,
            writable: f.status.get() & 3 == 2,
        });
        let offset = if fd_is_file && (object.is_none() || of_file) { offset } else { 0 };
        self.mem.guard(at, at + len, (prot & 7) as u8);
        self.vm.map(at, at + len, Seg { end: 0, prot: (prot & 7) as u8, shared, offset, name, dev, object, read_only, grows, past_end: None });
        at as i64
    }

    // len > 0. The mapping lies where the lazy areas lie, since the page map of the engine cannot overlap the direct region: a fixed address there stops
    // the run, naming `of`. read_only: PROT_WRITE can never be added.
    pub(crate) fn map_object(&mut self, addr: u64, len: u64, prot: u64, flags: u64, object: ObjectAt, read_only: bool, of: &str) -> i64 {
        let nomem = -(ARMU_ERRNO_ENOMEM as i64);
        if len > USER_SPACE {
            return nomem;
        }
        let len = page_up(len);
        if !identity_state::address_space(self, len) || self.vm.len() > MAPPINGS_MOST {
            return nomem;
        }
        if flags & MAP_FIXED_NOREPLACE != 0 && addr.is_multiple_of(PAGE) && addr.checked_add(len).is_some_and(|end| self.overlaps(addr, end)) {
            return -(ARMU_ERRNO_EEXIST as i64);
        }
        let at = if flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0 {
            if !addr.is_multiple_of(PAGE) {
                return -(ARMU_ERRNO_EINVAL as i64);
            }
            let Some(end) = addr.checked_add(len) else { return nomem };
            if !self.mem.lazy_range(addr, end) {
                return self.limit("mmap", "a shared mapping at a fixed address inside the direct region", of);
            }
            if self.sys_munmap(addr, len) != 0 || !self.mem.lazy_map(addr, end) {
                return nomem;
            }
            addr
        } else {
            let hint = self.hinted(addr, len, true, false).filter(|&at| self.mem.lazy_map(at, at + len));
            match hint.or_else(|| self.place_lazy(len)) {
                Some(at) => at,
                None => return nomem,
            }
        };
        let prot = (prot & 7) as u8;
        self.mem.guard(at, at + len, prot);
        self.mem.share(at, at + len, object.clone(), prot & PROT_EXEC != 0, !read_only);
        #[cfg(feature = "aarch32")]
        self.mem.protect(at, at + len, prot);
        let offset = object.offset;
        self.vm.map(
            at,
            at + len,
            Seg { end: 0, prot, shared: true, offset, name: None, dev: None, object: Some(object), read_only, grows: false, past_end: None },
        );
        at as i64
    }

    // A new lazy area of len bytes, the highest that keeps the guard gap below every mapping that grows down.
    fn place_lazy(&mut self, len: u64) -> Option<u64> {
        let mut limit = u64::MAX;
        loop {
            let at = self.mem.lazy_gap_below(len, limit)?;
            let end = at + len;
            match self.vm.above(end - 1).filter(|(start, s)| s.grows && start - end < GUARD_GAP) {
                Some((start, _)) => limit = start.checked_sub(GUARD_GAP)?,
                None => return self.mem.lazy_map(at, end).then_some(at),
            }
        }
    }

    // A lazy area for a mapping that grows down: far from the others, which are placed from the top, so that what it grows into stays free.
    fn place_growing(&mut self, len: u64) -> Option<u64> {
        let middle = (self.mem.lazy_lo() / 2 + (1 << 46)) & !(GROW_ROOM - 1);
        let free = (0..64).find_map(|i| {
            let end = middle.checked_sub(i * GROW_ROOM)?;
            let at = end.checked_sub(len)?;
            let from = at.checked_sub(GROW_ROOM)?;
            (self.mem.lazy_range(from, end) && self.mem.lazy_vacant(from, end)).then_some(at)
        });
        free.filter(|&at| self.mem.lazy_map(at, at + len)).or_else(|| self.place_lazy(len))
    }

    // Moves the start of the mapping that grows down above addr to the page of addr, within the limit of the stack and the guard gap. False when
    // it cannot.
    pub(crate) fn grow_down(&mut self, addr: u64) -> bool {
        let page = addr & !(PAGE - 1);
        if page < self.mem.lazy_lo() || self.vm.holds(addr) {
            return false;
        }
        let Some((start, seg)) = self.vm.above(addr).filter(|(_, s)| s.grows && s.name.is_none() && s.object.is_none()) else { return false };
        let seg = seg.clone();
        let near = self.vm.below(page).is_some_and(|s| !s.grows && s.prot & 7 != 0 && page.saturating_sub(s.end) < GUARD_GAP);
        // RLIMIT_STACK measures the mapping that grows, not those a protection split from it above.
        let size = seg.end - page;
        if near || size > identity_state::stack(self) || !identity_state::address_space(self, start - page) || !self.mem.lazy_map(page, start) {
            return false;
        }
        let prot = seg.prot;
        self.vm.map(page, start, seg);
        self.mem.guard(page, start, prot);
        true
    }

    // The place a hint names for len bytes: its page, not below the lowest address, when the range is free where a mapping of this kind may lie. A
    // large one (anonymous, LAZY_MIN or more) lies among the lazy areas only, and none lies within the guard gap below a mapping that grows down.
    // None leaves the choice to the layer, as a kernel ignores a taken hint.
    fn hinted(&self, addr: u64, len: u64, large: bool, reserve: bool) -> Option<u64> {
        let page = addr & !(PAGE - 1);
        if page == 0 {
            return None;
        }
        let at = page.max(self.lo());
        let end = at.checked_add(len)?;
        let lazy = self.mem.lazy_range(at, end) && self.mem.lazy_vacant(at, end);
        // place takes nothing between the start of the image and the break, a gap between two segments included.
        let outside = end <= self.image.lo || at >= page_up(self.brk);
        let direct = !large && end <= self.stack_lo && outside && !self.overlaps(at, end) && (reserve || self.mem.free_bytes() >= len);
        let guarded = self.vm.above(end - 1).is_some_and(|(start, s)| s.grows && start - end < GUARD_GAP);
        ((lazy || direct) && !guarded).then_some(at)
    }

    // MAP_HUGETLB answers as a kernel on which no huge page is reserved (the default, and what a program such as PHP's opcache meets before it falls back
    // to ordinary pages): ENOMEM for what the kernel could map, EINVAL for what it never could. The sizes are the ones of an arm64 kernel with 4 KiB pages.
    // With MAP_NORESERVE a kernel maps and a touch of the area is SIGBUS: the layer answers ENOMEM there too.
    fn map_hugetlb(&mut self, addr: u64, len: u64, flags: u64, file: bool) -> i64 {
        let einval = -(ARMU_ERRNO_EINVAL as i64);
        // A file of the process is no file of huge pages.
        let shift = match (flags >> MAP_HUGE_SHIFT) & 0x3f {
            0 => 21,
            s @ (16 | 21 | 25 | 30) => s,
            _ => return einval,
        };
        let size = 1u64 << shift;
        if file || len.checked_add(size - 1).is_none() || (flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0 && !addr.is_multiple_of(size)) {
            return einval;
        }
        -(ARMU_ERRNO_ENOMEM as i64)
    }

    // Whether the process holds a shared mapping that can be written and is still mapped: a forked child would have to see the writes of its parent to
    // it. One that cannot be written (anonymous memory read through a shared mapping) is copied like any other memory.
    pub(crate) fn shares_memory(&self) -> bool {
        self.shared.iter().any(|(lo, hi)| self.mapped(lo, hi))
    }

    // Finds or claims [at, at + len) for an area of the direct region and takes its pages, zeroed, unless it is a reservation. With fixed the area goes at addr: over pages of
    // the brk heap, or over any part of the mmap range, replacing what was there. Otherwise first fit from the top: the gap below the stack, then
    // the gaps between the areas, then the gap above the break. ENOMEM when no gap or not enough free pages are left, or the process has MAX_AREAS areas.
    pub(crate) fn place(&mut self, addr: u64, len: u64, fixed: bool, reserve: bool) -> Result<u64, i64> {
        if fixed {
            if !addr.is_multiple_of(PAGE) {
                return Err(-(ARMU_ERRNO_EINVAL as i64));
            }
            if addr < self.lo() {
                return Err(-(ARMU_ERRNO_EPERM as i64)); // Linux: below mmap_min_addr
            }
            // Wraps past 2^64, or ends above every user address.
            let Some(end) = addr.checked_add(len).filter(|&e| e <= TASK_SIZE) else { return Err(-(ARMU_ERRNO_ENOMEM as i64)) };
            // A kernel maps any range of its address space. The layer has two places for memory, and an errno here would be an answer no kernel
            // gives: the range reaches out of the direct region, and is not wholly where lazy areas can be (sys_mmap took that one).
            if end > GUEST_LO + self.size {
                return Err(self.limit(
                    "mmap",
                    "at a fixed address outside the direct region and the lazy areas",
                    &format!("MAP_FIXED at [0x{:x}, 0x{:x})", addr, end),
                ));
            }
            let brk_end = page_up(self.brk);
            let in_heap = addr >= self.brk_lo && end <= brk_end;
            // The pages below the image are free until it starts: a kernel maps them above mmap_min_addr.
            let below_image = end <= self.image.lo;
            if !in_heap && !below_image && (addr < brk_end || end > self.stack_lo) {
                return Err(self.limit("mmap", "over the image or the stack", &format!("MAP_FIXED at [0x{:x}, 0x{:x})", addr, end)));
            }
            if in_heap {
                // The pages are the heap's: they stay taken, and read as zeros. A page that already does is not written (a host holds a page it is written).
                if self.mem.wipe_taken(addr, len).is_none() {
                    return Err(-(ARMU_ERRNO_ENOMEM as i64));
                }
                return Ok(addr);
            }
            let r = self.sys_munmap(addr, len);
            if r != 0 {
                return Err(r);
            }
            if !self.claim(addr, end) {
                return Err(-(ARMU_ERRNO_ENOMEM as i64));
            }
            if !reserve && !self.mem.take(addr, len) {
                self.maps = cut(&self.maps, addr, end);
                return Err(-(ARMU_ERRNO_ENOMEM as i64));
            }
            return Ok(addr);
        }
        if !reserve && self.mem.free_bytes() < len {
            return Err(-(ARMU_ERRNO_ENOMEM as i64));
        }
        let Some(hi) = self.gap(len) else { return Err(-(ARMU_ERRNO_ENOMEM as i64)) };
        if !self.claim(hi - len, hi) {
            return Err(-(ARMU_ERRNO_ENOMEM as i64));
        }
        if !reserve && !self.mem.take(hi - len, len) {
            self.maps = cut(&self.maps, hi - len, hi);
            return Err(-(ARMU_ERRNO_ENOMEM as i64));
        }
        Ok(hi - len)
    }

    // The end of the gap where place puts len bytes that have no fixed address: first fit from the top.
    fn gap(&self, len: u64) -> Option<u64> {
        let mut hi = self.stack_lo;
        let mut at = self.maps.len();
        loop {
            let floor = if at > 0 { self.maps.get(at - 1).map_or(0, |m| m.1).max(page_up(self.brk)) } else { page_up(self.brk) };
            if hi >= floor && hi - floor >= len {
                return Some(hi);
            }
            if at == 0 {
                return None;
            }
            at -= 1;
            hi = self.maps.get(at).map_or(0, |m| m.0);
        }
    }

    // What brk, mmap, mprotect and mremap may take of the direct region, named before the call runs (fetch.rs): the pages a lazy area borrows
    // there move, with their contents, to other pages of the block (GuestMem::take).
    pub(crate) fn name_takes(&self, nr: &str, a: &[u64; 6]) {
        let below = |p: &Proc, addr: u64| addr < p.mem.lazy_lo();
        match nr {
            "brk" if a[0] > self.brk => self.mem.name_lent(page_up(self.brk), page_up(a[0]).saturating_sub(page_up(self.brk))),
            "mmap" => {
                let (len, fixed) = (page_up(a[1].min(USER_SPACE)), a[3] & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0);
                let reserve = a[2] & 7 == 0 && a[3] & (MAP_SHARED | MAP_ANONYMOUS) == MAP_ANONYMOUS;
                if fixed && below(self, a[0]) {
                    self.mem.name_lent(a[0], len);
                } else if !fixed
                    && !reserve
                    && (a[3] & (MAP_SHARED | MAP_ANONYMOUS) != MAP_SHARED | MAP_ANONYMOUS || self.mem.lazy_gap(len).is_none())
                    && (len < LAZY_MIN || a[3] & MAP_ANONYMOUS == 0)
                {
                    let at = self.hinted(a[0], len, false, false).or_else(|| self.gap(len).map(|hi| hi - len));
                    if let Some(at) = at.filter(|&at| below(self, at)) {
                        self.mem.name_lent(at, len);
                    }
                }
            }
            "mprotect" if a[2] & 7 != 0 && below(self, a[0]) => self.mem.name_lent(a[0], page_up(a[1].min(USER_SPACE))),
            "mremap" if below(self, a[0]) => {
                let (old, new) = (page_up(a[1].min(USER_SPACE)), page_up(a[2].min(USER_SPACE)));
                if new > old {
                    self.mem.name_lent(a[0].saturating_add(old), new - old);
                    if new < LAZY_MIN {
                        if let Some(hi) = self.gap(new) {
                            self.mem.name_lent(hi - new, new);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Adds [lo, hi), which no area overlaps, to the areas of the direct region. An area that touches another is one with it: the areas say where
    // the process has address space, and what tells two mappings apart is in Vm. A kernel holds neighbours that agree as one mapping too, so a
    // program that maps page after page has one area, and a search of the areas stays short. False, and nothing changed, when the area would be
    // one more than MAX_AREAS (guest.rs: the count a kernel allows).
    fn claim(&mut self, lo: u64, hi: u64) -> bool {
        let at = self.maps.partition_point(|m| m.0 < lo);
        let below = at.checked_sub(1).filter(|&i| self.maps.get(i).is_some_and(|m| m.1 == lo));
        let above = self.maps.get(at).is_some_and(|m| m.0 == hi);
        if below.is_none() && !above && self.maps.len() >= MAX_AREAS {
            return false;
        }
        let end = if above { self.maps.remove(at).1 } else { hi };
        match below.and_then(|i| self.maps.get_mut(i)) {
            Some(m) => m.1 = end,
            None => self.maps.insert(at, (lo, end)),
        }
        true
    }

    // The end of the areas of the direct region that hold addr and follow it without a gap: addr itself when no area holds it. The areas are sorted
    // and disjoint, so the search is binary.
    fn area_reach(&self, addr: u64) -> u64 {
        let mut reach = addr;
        while let Some(m) = self.maps.get(self.maps.partition_point(|m| m.1 <= reach)).filter(|m| m.0 <= reach) {
            reach = m.1;
        }
        reach
    }

    // Forget both mapping metadata and execution permissions.
    fn forget(&mut self, addr: u64, end: u64) {
        for list in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork] {
            list.cut(addr, end);
        }
        self.h.state().shared_maps.borrow_mut().cut(self.pid, addr, end);
        #[cfg(feature = "aarch32")]
        self.mem.protect(addr, end, 0);
        self.vm.cut(addr, end);
        self.mem.unguard(addr, end);
    }
    fn grown(&mut self, end: u64, grown: u64) {
        for list in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork] {
            // One range with the one it grows, which push joins: a range per growth would let a guest that grows a page at a time fill the list.
            if list.overlaps(end - 1, end) {
                list.push((end, grown));
            }
        }
    }

    // The parts of each list of this file inside [addr, end), as ranges at `to`: what goes with a mapping that mremap moves there. The order is
    // that of the lists in `moved`.
    fn carried(&self, addr: u64, end: u64, to: u64) -> [Vec<(u64, u64)>; 5] {
        [&self.shared, &self.shared_ro, &self.filed, &self.dontfork, &self.wipefork]
            .map(|list| list.within(addr, end).map(|(lo, hi)| (lo.max(addr) - addr + to, hi.min(end) - addr + to)).collect())
    }
    fn moved(&mut self, carried: [Vec<(u64, u64)>; 5]) {
        for (list, more) in [&mut self.shared, &mut self.shared_ro, &mut self.filed, &mut self.dontfork, &mut self.wipefork].into_iter().zip(carried)
        {
            list.extend(more);
        }
    }

    // How many bytes from offset on, in whole pages, the regular file f holds. None for no regular file, or a host that does not say.
    fn held_of(&self, f: Option<&crate::File>, offset: u64) -> Option<u64> {
        let f = f.filter(|f| !f.chr)?;
        let mut st = crate::host::ArmuHostStat::default();
        let hfd = f.handle();
        (hfd >= 0 && self.h.fstat(hfd, &mut st) >= 0).then(|| page_up(st.size).saturating_sub(offset))
    }

    // The first piece of the len bytes of the file at offset, read through the host position of the file before the mapping exists: the
    // piece, the host fd and the position to go back to. Err is the negated errno, or AGAIN (fetch.rs) for a host that has to fetch the
    // contents, with the position back where it was and the whole range named as what the call wants.
    fn read_first(&mut self, f: &crate::File, len: u64, needed: u64, offset: u64) -> Result<FirstPiece, i64> {
        // After a restore the file opens again here; the number it had belongs to the old host.
        let hfd = f.handle();
        if hfd < 0 {
            return Err(hfd as i64);
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(was);
        }
        let r = self.h.seek(hfd, offset as i64, ARMU_HOST_SEEK_SET);
        let mut chunk = vec![0u8; len.min(1 << 20) as usize];
        let got = if r < 0 || chunk.is_empty() { r.min(0) } else { self.h.read(hfd, &mut chunk) as i64 };
        if got == crate::fetch::AGAIN as i64 {
            self.h.state().source.fetch.file_range(offset, needed, None);
        }
        // The position goes back at once: the call may still fail before it maps.
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return Err(self.stop(ARMU_STOP_HOST, "mmap: the host did not move the file back to its position"));
        }
        if got < 0 {
            return Err(got);
        }
        Ok(FirstPiece { hfd, was, chunk, got: got as usize })
    }
    // Copies len bytes of the file from offset into guest memory at addr, up to the end of the file, going on from the first piece; the
    // host position of the file goes back where it was (as pread64 does). Err is the negated errno.
    fn read_into(&mut self, first: FirstPiece, addr: u64, len: u64, offset: u64) -> i64 {
        let FirstPiece { hfd, was, mut chunk, mut got } = first;
        // A file longer than the first piece is read on from where that piece ended.
        let more = got > 0 && (got as u64) < len;
        let mut r = if more { self.h.seek(hfd, (offset as i64).saturating_add(got as i64), ARMU_HOST_SEEK_SET).min(0) } else { 0 };
        let mut done = 0u64;
        while got > 0 && r >= 0 {
            if self.put(addr + done, chunk.get(..got).unwrap_or_default()).is_none() {
                r = -(ARMU_ERRNO_EFAULT as i64);
                break;
            }
            done += got as u64;
            if done >= len || !more {
                break;
            }
            let want = (len - done).min(chunk.len() as u64) as usize;
            let next = self.h.read(hfd, chunk.get_mut(..want).unwrap_or_default());
            if next <= 0 {
                if next == crate::fetch::AGAIN {
                    self.h.state().source.fetch.file_range(offset, len, None);
                }
                r = next as i64;
                break;
            }
            got = next as usize;
        }
        if more && self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return self.stop(ARMU_STOP_HOST, "mmap: the host did not move the file back to its position");
        }
        r.min(0)
    }

    // Whether every page of [addr, end) belongs to the image, the heap, an mmap area or the stack, or to the lazy areas.
    pub(crate) fn mapped(&self, addr: u64, end: u64) -> bool {
        if addr >= self.mem.lazy_lo() {
            return crate::arm_only!(self.mem.lazy_range(addr, end), true) && self.mem.lazy_covers(addr, end);
        }
        // In address order: the image with the heap, the areas, the stack. One pass, so the cost does not grow with the number of areas.
        let (heap_end, top) = (page_up(self.brk), GUEST_LO + self.size);
        let mut reach = crate::abi!(self, self.image_reach(addr), addr);
        if crate::abi!(self, page_up(self.brk_lo), self.image.lo) <= reach && reach < heap_end {
            reach = heap_end;
        }
        reach = self.area_reach(reach);
        if self.stack_lo <= reach && reach < top {
            reach = top;
        }
        reach >= end
    }

    // The mapped parts of a range [addr, end) that is not mapped whole, in address order.
    fn mapped_parts(&self, addr: u64, end: u64) -> Ranges {
        let mut parts = Ranges::default();
        let whole = [(page_up(self.brk_lo), page_up(self.brk)), (self.stack_lo, GUEST_LO + self.size)];
        parts.extend(self.vm.slice(addr, end).into_iter().map(|(lo, hi, _)| (lo, hi)));
        parts.extend(whole.map(|(lo, hi)| (lo.max(addr), hi.min(end))));
        parts
    }

    // Whether a page of [addr, end) belongs to the image, the heap, an mmap area or the stack, or to the lazy areas.
    pub(crate) fn overlaps(&self, addr: u64, end: u64) -> bool {
        if addr >= self.mem.lazy_lo() {
            return self.mem.lazy_range(addr, end) && !self.mem.lazy_vacant(addr, end);
        }
        let top = GUEST_LO + self.size;
        let ranges = [(self.image.lo, page_up(self.brk)), (self.stack_lo, top)];
        crate::abi!(self, self.arm_overlaps(addr, end, top), ranges.iter().any(|r| r.0 < end && addr < r.1))
            || self.maps.get(self.maps.partition_point(|m| m.1 <= addr)).is_some_and(|m| m.0 < end)
    }

    pub(crate) fn sys_mprotect(&mut self, addr: u64, len: u64, prot: u64) -> i64 {
        let grows = prot & PROT_GROWSDOWN != 0;
        let prot = prot & !PROT_GROWSDOWN;
        if prot & !7 != 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if !addr.is_multiple_of(PAGE) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if len == 0 {
            return 0;
        }
        let Some((_, end)) = span(addr, len) else { return -(ARMU_ERRNO_ENOMEM as i64) };
        // With PROT_GROWSDOWN the range begins where the mapping that grows down does.
        let addr = match self.vm.first_in(addr, end).filter(|_| grows) {
            Some((start, s)) if s.grows => start,
            None if !grows => addr,
            // The main stack grows down too, and is no entry of vm.
            None if addr >= self.stack_lo && addr < GUEST_LO + self.size => self.stack_lo,
            None if !self.mapped(addr, addr + PAGE) => return -(ARMU_ERRNO_ENOMEM as i64),
            _ => return -(ARMU_ERRNO_EINVAL as i64),
        };
        // Over a range with a hole a kernel changes what is mapped before the hole, then answers ENOMEM.
        let whole = self.mapped(addr, end);
        let reach = if whole { end } else { self.mapped_parts(addr, end).iter().next().filter(|part| part.0 == addr).map_or(addr, |part| part.1) };
        if reach == addr {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let end = reach;
        // A device mapping can be written only as far as the descriptor and the host allowed when it was made.
        if prot & 2 != 0 {
            for (_, _, s) in self.vm.slice(addr, end) {
                if s.read_only {
                    return -(ARMU_ERRNO_EACCES as i64);
                }
                match s.dev {
                    Some(d) if !d.writable => return -(ARMU_ERRNO_EACCES as i64),
                    Some(d) if d.granted & 2 == 0 => {
                        return self.limit("mprotect", "PROT_WRITE over a device mapping that the host granted read-only", "")
                    }
                    _ => {}
                }
            }
        }
        // A protection that cuts a mapping makes more of them, and a process has at most MAPPINGS_MOST: a kernel answers ENOMEM to the call that
        // would pass its limit, and the layer keeps a record of each.
        let splits = self.vm.splits(addr, end, (prot & 7) as u8);
        if splits > 0 && self.vm.len() + splits > MAPPINGS_MOST {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        // Keep permissions unchanged until the whole range has backing.
        // Opening a reservation claims its pages now and may fail for lack of backing.
        if prot & 7 != 0 && !self.mem.lazy_range(addr, end) && !self.mem.take_open(addr, end - addr) {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        #[cfg(feature = "aarch32")]
        self.mem.protect(addr, end, prot as u8 & 7);
        self.vm.protect(addr, end, (prot & 7) as u8);
        self.mem.guard(addr, end, prot as u8 & 7);
        self.mem.share_exec(addr, end, prot as u8 & PROT_EXEC != 0);
        // What another process stored while the range could not be executed dropped no decoded code here.
        if prot as u8 & PROT_EXEC != 0 && self.mem.any_shared(addr, end) {
            self.core.invalidate(addr, end - addr);
        }
        if prot & 2 != 0 {
            if self.mem.files_in(addr, end).iter().any(|(o, ..)| o.file.as_ref().is_some_and(|b| b.appends())) {
                return self.limit("mprotect", "PROT_WRITE over a shared mapping of a file", "read through a descriptor that appends");
            }
            if self.holds_shared_file(addr, end) {
                return self.limit("mprotect", "PROT_WRITE over a shared mapping of a file", "");
            }
            let now: Vec<(u64, u64)> = self.shared_ro.within(addr, end).map(|(lo, hi)| (lo.max(addr), hi.min(end))).collect();
            self.shared_ro.cut(addr, end);
            self.shared.extend(now);
        }
        if whole {
            0
        } else {
            -(ARMU_ERRNO_ENOMEM as i64)
        }
    }

    // The bytes changed beside the cpu. Another process drops its own decoded code when it next runs.
    pub(crate) fn shared_bytes_changed(&mut self, object: &std::rc::Rc<Object>) {
        if self.mem.shows(object) {
            for (at, n) in self.mem.shared_code() {
                self.core.invalidate(at, n);
            }
        }
    }

    pub(crate) fn may_map_writably(&self, object: &std::rc::Rc<Object>) -> bool {
        let shows =
            |p: &Proc| p.vm.iter().any(|s| s.shared && !s.read_only && s.object.as_ref().is_some_and(|o| std::rc::Rc::ptr_eq(&o.object, object)));
        shows(self) || self.world.peers.iter().any(|p| shows(p)) || self.lent.iter().any(|p| shows(p))
    }

    // Writes what the mappings of files in [lo, hi) stored to the files: msync. 0, or the errno of the host, negated.
    pub(crate) fn settle_range(&mut self, lo: u64, hi: u64) -> i64 {
        for (object, first, end) in self.mem.files_in(lo, hi) {
            if let Err(e) = self.flush_pages(&object, first, end) {
                return e;
            }
        }
        0
    }

    // Whether the access of n bytes at addr is a first store to pages of files (guest/shared.rs): every page of it may be written.
    pub(crate) fn first_store(&mut self, addr: u64, n: u64) -> bool {
        let Some(end) = addr.checked_add(n.max(1)) else { return false };
        let (lo, hi) = (addr & !(PAGE - 1), page_up(end));
        self.mapped(lo, hi) && self.vm.slice(lo, hi).iter().all(|s| s.2.prot & PROT_WRITE != 0) && self.mem.first_store(addr, n)
    }

    // Whether [lo, hi) holds a shared mapping of a file.
    pub(crate) fn holds_shared_file(&self, lo: u64, hi: u64) -> bool {
        self.shared_ro.within(lo, hi).chain(self.shared.within(lo, hi)).any(|(a, b)| {
            let (a, b) = (a.max(lo), b.min(hi));
            a < b && self.filed.overlaps(a, b)
        })
    }

    // A write to a file that a shared mapping holds would not show in the mapping, which is a copy: the run stops there. The family of calls that
    // write is named by "write" (a kernel shows the write in the mapping).
    pub(crate) fn write_stales(&mut self, call: &str, f: &crate::File) -> bool {
        if f.reopen && self.h.state().shared_maps.borrow().holds_file(f) {
            self.limit(call, "a write to a file that a shared mapping holds", "");
            return true;
        }
        false
    }

    pub(crate) fn sys_munmap(&mut self, addr: u64, len: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) || len == 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        // A range that wraps past 2^64 or past the last page is no range: Linux answers EINVAL too.
        let Some((_, end)) = span(addr, len) else { return -(ARMU_ERRNO_EINVAL as i64) };
        if self.mem.lazy_range(addr, end) {
            let gone = self.mem.objects_in(addr, end);
            if !self.mem.lazy_unmap(addr, end) {
                return -(ARMU_ERRNO_ENOMEM as i64);
            }
            self.forget(addr, end);
            if !gone.is_empty() {
                let (pid, now) = (self.pid, self.h.clock(crate::host::ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000);
                let mut ipc = self.h.state().ipc.borrow_mut();
                ipc.stamp_segments(&gone, pid, now, false);
                ipc.sweep_segments();
            }
            return 0;
        }
        if (addr < page_up(self.brk) && (addr < self.lo() || end > self.image.lo)) || end > self.stack_lo {
            return self.limit("munmap", "outside the mmap areas", &format!("of [0x{:x}, 0x{:x})", addr, end));
        }
        // The areas that hold a page of the range: they are sorted and disjoint, so the two ends are found by binary search.
        let (first, last) = (self.maps.partition_point(|m| m.1 <= addr), self.maps.partition_point(|m| m.0 < end));
        let hit: Vec<(u64, u64)> = self.maps.get(first..last).unwrap_or_default().to_vec();
        // A range inside one area cuts it in two: one area more, which a process that has MAX_AREAS is refused, as by a kernel.
        if self.maps.len() >= MAX_AREAS && hit.first().is_some_and(|m| m.0 < addr && end < m.1) {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let mut kept = Vec::with_capacity(2);
        for &(lo, hi) in &hit {
            self.mem.give(lo.max(addr), hi.min(end) - lo.max(addr));
            if lo < addr {
                kept.push((lo, addr));
            }
            if hi > end {
                kept.push((end, hi));
            }
        }
        if !hit.is_empty() {
            self.maps.splice(first..last, kept);
        }
        self.forget(addr, end);
        0
    }

    // madvise. The advice that only tells the kernel what the program will do is taken and changes nothing. MADV_DONTNEED gives the pages back: private
    // memory of no file reads as zeros afterwards, and the pages of a lazy area are free again for whoever touches a page next. Shared anonymous memory keeps its contents, as the kernel's does (it is a file of its own). MADV_DONTFORK
    // and MADV_WIPEONFORK are kept for the next fork (snapshot). DONTNEED of pages of a file, of the program or of its interpreter stops the run: the
    // kernel would read the file again (the mapping is a copy made when mmap ran, and the layer keeps no descriptor of the file to read it with).
    pub(crate) fn sys_madvise(&mut self, addr: u64, len: u64, advice: u64) -> i64 {
        // Linux knows the values 0 to 4 and 8 to 24 here; the others are EINVAL.
        if !matches!(advice, 0..=4 | 8..=24) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if !addr.is_multiple_of(PAGE) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        let Some((_, end)) = span(addr, len) else { return -(ARMU_ERRNO_EINVAL as i64) };
        if len == 0 {
            return 0;
        }
        // The advice of the reported release and MADV_POPULATE_READ and WRITE; every other number is EINVAL.
        if !matches!(advice, 0..=4 | 8..=23) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        // MADV_FREE and MADV_WIPEONFORK are for private memory of no file.
        if matches!(advice, 8 | 18) && self.mem.any_shared(addr, end) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        // Over a range with a hole a kernel takes the advice for every mapped part, then answers ENOMEM.
        if self.mapped(addr, end) {
            return self.advise(addr, end, advice);
        }
        let parts: Vec<(u64, u64)> = self.mapped_parts(addr, end).iter().collect();
        for (lo, hi) in parts {
            let r = self.advise(lo, hi, advice);
            if r != 0 {
                return r;
            }
        }
        -(ARMU_ERRNO_ENOMEM as i64)
    }

    // madvise of a mapped range [addr, end).
    fn advise(&mut self, addr: u64, end: u64, advice: u64) -> i64 {
        const MADV_DONTNEED: u64 = 4;
        const MADV_REMOVE: u64 = 9;
        // MADV_REMOVE zeroes shared objects, and the files of the ones that hold a file. It is EACCES for a mapping that can never be written and EINVAL
        // for any other memory, which the layer cannot punch.
        if advice == MADV_REMOVE {
            if self.vm.slice(addr, end).iter().any(|s| s.2.read_only) {
                return -(ARMU_ERRNO_EACCES as i64);
            }
            for (object, first, end) in self.mem.files_in(addr, end) {
                if let Err(e) = object.punch(first, end) {
                    return e;
                }
            }
            let zeroed = self.mem.share_zero(addr, end);
            // The bytes changed beside the cpu, and any view of them may be executed.
            for (at, n) in self.mem.shared_code() {
                self.core.invalidate(at, n);
            }
            return zeroed;
        }
        // MADV_POPULATE_READ and WRITE are EINVAL where the protection does not give the access, and cannot make a page that lies past its file or
        // object.
        if matches!(advice, 22 | 23) && !self.mem.protection_holds(addr, end, if advice == 22 { PROT_READ } else { PROT_WRITE }) {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if matches!(advice, 22 | 23) && (self.mem.share_bound(addr, end) < end || self.mem.beyond_page(addr, end - addr).is_some()) {
            return -(ARMU_ERRNO_EFAULT as i64);
        }
        // The advice about a fork is kept per range: the opposite advice takes the range out again. A kernel keeps it per mapping and refuses to
        // split one more when the process has as many as it may (guest.rs, MAX_AREAS).
        if matches!(advice, 10 | 11 | 18 | 19) && if advice < 18 { &self.dontfork } else { &self.wipefork }.len() >= MAX_AREAS {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        match advice {
            10 | 11 => {
                self.dontfork.cut(addr, end);
                if advice == 10 {
                    self.dontfork.push((addr, end));
                }
            }
            18 | 19 => {
                self.wipefork.cut(addr, end);
                if advice == 18 {
                    self.wipefork.push((addr, end));
                }
            }
            _ => {}
        }
        if advice == MADV_DONTNEED {
            if self.filed.overlaps(addr, end) {
                return self.limit("madvise", "MADV_DONTNEED of a mapping of a file, of the program or of its interpreter", "");
            }
            // The parts of the range that are not shared memory give their pages back.
            let lazy = addr >= self.mem.lazy_lo();
            let mut keep: Vec<(u64, u64)> = self.shared.within(addr, end).chain(self.shared_ro.within(addr, end)).collect();
            keep.sort_unstable();
            let mut at = addr;
            for (lo, hi) in keep.into_iter().chain(std::iter::once((end, end))) {
                let lo = lo.max(at).min(end);
                if lo > at {
                    if lazy {
                        self.mem.lazy_drop(at, lo);
                    } else {
                        if self.mem.wipe_taken(at, lo - at).is_none() {
                            return -(ARMU_ERRNO_ENOMEM as i64);
                        }
                        self.core.invalidate(at, lo - at);
                    }
                }
                at = at.max(hi.min(end));
            }
        }
        0
    }

    // mremap: shrinks in place, grows in place when the pages above are free, and otherwise moves with MREMAP_MAYMOVE. A lazy area stays one, and
    // moves without a copy: its pages get new addresses. An area of the direct region that moves goes where mmap would put a mapping of the new
    // size, and the pages of zeros are not copied.
    pub(crate) fn sys_mremap(&mut self, addr: u64, old: u64, new: u64, flags: u64, target: u64) -> i64 {
        if flags & !3 != 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if !self.takes("mremap", "flags", flags) {
            return 0;
        }
        if !addr.is_multiple_of(PAGE) || new == 0 {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        if old == 0 {
            return self.limit("mremap", "with an old size of 0", "");
        }
        if new > USER_SPACE {
            return -(ARMU_ERRNO_EINVAL as i64);
        }
        let (mut old, new) = (page_up(old), page_up(new));
        let fixed = flags & MREMAP_FIXED != 0;
        if fixed {
            let apart = |end: u64| addr.saturating_add(old) <= target || end <= addr;
            let fits = target.checked_add(new).filter(|&end| end <= USER_SPACE);
            if flags & MREMAP_MAYMOVE == 0 || !target.is_multiple_of(PAGE) || !fits.is_some_and(apart) {
                return -(ARMU_ERRNO_EINVAL as i64);
            }
        }
        let Some(mut end) = addr.checked_add(old) else { return -(ARMU_ERRNO_EFAULT as i64) };
        let lazy = addr >= self.mem.lazy_lo();
        // Every page of the old range must be in an mmap area. A kernel asks a call that does not grow it for the first page only.
        let held = if new <= old { addr + PAGE } else { end };
        if if lazy { !self.mem.lazy_covers(addr, held) } else { self.area_reach(addr) < held } {
            return -(ARMU_ERRNO_EFAULT as i64);
        }
        if fixed && (target >= self.mem.lazy_lo()) != lazy {
            return self.limit("mremap", "to a fixed address across the direct region and the lazy areas", "");
        }
        // A kernel grows one mapping, not a range that holds several. It moves several when their size stays, after a shrink has unmapped the tail.
        if (new > old && self.vm.slice(addr, end).len() > 1) || (fixed && new < old && self.vm.slice(addr, addr + new).len() > 1) {
            return -(ARMU_ERRNO_EFAULT as i64);
        }
        if new <= old {
            if new < old {
                let r = self.sys_munmap(addr + new, old - new);
                if r != 0 {
                    return r;
                }
                (old, end) = (new, addr + new);
            }
            if !fixed {
                return addr as i64;
            }
            // Where the range has a hole, a kernel leaves what the target holds: each mapped part moves by itself.
            if !self.mapped(addr, end) {
                for (lo, hi) in self.mapped_parts(addr, end).iter() {
                    let r = self.sys_mremap(lo, hi - lo, hi - lo, flags, target + (lo - addr));
                    if r < 0 {
                        return r;
                    }
                }
                return target as i64;
            }
        }
        if new > old && !identity_state::address_space(self, new - old) {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        let Some(grown) = addr.checked_add(new) else { return -(ARMU_ERRNO_ENOMEM as i64) };
        // The pages a mapping of a file grows by are the next pages of the file in a kernel. The layer copied the file when mmap ran and does not
        // keep the descriptor, so it has nothing to fill them with.
        if new > old && (self.filed.overlaps(end - 1, end) || self.vm.slice(end - 1, end).iter().any(|s| s.2.dev.is_some())) {
            return self.limit("mremap", "that grows a mapping of a file", "");
        }
        // The pages of a device are the host's, which the copy to a new address would not follow.
        if self.vm.slice(addr, end).iter().any(|s| s.2.dev.is_some()) {
            return self.limit("mremap", "that moves a mapping of a device", "");
        }
        if lazy {
            if !fixed && self.mem.lazy_range(end, grown) && self.mem.lazy_vacant(end, grown) && self.mem.lazy_map(end, grown) {
                self.mem.share_grow(end, grown);
                self.mem.guard_grown(end, grown);
                self.vm.extend(addr, end, grown);
                self.grown(end, grown);
                return addr as i64;
            }
            if flags & MREMAP_MAYMOVE == 0 {
                return -(ARMU_ERRNO_ENOMEM as i64);
            }
            if self.holds_shared_file(addr, end) {
                return self.limit("mremap", "of a shared mapping of a file that moves", "");
            }
            if self.vm.len() + MOVE_ROOM >= MAPPINGS_MOST {
                return -(ARMU_ERRNO_ENOMEM as i64);
            }
            // The new area is one more, and the unmap of the old range below must not be refused for cutting an area in two.
            if self.mem.lazy_split_refused(addr, end, 1) {
                return -(ARMU_ERRNO_ENOMEM as i64);
            }
            if fixed {
                let r = self.sys_munmap(target, new);
                if r != 0 {
                    return r;
                }
            }
            let Some(to) = (if fixed { self.mem.lazy_map(target, target + new).then_some(target) } else { self.place_lazy(new) }) else {
                return -(ARMU_ERRNO_ENOMEM as i64);
            };
            if !self.mem.lazy_move(addr, to, old) {
                return self.stop(ARMU_STOP_MEMORY, "mremap: the page map of the core has no memory for the pages that move");
            }
            self.mem.share_grow(to + old, to + new);
            self.mem.guard_grown(to + old, to + new);
            // The mapping keeps what the layer knows of it (shared, of a file, the advice about a fork) at its new address.
            let carried = self.carried(addr, end, to);
            self.vm.copy_to(addr, end, to);
            self.vm.extend(to, to + old, to + new);
            self.sys_munmap(addr, old);
            self.moved(carried);
            self.grown(to + old, to + new);
            return to as i64;
        }
        let above_free = grown <= self.stack_lo && self.maps.get(self.maps.partition_point(|m| m.1 <= end)).is_none_or(|m| m.0 >= grown);
        // A reservation takes nothing from the run, and neither does its growth.
        let reserved = !self.mem.any_taken(addr, old);
        if !fixed && above_free && (reserved || self.mem.take(end, grown - end)) {
            // The new pages touch the area they grow, so they are no area more.
            self.claim(end, grown);
            self.core.invalidate(end, grown - end);
            self.mem.guard_grown(end, grown);
            self.vm.extend(addr, end, grown);
            self.grown(end, grown);
            return addr as i64;
        }
        if flags & MREMAP_MAYMOVE == 0 {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        if self.holds_shared_file(addr, end) {
            return self.limit("mremap", "of a shared mapping of a file that moves", "");
        }
        if self.vm.len() + MOVE_ROOM >= MAPPINGS_MOST {
            return -(ARMU_ERRNO_ENOMEM as i64);
        }
        // An area of the new size, placed as mmap places one. The limit of the address space was asked above for what the call adds.
        let to = if fixed {
            match self.place(target, new, true, reserved) {
                Ok(to) => Some(to),
                Err(e) => return e,
            }
        } else {
            let direct = if new >= LAZY_MIN { None } else { self.place(0, new, false, reserved).ok() };
            direct.or_else(|| self.place_lazy(new))
        };
        let Some(to) = to else { return -(ARMU_ERRNO_ENOMEM as i64) };
        if to < self.mem.lazy_lo() {
            self.core.invalidate(to, new);
        }
        // The target reads as zeros, so a page of zeros is not copied: in a lazy area it then takes no memory.
        if self.mem.copy_taken(to, addr, old).is_none() {
            self.sys_munmap(to, new);
            return if self.mem.take_short() { -(ARMU_ERRNO_ENOMEM as i64) } else { -(ARMU_ERRNO_EFAULT as i64) };
        }
        self.mem.guard_copy(addr, end, to);
        self.mem.guard_grown(to + old, to + new);
        let carried = self.carried(addr, end, to);
        self.vm.copy_to(addr, end, to);
        self.vm.extend(to, to + old, to + new);
        self.sys_munmap(addr, old);
        self.moved(carried);
        self.grown(to + old, to + new);
        to as i64
    }
}

// The ranges of areas without [addr, end).
pub(crate) fn cut(areas: &[(u64, u64)], addr: u64, end: u64) -> Vec<(u64, u64)> {
    let mut kept = Vec::with_capacity(areas.len() + 1);
    for &(first, second) in areas {
        if second <= addr || first >= end {
            kept.push((first, second));
            continue;
        }
        if first < addr {
            kept.push((first, addr));
        }
        if second > end {
            kept.push((end, second));
        }
    }
    kept
}

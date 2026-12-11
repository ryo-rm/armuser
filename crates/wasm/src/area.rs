// The areas of the allocator of the plain module (plain.rs, "The areas"), without the memory: the caller gives the function that grows it, so
// that tests/areas.rs runs the same code on memory of a native process.
//
// An area hands out blocks of fixed sizes from a list of free blocks per size, and from the end of its filled part when the list is empty. A
// block is never split or joined: the size a caller gives back with the block names its list, so a block needs no header, a request costs a
// few instructions, and a freed block serves the next request of its size. What it costs is the room between a request and its size class
// (four classes to each doubling: a quarter at most) and that memory freed in one class serves no other. The code area, whose blocks are of
// the few sizes one engine configuration has and are large, keeps lists by the exact size instead.
// The memory an area grows into is zero (memory.grow, and nothing wrote it), and the filled part only ever grows, so a block from the end is
// zero without being written; a block from a list is cleared when zeros are asked for. Nothing here takes a lock: plain.rs calls it under its own
// ("Threads").
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_OK};

// The page of memory.grow.
pub const UNIT: usize = 65536;
// What an area grows by when it has no room left: at least this much. Small enough that the unused end of the last piece does not weigh on an
// instance of a few tens of MiB, large enough that the frames and the pieces of the other area rarely come between two blocks.
pub const PIECE: usize = 1 << 20;

const WORD: usize = core::mem::size_of::<usize>();
// Every block is aligned to this, the alignment the core expects of calloc.
const ALIGN: usize = 16;
const BINS: usize = 8 + 4 * (usize::BITS as usize - 7);
// The sizes the code area keeps exact lists for. One engine configuration has two (a page and a slab of chunks; mem.h says only that they are
// the blocks armu_code_cache_bytes counts), and a size beyond these takes its size class.
const EXACT: usize = 8;

/// The list and the size of the blocks that serve a request of n bytes: the multiples of 16 up to 128, then four sizes to each doubling.
/// None for a request no block can hold.
pub fn class(n: usize) -> Option<(usize, usize)> {
    let n = n.max(ALIGN);
    if n <= 128 {
        let k = n.div_ceil(ALIGN);
        return Some((k - 1, k * ALIGN));
    }
    if n > isize::MAX as usize {
        return None;
    }
    let lg = (usize::BITS - 1 - (n - 1).leading_zeros()) as usize; // 2^lg <= n - 1, and lg >= 7
    let shift = lg - 2;
    let q = (n - 1) >> shift; // 4 to 7
    Some((8 + (lg - 7) * 4 + (q - 4), (q + 1) << shift))
}

/// The size of the blocks of a list of `class`.
pub fn bin_size(bin: usize) -> usize {
    if bin < 8 {
        (bin + 1) * ALIGN
    } else {
        ((bin - 8) % 4 + 5) << ((bin - 8) / 4 + 5)
    }
}

// The request with the room an alignment above ALIGN needs: the block then holds the aligned address and, in the word before it, its own start.
fn padded(size: usize, align: usize) -> Option<(usize, bool)> {
    if align <= ALIGN {
        Some((size, false))
    } else {
        Some((size.checked_add(align)?.checked_add(ALIGN)?, true))
    }
}

pub struct Area {
    /// The end of the filled part of the piece in use.
    pub cur: usize,
    /// The end of that piece.
    pub end: usize,
    /// The blocks handed out and not given back.
    pub live: usize,
    /// How often the area grew the memory.
    pub grown: usize,
    // The heads of the lists of free blocks, as addresses (0: empty). A free block holds the address of the next one in its first word.
    bins: [usize; BINS],
    // The exact sizes (0: the entry is free) and the heads of their lists. An entry is never given up while a block of the area is alive, so a
    // size has its entry from its first block on or never: the block and its return agree on the list.
    exact: [[usize; 2]; EXACT],
    by_size: bool,
}

impl Area {
    const fn new(by_size: bool) -> Area {
        Area { cur: 0, end: 0, live: 0, grown: 0, bins: [0; BINS], exact: [[0; 2]; EXACT], by_size }
    }

    // The list of a request of n bytes and the size of its blocks: the address of the head. `claim` lets a size take a free exact entry.
    fn list(&mut self, n: usize, claim: bool) -> Option<(*mut usize, usize)> {
        if self.by_size {
            let size = n.max(ALIGN).checked_next_multiple_of(ALIGN)?;
            let mut free = None;
            for e in self.exact.iter_mut() {
                if e[0] == size {
                    return Some((&mut e[1], size));
                }
                if e[0] == 0 && free.is_none() {
                    free = Some(e);
                }
            }
            if let (true, Some(e)) = (claim, free) {
                e[0] = size;
                return Some((&mut e[1], size));
            }
        }
        let (bin, size) = class(n)?;
        Some((self.bins.get_mut(bin)?, size))
    }

    // A block of at least n bytes, or null. With `zeroed` it is zero up to n.
    unsafe fn alloc(&mut self, n: usize, zeroed: bool, grow: fn(usize) -> usize) -> *mut u8 {
        let Some((head, size)) = self.list(n, true) else { return core::ptr::null_mut() };
        if *head != 0 {
            let p = *head as *mut u8;
            *head = (p as *const usize).read();
            if zeroed {
                p.write_bytes(0, n);
            }
            self.live += 1;
            return p;
        }
        if self.end - self.cur < size {
            let Some(bytes) = size.max(PIECE).checked_next_multiple_of(UNIT) else { return core::ptr::null_mut() };
            let first = grow(bytes / UNIT);
            if first == usize::MAX {
                return core::ptr::null_mut();
            }
            let at = first * UNIT;
            // Memory that follows the piece continues it. Otherwise what is left of the piece is given up: less than one block of this size.
            if at != self.end {
                self.cur = at;
            }
            self.end = at + bytes;
            self.grown += 1;
        }
        let p = self.cur as *mut u8;
        self.cur += size;
        self.live += 1;
        p
    }

    // p is a block of alloc(n). With `wipe` it is written over with zeros, but for the word that links it.
    unsafe fn free(&mut self, p: *mut u8, n: usize, wipe: bool) {
        let Some((head, size)) = self.list(n, false) else { return };
        if wipe {
            p.write_bytes(0, size);
        }
        (p as *mut usize).write(*head);
        *head = p as usize;
        self.live = self.live.saturating_sub(1);
    }

    // Writes zeros over the free blocks of the size classes, but for the word that links them.
    unsafe fn wipe_free(&mut self) {
        for (bin, &head) in self.bins.iter().enumerate() {
            let size = bin_size(bin);
            let mut at = head;
            while at != 0 {
                let next = (at as *const usize).read();
                ((at + WORD) as *mut u8).write_bytes(0, size - WORD);
                at = next;
            }
        }
    }
}

// What the module allocates by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Fresh,    // nothing was allocated yet
    Standard, // the two paths of plain.rs: no reserve was asked for before the first block
    Reserved, // the areas, the kept one in its reserve
    Closed,   // the areas, after the close: the kept memory was ended, in this instance or in the one this one was restored from
}

/// The allocator of a module that may have a compact snapshot: its form, and the two areas.
pub struct Split {
    grow: fn(usize) -> usize,
    form: Form,
    pub kept: Area,
    pub code: Area,
    kept_end: usize,
}

impl Split {
    /// `grow` is memory.grow: pages of 64 KiB to the index of the first new page, or usize::MAX.
    pub const fn new(grow: fn(usize) -> usize) -> Split {
        Split { grow, form: Form::Fresh, kept: Area::new(false), code: Area::new(true), kept_end: 0 }
    }

    /// Whether the areas serve the module. Asked at every allocation: the first one of a module without a reserve fixes the standard paths.
    #[inline(always)]
    pub fn split(&mut self) -> bool {
        match self.form {
            Form::Reserved | Form::Closed => true,
            Form::Standard => false,
            Form::Fresh => {
                self.form = Form::Standard;
                false
            }
        }
    }

    /// plain.rs, compact_reserve.
    pub unsafe fn reserve(&mut self, bytes: usize) -> i32 {
        if self.form != Form::Fresh || bytes == 0 {
            return ARMU_ERR_ARG;
        }
        let Some(bytes) = bytes.checked_next_multiple_of(UNIT) else { return ARMU_ERR_NOMEM };
        let first = (self.grow)(bytes / UNIT);
        if first == usize::MAX {
            return ARMU_ERR_NOMEM;
        }
        self.kept.cur = first * UNIT;
        self.kept.end = self.kept.cur + bytes;
        self.form = Form::Reserved;
        ARMU_OK
    }

    /// plain.rs, kept_ready.
    pub unsafe fn ready(&self) -> i32 {
        match self.form {
            // The kept area grew the memory: it left its reserve, and is not one range any more.
            Form::Reserved if self.kept.grown != 0 => ARMU_ERR_NOMEM,
            Form::Reserved => ARMU_OK,
            _ => ARMU_ERR_ARG,
        }
    }

    /// plain.rs, kept_close.
    pub unsafe fn close(&mut self) -> i32 {
        let r = self.ready();
        if r != ARMU_OK {
            return r;
        }
        if self.code.live != 0 {
            return ARMU_ERR_BUSY;
        }
        // The restored instance has none of the memory of the code area, and this one goes on as its restore does.
        self.code = Area::new(true);
        self.kept.wipe_free();
        // What lies between the filled part and the boundary was never written and is still the area's; the rest of the reserve is given up.
        self.kept.end = self.kept.cur.next_multiple_of(UNIT);
        self.kept_end = self.kept.end;
        self.form = Form::Closed;
        ARMU_OK
    }

    /// plain.rs, kept_end.
    pub fn kept_end(&self) -> usize {
        self.kept_end
    }

    /// A block of the kept area for the layout, or null.
    #[inline]
    pub unsafe fn kept_alloc(&mut self, size: usize, align: usize, zeroed: bool) -> *mut u8 {
        let Some((n, over)) = padded(size, align) else { return core::ptr::null_mut() };
        let base = self.kept.alloc(n, zeroed, self.grow);
        if base.is_null() || !over {
            return base;
        }
        let p = (base as usize + ALIGN + align - 1) & !(align - 1);
        ((p - WORD) as *mut usize).write(base as usize);
        p as *mut u8
    }

    /// p is a block of kept_alloc with the same size and alignment.
    #[inline]
    pub unsafe fn kept_free(&mut self, p: *mut u8, size: usize, align: usize, wipe: bool) {
        let Some((n, over)) = padded(size, align) else { return };
        let base = if over { ((p as usize - WORD) as *const usize).read() as *mut u8 } else { p };
        self.kept.free(base, n, wipe);
    }

    /// Whether a block of kept_alloc(old, align) is also one of kept_alloc(new, align): it then grows or shrinks where it is.
    pub fn kept_fits(&self, old: usize, new: usize, align: usize) -> bool {
        align <= ALIGN && matches!((class(old), class(new)), (Some(a), Some(b)) if a.0 == b.0)
    }

    /// A zeroed block of the code area of n bytes, or null.
    pub unsafe fn code_alloc(&mut self, n: usize) -> *mut u8 {
        self.code.alloc(n, true, self.grow)
    }

    /// p is a block of code_alloc(n).
    pub unsafe fn code_free(&mut self, p: *mut u8, n: usize, wipe: bool) {
        self.code.free(p, n, wipe);
    }
}

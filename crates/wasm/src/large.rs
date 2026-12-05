// The large path of the allocator of the plain module (plain.rs, "Two paths"): blocks of whole pages of memory.grow, with a list of the blocks given back.
// The caller gives the function that grows the memory, so that a native test can run it on memory of its own (tests/large.rs).

pub const PAGE: usize = 65536;

pub struct Large {
    // The head of the list of free blocks, as an address (0: empty). A free block holds its size in bytes (a multiple of PAGE) in its first word and the
    // address of the next one in its second.
    free: usize,
    grow: fn(usize) -> usize,
}

unsafe fn word(base: usize, k: usize) -> *mut usize {
    (base + k * std::mem::size_of::<usize>()) as *mut usize
}

impl Large {
    pub const fn new(grow: fn(usize) -> usize) -> Large {
        Large { free: 0, grow }
    }

    // A block of at least `size` bytes, or null. With `zeroed` it is zero up to `size`.
    pub unsafe fn alloc(&mut self, size: usize, zeroed: bool) -> *mut u8 {
        let Some(span) = size.checked_add(PAGE - 1).map(|b| b & !(PAGE - 1)) else { return std::ptr::null_mut() };
        // The smallest free block that is big enough.
        let (mut best, mut best_prev, mut prev, mut at) = (0, 0, 0, self.free);
        while at != 0 {
            let have = *word(at, 0);
            if have >= span && (best == 0 || have < *word(best, 0)) {
                best = at;
                best_prev = prev;
            }
            prev = at;
            at = *word(at, 1);
        }
        if best == 0 {
            // New pages: zero by the specification, and all of them go to this block.
            let first = (self.grow)(span / PAGE);
            if first == usize::MAX {
                return std::ptr::null_mut();
            }
            return (first * PAGE) as *mut u8;
        }
        // Take the front of the block and leave the rest in the list as a free block of its own: free gives back only the span of the layout's size, so a remainder handed out with the block would be lost.
        let have = *word(best, 0);
        let next = *word(best, 1);
        let link = if have > span {
            let tail = best + span;
            *word(tail, 0) = have - span;
            *word(tail, 1) = next;
            tail
        } else {
            next
        };
        if best_prev == 0 {
            self.free = link;
        } else {
            *word(best_prev, 1) = link;
        }
        // Recycled: it was owned before, so it holds what that owner wrote.
        if zeroed {
            (best as *mut u8).write_bytes(0, size);
        }
        best as *mut u8
    }

    pub unsafe fn free(&mut self, p: *mut u8, size: usize) {
        let span = (size + PAGE - 1) & !(PAGE - 1);
        let at = p as usize;
        *word(at, 0) = span;
        *word(at, 1) = self.free;
        self.free = at;
    }
}

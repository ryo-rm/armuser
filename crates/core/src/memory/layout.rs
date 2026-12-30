#![forbid(unsafe_code)]

use super::*;

// The page map is a sorted list of extents in an immutable layout; every change builds a new layout and publishes it. A change that takes something away
// waits until every running cpu has loaded the new one (quiesce) before the caller may free the memory (read-copy update: McKenney and Slingwine, PDCS 1998).

// A run of mapped pages [lo, last] on the page path, backed by contiguous host memory.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Extent {
    pub lo: u64,
    pub last: u64,         // inclusive, so that a range may end at 2^64
    pub(crate) host: Span, // last - lo + 1 bytes
    pub own: Owner,        // whose the host memory is
    pub prot: u32,
}
impl Extent {
    pub const NONE: Extent = Extent { lo: 0, last: 0, host: Span::NONE, own: Owner::CALLER, prot: 0 };
}

// A decoded page of the page map. The table is sorted by page number (guest address >> 12).
#[derive(Clone, Copy)]
pub struct CodeEntry {
    pub page: u64,
    pub code: PageRef,
}

#[inline(always)]
pub(super) fn meet(alo: u64, alast: u64, blo: u64, blast: u64) -> bool {
    alo <= blast && blo <= alast
}

// What every published layout satisfies, and what the lookups below rely on: the direct region and the extents are whole pages, do not wrap, do not
// overlap, each has the host memory of its size, and the extents are sorted; a frame region has a pointer for each of its pages, grants
// reads and writes, and has no host memory as a whole. Checked in debug builds where a layout is published.
pub(super) fn well_formed(l: &Layout) -> bool {
    if (l.dlo | l.dsize) & (PAGE - 1) != 0 || l.dlo.checked_add(l.dsize).is_none() || (l.dsize == 0) != (l.dprot == 0) || l.dprot & !7 != 0 {
        return false;
    }
    if l.dframes.is_none() {
        if l.dhost.len() < l.dsize {
            return false;
        }
    } else if u64::try_from(l.dframes.len()).unwrap_or(u64::MAX) != l.dsize / PAGE || l.dhost.len() != 0 || l.dprot & FRAMES_PROT != FRAMES_PROT {
        return false;
    }
    // The executable ranges: only in a region without X, whole pages inside it, rising and apart (Layout::exec).
    let x = l.exec();
    if !x.len().is_multiple_of(2)
        || (!x.is_empty() && l.dprot & ARMU_PROT_X != 0)
        || x.iter().any(|&a| a & (PAGE - 1) != 0 || a < l.dlo || a - l.dlo > l.dsize)
        || x.iter().zip(x.iter().skip(1)).any(|(a, b)| a >= b)
    {
        return false;
    }
    let mut before: Option<&Extent> = None;
    for x in l.extents() {
        if x.lo & (PAGE - 1) != 0
            || x.last & (PAGE - 1) != PAGE - 1
            || x.lo > x.last
            || x.prot & !7 != 0
            || x.host.len() != (x.last - x.lo).wrapping_add(1)
        {
            return false;
        }
        if l.dsize != 0 && meet(x.lo, x.last, l.dlo, l.dlo + (l.dsize - 1)) {
            return false;
        }
        if before.is_some_and(|b| b.last >= x.lo) {
            return false;
        }
        before = Some(x);
    }
    true
}

pub(super) fn find_extent(l: &Layout, ea: u64) -> Option<&Extent> {
    let extents = l.extents();
    let (mut lo, mut hi) = (0, extents.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let extent = extents.get(mid)?;
        if ea < extent.lo {
            hi = mid;
        } else if ea > extent.last {
            lo = mid + 1;
        } else {
            return Some(extent);
        }
    }
    None
}

// The direct region or the extent that holds ea, as host memory from ea to the end of the segment.
pub(super) struct Seg<'a> {
    pub(super) host: Vol<'a>,
    pub(super) span: u64, // bytes from ea to the end of the segment, minus one
    pub(super) prot: u32,
    pub(super) pages: bool, // an extent of the page map
}

// Why an address has no segment.
#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Miss {
    Unmapped,
    NoFrame, // a page of the frame region whose pointer is null
}

// What a frame region grants: reads and writes of every page (frames_layout).
pub(super) const FRAMES_PROT: u32 = ARMU_PROT_R | ARMU_PROT_W;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transfer {
    Read,
    Write,
}

impl Transfer {
    pub(crate) fn permission(self) -> u32 {
        match self {
            Self::Read => ARMU_PROT_R,
            Self::Write => ARMU_PROT_W,
        }
    }
}

// The PAGE bytes of the page idx of the region of l: of the direct region, or the frame the page has at this moment. One load of the
// pointer: the answer is not asked twice for one decision, because a page may get its frame in between. Transfer::Write dirties the
// page (vmem.rs, Frames::frame_to_write).
pub(super) fn region_page(l: &Layout, idx: u64, transfer: Transfer) -> Result<Span, Miss> {
    if l.dframes.is_none() {
        return idx.checked_mul(PAGE).and_then(|off| l.dhost.sub(off, PAGE)).ok_or(Miss::Unmapped);
    }
    if idx >= u64::try_from(l.dframes.len()).unwrap_or(u64::MAX) {
        return Err(Miss::Unmapped);
    }
    if transfer == Transfer::Write { l.dframes.frame_to_write(idx) } else { l.dframes.frame(idx) }.ok_or(Miss::NoFrame)
}

// A frame region is a segment per page: the rest of the page of ea, if the page has a frame. Inlining the lookup gives wasm32 STLR 0.86x.
#[inline(always)]
pub(super) fn seg_at(l: &Layout, ea: u64, transfer: Transfer) -> Result<Seg<'_>, Miss> {
    let off = ea.wrapping_sub(l.dlo);
    if off < l.dsize && !l.dframes.is_none() {
        let within = off & (PAGE - 1);
        let host = region_page(l, off >> 12, transfer)?.held(l).sub(within, PAGE - within).ok_or(Miss::Unmapped)?;
        return Ok(Seg { host, span: PAGE - within - 1, prot: l.dprot, pages: false });
    }
    if off < l.dsize {
        return Ok(Seg {
            host: l.dhost.held(l).sub(off, l.dsize - off).ok_or(Miss::Unmapped)?,
            span: l.dsize - off - 1,
            prot: l.dprot,
            pages: false,
        });
    }
    let x = find_extent(l, ea).ok_or(Miss::Unmapped)?;
    Ok(Seg { host: x.host.held(l).sub(ea - x.lo, x.last - ea + 1).ok_or(Miss::Unmapped)?, span: x.last - ea, prot: x.prot, pages: true })
}

// The whole page of the page map of l that holds a, when its extent grants all requested permissions: what a running cpu may
// remember (vmem.rs, Near). None for a tagged address, which only the slow side translates (untag), so that the page a cpu remembers
// under a page number is the page the slow side finds for every address with that number.
pub(crate) fn page_at(l: &Layout, a: u64, need: u32) -> Option<Span> {
    if untag(a) != a {
        return None;
    }
    let x = find_extent(l, a)?;
    if x.prot & need != need {
        return None;
    }
    x.host.sub((a & !(PAGE - 1)) - x.lo, PAGE) // an extent holds whole pages
}

// Whether a fetch from pc, an address of the direct region of l, is allowed: the region is executable, or pc is in one of its executable
// ranges (Layout::exec: an odd number of range ends at or below pc).
pub(super) fn exec_at(l: &Layout, pc: u64) -> bool {
    if l.dprot & ARMU_PROT_X != 0 {
        return true;
    }
    let x = l.exec();
    let (mut lo, mut hi) = (0usize, x.len()); // the first end above pc
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if x.get(m).is_some_and(|&a| a <= pc) {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    lo % 2 == 1
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Execute {
    Grant,
    Revoke,
}

// Replace the ends inside the changed range. Either boundary becomes
// an end if the permission on its other side differs from the new one.
// The caller supplies room for both new ends.
pub(super) fn exec_edit(old: &[u64], out: &mut [u64], range: core::ops::Range<u64>, change: Execute) -> usize {
    let (a, b) = (range.start, range.end);
    let on = change == Execute::Grant;
    let mut n = 0;
    let mut put = |v: u64| {
        if let Some(slot) = out.get_mut(n) {
            *slot = v;
            n += 1;
        }
    };
    let below = old.iter().take_while(|&&v| v < a).count();
    let upto = old.iter().take_while(|&&v| v <= b).count();
    for &v in old.iter().take(below) {
        put(v);
    }
    if (below % 2 == 1) != on {
        put(a);
    }
    if (upto % 2 == 1) != on {
        put(b);
    }
    for &v in old.iter().skip(upto) {
        put(v);
    }
    n
}

#[derive(PartialEq, Eq)]
pub(super) enum Range {
    Ok,
    Unmapped,
    Prot,
    NoFrame(u64), // the first byte of the range in a page of the frame region that has no frame
}

// Check that [ea, ea + n) is mapped and holds the permissions in need (0 = any). The bool tells whether it touches the page map.
// The answer is that of the first byte that fails, from ea on.
pub(super) fn check_range(l: &Layout, mut ea: u64, mut n: u64, need: u32) -> (Range, bool) {
    let mut pages = false;
    while n != 0 {
        let s = match seg_at(l, ea, Transfer::Read) {
            Ok(s) => s,
            Err(Miss::NoFrame) => return (Range::NoFrame(ea), pages),
            Err(Miss::Unmapped) => return (Range::Unmapped, pages),
        };
        if need != 0 && (s.prot & need) == 0 {
            return (Range::Prot, pages);
        }
        pages |= s.pages;
        if n - 1 <= s.span {
            break;
        }
        n -= s.span + 1;
        ea = ea.wrapping_add(s.span + 1);
        if ea == 0 {
            return (Range::Unmapped, pages); // the segment ended at 2^64
        }
    }
    (Range::Ok, pages)
}

// Copy between [ea, ea + buf.len()) and buf after check_range succeeded: into the guest on a write, out on a read.
pub(super) fn copy_range(l: &Layout, mut ea: u64, mut buf: Vol<'_>, transfer: Transfer) {
    while buf.len() != 0 {
        let n = buf.len();
        let Ok(s) = seg_at(l, ea, transfer) else { return };
        let k = if n - 1 <= s.span { n } else { s.span + 1 };
        if transfer == Transfer::Write {
            buf.copy_to(&s.host, k);
        } else {
            s.host.copy_to(&buf, k);
        }
        let Some(rest) = buf.from(k) else { return };
        buf = rest;
        ea = ea.wrapping_add(k);
    }
}

// Top-byte ignore, as Linux enables it for user data accesses (bit 55 clear): the fast path never sees a tagged address, so it costs nothing there.
#[inline(always)]
pub(super) fn untag(a: u64) -> u64 {
    if (a >> 55) & 1 != 0 {
        a
    } else {
        a & 0x00ff_ffff_ffff_ffff
    }
}

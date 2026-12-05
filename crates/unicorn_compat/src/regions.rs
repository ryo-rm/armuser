// The regions of uc_mem_map: what Unicorn reports in uc_mem_regions, and what decides UC_ERR_MAP and UC_ERR_NOMEM. The core's page map holds the memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    pub begin: u64,
    pub end: u64, // inclusive, so that a region may end at 2^64 - 1
    pub perms: u32,
}

// Sorted by address, never overlapping. Adjacent regions stay separate, as Unicorn keeps them.
#[derive(Default)]
pub struct Regions {
    v: Vec<Region>,
}

impl Regions {
    pub fn list(&self) -> &[Region] {
        &self.v
    }
    pub fn find(&self, addr: u64) -> Option<Region> {
        self.v.iter().copied().find(|r| r.begin <= addr && addr <= r.end)
    }
    pub fn overlaps(&self, begin: u64, end: u64) -> bool {
        self.v.iter().any(|r| r.begin <= end && begin <= r.end)
    }
    // Every byte of [begin, end] lies in some region.
    pub fn covers(&self, begin: u64, end: u64) -> bool {
        let mut at = begin;
        loop {
            let Some(r) = self.find(at) else { return false };
            if r.end >= end {
                return true;
            }
            at = r.end + 1; // r.end < end <= u64::MAX
        }
    }
    // Every byte of [begin, end] lies in a region that has all of perms.
    pub fn allows(&self, begin: u64, end: u64, perms: u32) -> bool {
        self.covers(begin, end) && self.v.iter().all(|r| r.end < begin || end < r.begin || r.perms & perms == perms)
    }
    // The caller has checked that [begin, end] overlaps nothing.
    pub fn insert(&mut self, begin: u64, end: u64, perms: u32) {
        let at = self.v.iter().position(|r| r.begin > begin).unwrap_or(self.v.len());
        self.v.insert(at, Region { begin, end, perms });
    }
    // Remove [begin, end], keeping the parts of the regions outside it.
    pub fn remove(&mut self, begin: u64, end: u64) {
        let old = core::mem::take(&mut self.v);
        for r in old {
            if r.end < begin || end < r.begin {
                self.v.push(r);
                continue;
            }
            if r.begin < begin {
                self.v.push(Region { begin: r.begin, end: begin - 1, perms: r.perms });
            }
            if r.end > end {
                self.v.push(Region { begin: end + 1, end: r.end, perms: r.perms });
            }
        }
    }
    // Give [begin, end] new permissions; each region it crosses is split at the ends of the range.
    pub fn protect(&mut self, begin: u64, end: u64, perms: u32) {
        let parts: Vec<(u64, u64)> =
            self.v.iter().filter(|r| r.begin <= end && begin <= r.end).map(|r| (r.begin.max(begin), r.end.min(end))).collect();
        self.remove(begin, end);
        for (b, e) in parts {
            self.insert(b, e, perms);
        }
    }
}

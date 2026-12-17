use armuser_core::__private::engine::{Block, Zeroed};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_NOMEM, ARMU_ERR_STATE};

pub const PROFILE_TYPES_MAX: usize = 16;
pub const PROFILE_FRAMES_MAX: usize = 1024;
pub const PROFILE_STRING_MAX: usize = 4096;
pub const PROFILE_BUILD_ID_MAX: usize = 64;

const HEAD: usize = 5;
const MAP: usize = 6;
const LOC: usize = 3;
const MAPS_FLOOR: usize = 16 << 10;
const PROBE: usize = 32;
const NO_SLOT: i32 = i32::MIN;

pub struct Sample<'a> {
    pub space: u64,
    pub chain: &'a [u64],
    pub values: &'a [i64],
    pub tid: i64,
    pub thread: &'a [u8],
    pub key: &'a [u8],
    pub label: &'a [u8],
}

struct Buf<T: Zeroed> {
    b: Block<T>,
    n: usize,
}
impl<T: Zeroed> Buf<T> {
    const fn new() -> Buf<T> {
        Buf { b: Block::empty(), n: 0 }
    }
    fn items(&self) -> &[T] {
        self.b.get(..self.n).unwrap_or(&[])
    }
    fn get(&self, i: usize) -> Option<T> {
        self.items().get(i).copied()
    }
    fn reserve(&mut self, more: usize, budget: &mut impl Charge) -> Result<(), i32> {
        let need = self.n.checked_add(more).ok_or(ARMU_ERR_NOMEM)?;
        if need <= self.b.len() {
            return Ok(());
        }
        let room = need.max(self.b.len().saturating_mul(2)).max(16);
        let size = core::mem::size_of::<T>();
        let (old, new) = (self.b.len().saturating_mul(size), room.checked_mul(size).ok_or(ARMU_ERR_NOMEM)?);
        budget.take(new)?;
        let Some(mut larger) = Block::zeroed(room) else {
            budget.give(new);
            return Err(ARMU_ERR_NOMEM);
        };
        for (to, from) in larger.iter_mut().zip(self.items()) {
            *to = *from;
        }
        self.b = larger;
        budget.give(old);
        Ok(())
    }
    fn push(&mut self, items: &[T], budget: &mut impl Charge) -> Result<(), i32> {
        self.reserve(items.len(), budget)?;
        for (to, from) in self.b.iter_mut().skip(self.n).zip(items) {
            *to = *from;
        }
        self.n += items.len();
        Ok(())
    }
}

trait Charge {
    fn take(&mut self, n: usize) -> Result<(), i32>;
    fn give(&mut self, n: usize);
}

struct Budget {
    used: usize,
    limit: usize,
}
impl Charge for Budget {
    fn take(&mut self, n: usize) -> Result<(), i32> {
        match self.used.checked_add(n) {
            Some(u) if u <= self.limit => {
                self.used = u;
                Ok(())
            }
            _ => Err(ARMU_ERR_NOMEM),
        }
    }
    fn give(&mut self, n: usize) {
        self.used = self.used.saturating_sub(n);
    }
}

struct Both<'a>(&'a mut Budget, &'a mut Budget);
impl Charge for Both<'_> {
    fn take(&mut self, n: usize) -> Result<(), i32> {
        self.1.take(n)?;
        self.0.take(n).inspect_err(|_| self.1.give(n))
    }
    fn give(&mut self, n: usize) {
        self.0.give(n);
        self.1.give(n);
    }
}

struct Index {
    slots: Buf<u64>,
    count: usize,
}
impl Index {
    const fn new() -> Index {
        Index { slots: Buf::new(), count: 0 }
    }
    fn probes(&self, hash: u64) -> impl Iterator<Item = usize> {
        let len = self.slots.n;
        (0..PROBE.min(len)).map(move |i| (hash as usize).wrapping_add(i) & len.wrapping_sub(1))
    }
    fn find(&self, hash: u64, mut same: impl FnMut(usize) -> bool) -> Result<usize, Option<usize>> {
        let slots = self.slots.items();
        for at in self.probes(hash) {
            match slots.get(at).copied() {
                Some(0) | None => return Err(Some(at)),
                Some(s) => {
                    let entry = (s - 1) as usize;
                    if same(entry) {
                        return Ok(entry);
                    }
                }
            }
        }
        Err(None)
    }
    fn reserve(&mut self, more: usize, budget: &mut impl Charge, hash_of: impl Fn(usize) -> u64) -> Result<(), i32> {
        let len = self.slots.items().len();
        if self.count.saturating_add(more).saturating_mul(2) <= len {
            return Ok(());
        }
        let room = len.saturating_mul(2).max(64);
        let mut fresh = Buf::<u64>::new();
        fresh.reserve(room, budget)?;
        fresh.n = room;
        let mask = room - 1;
        let mut count = 0;
        for &s in self.slots.items() {
            if s == 0 {
                continue;
            }
            let mut at = (hash_of((s - 1) as usize) as usize) & mask;
            for _ in 0..PROBE {
                match fresh.b.get_mut(at) {
                    Some(slot) if *slot == 0 => {
                        *slot = s;
                        count += 1;
                        break;
                    }
                    _ => at = (at + 1) & mask,
                }
            }
        }
        let old = self.slots.b.len().saturating_mul(8);
        self.slots = fresh;
        self.count = count;
        budget.give(old);
        Ok(())
    }
    fn put(&mut self, slot: usize, entry: usize) {
        if let Some(s) = self.slots.b.get_mut(slot) {
            *s = entry as u64 + 1;
            self.count += 1;
        }
    }
}

fn free_slot(index: &Index, hash: u64) -> Result<usize, i32> {
    index.find(hash, |_| false).err().flatten().ok_or(NO_SLOT)
}

// profile.proto keeps a build id as a string: the hexadecimal digits of its bytes, as the tools that read it print one. The digits and their count.
fn hex_of(build_id: &[u8]) -> ([u8; 2 * PROFILE_BUILD_ID_MAX], usize) {
    let mut hex = [0u8; 2 * PROFILE_BUILD_ID_MAX];
    for (pair, b) in hex.chunks_mut(2).zip(build_id) {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        for (to, nibble) in pair.iter_mut().zip([b >> 4, b & 15]) {
            *to = DIGITS.get(nibble as usize).copied().unwrap_or(b'0');
        }
    }
    (hex, 2 * build_id.len().min(PROFILE_BUILD_ID_MAX))
}

fn mix(h: u64, w: u64) -> u64 {
    let x = (h ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let x = (x ^ (x >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^ (x >> 32)
}
fn hash_words(w: &[u64]) -> u64 {
    w.iter().fold(0x2545_f491_4f6c_dd1d, |h, &x| mix(h, x))
}
fn hash_bytes(b: &[u8]) -> u64 {
    b.chunks(8).fold(mix(0x2545_f491_4f6c_dd1d, b.len() as u64), |h, c| {
        let mut w = [0u8; 8];
        for (to, from) in w.iter_mut().zip(c) {
            *to = *from;
        }
        mix(h, u64::from_le_bytes(w))
    })
}

struct Strings {
    bytes: Buf<u8>,
    ends: Buf<u64>,
    index: Index,
}

impl Strings {
    fn next(&self) -> u64 {
        self.ends.n.max(1) as u64
    }
    fn at(&self, i: usize) -> &[u8] {
        let lo = if i == 0 { 0 } else { self.ends.get(i - 1).unwrap_or(0) as usize };
        let hi = self.ends.get(i).unwrap_or(0) as usize;
        self.bytes.items().get(lo..hi).unwrap_or(&[])
    }
    fn found(&self, s: &[u8]) -> Option<u64> {
        if s.is_empty() {
            return Some(0);
        }
        self.index.find(hash_bytes(s), |e| self.at(e) == s).ok().map(|e| e as u64)
    }

    fn plan<'a>(&self, s: &'a [u8], next: u64) -> (u64, Option<&'a [u8]>) {
        self.found(s).map_or((next, Some(s)), |id| (id, None))
    }

    fn append(&mut self, names: [Option<&[u8]>; 2], budget: &mut impl Charge) -> Result<(), i32> {
        let mut names = names.into_iter().flatten();
        let Some(first) = names.next() else { return Ok(()) };
        let second = names.next();
        let count = 1 + usize::from(second.is_some());
        let Strings { bytes, ends, index } = self;
        index.reserve(count, budget, |e| {
            let lo = ends.get(e.wrapping_sub(1)).unwrap_or(0) as usize;
            hash_bytes(bytes.items().get(lo..ends.get(e).unwrap_or(0) as usize).unwrap_or(&[]))
        })?;
        bytes.reserve(first.len() + second.map_or(0, |s| s.len()), budget)?;
        ends.reserve(count + usize::from(ends.n == 0), budget)?;
        let slot = free_slot(index, hash_bytes(first))?;
        let other = if let Some(s) = second {
            let at = index.probes(hash_bytes(s)).find(|&at| at != slot && index.slots.get(at) == Some(0)).ok_or(NO_SLOT)?;
            Some((s, at))
        } else {
            None
        };
        if ends.n == 0 {
            ends.push(&[0], budget)?;
        }
        for (s, at) in core::iter::once((first, slot)).chain(other) {
            bytes.push(s, budget)?;
            index.put(at, ends.n);
            ends.push(&[bytes.n as u64], budget)?;
        }
        Ok(())
    }
}

pub struct Profile {
    budget: Budget,
    strings: Strings,
    types: Buf<u64>,
    period_type: usize,
    period: i64,
    maps: Buf<u64>,
    map_index: Index,
    live: Buf<u8>,
    live_order: Buf<u64>,
    map_budget: Budget,
    addrs: Buf<u64>,
    locations: Index,
    stack_words: Buf<u64>,
    stack_ends: Buf<u64>,
    stacks: Index,
    samples: Buf<u64>,
    sample_index: Index,
    drops: Drops,
}

#[derive(Clone, Copy, Default)]
struct Drops {
    limit: u64,
    slot: u64,
    mappings: u64,
}

impl Profile {
    pub fn new(limit: usize) -> Profile {
        Profile {
            budget: Budget { used: 0, limit },
            strings: Strings { bytes: Buf::new(), ends: Buf::new(), index: Index::new() },
            types: Buf::new(),
            period_type: 0,
            period: 0,
            maps: Buf::new(),
            map_index: Index::new(),
            live: Buf::new(),
            live_order: Buf::new(),
            map_budget: Budget { used: 0, limit: (limit / 4).max(MAPS_FLOOR) },
            addrs: Buf::new(),
            locations: Index::new(),
            stack_words: Buf::new(),
            stack_ends: Buf::new(),
            stacks: Index::new(),
            samples: Buf::new(),
            sample_index: Index::new(),
            drops: Drops::default(),
        }
    }

    pub fn dropped(&self) -> u64 {
        self.drops.limit.saturating_add(self.drops.slot)
    }

    fn counted<T>(&mut self, r: Result<T, i32>, mapping: bool) -> Result<T, i32> {
        match r {
            Err(e @ (ARMU_ERR_NOMEM | NO_SLOT)) => {
                let d = &mut self.drops;
                let count = if mapping {
                    &mut d.mappings
                } else if e == NO_SLOT {
                    &mut d.slot
                } else {
                    &mut d.limit
                };
                *count = count.saturating_add(1);
                Err(ARMU_ERR_NOMEM)
            }
            r => r,
        }
    }

    pub fn clear(&mut self) -> Result<(), i32> {
        let mut fresh = Profile::new(self.budget.limit);
        for t in self.types.items().chunks(2) {
            let (name, unit) = (t.first().copied().unwrap_or(0), t.get(1).copied().unwrap_or(0));
            fresh.sample_type(self.strings.at(name as usize), self.strings.at(unit as usize))?;
        }
        if self.period_type != 0 {
            fresh.set_period(self.period_type - 1, self.period)?;
        }
        *self = fresh;
        Ok(())
    }

    fn string(&mut self, s: &[u8]) -> Result<u64, i32> {
        if s.len() > PROFILE_STRING_MAX {
            return Err(ARMU_ERR_ARG);
        }
        let (id, new) = self.strings.plan(s, self.strings.next());
        self.strings.append([new, None], &mut self.budget)?;
        Ok(id)
    }

    pub fn sample_type(&mut self, name: &[u8], unit: &[u8]) -> Result<(), i32> {
        if self.samples.n != 0 {
            return Err(ARMU_ERR_STATE);
        }
        if self.types.n / 2 >= PROFILE_TYPES_MAX || name.is_empty() {
            return Err(ARMU_ERR_ARG);
        }
        let no_slot = |e: i32| if e == NO_SLOT { ARMU_ERR_NOMEM } else { e };
        let (n, u) = (self.string(name).map_err(no_slot)?, self.string(unit).map_err(no_slot)?);
        self.types.push(&[n, u], &mut self.budget)
    }

    pub fn set_period(&mut self, type_index: usize, period: i64) -> Result<(), i32> {
        if type_index >= self.types.n / 2 || period < 0 {
            return Err(ARMU_ERR_ARG);
        }
        self.period_type = type_index + 1;
        self.period = period;
        Ok(())
    }

    pub fn mapping(&mut self, space: u64, start: u64, limit: u64, offset: u64, file: &[u8], build_id: &[u8]) -> Result<(), i32> {
        let r = self.add_mapping(space, start, limit, offset, file, build_id);
        let e = self.counted(r, true)?;
        self.end_live(|m| m.first() == Some(&space) && m.get(1).is_some_and(|&s| s < limit) && m.get(2).is_some_and(|&l| start < l));
        self.make_live(e);
        Ok(())
    }

    pub fn space_mappings(&mut self, space: u64, now: &[(u64, u64, u64, &[u8], &[u8])]) -> Result<(), i32> {
        if self.holds_now(space, now) {
            return Ok(());
        }
        self.end_live(|m| m.first() == Some(&space));
        let mut r = Ok(());
        for &(start, limit, offset, file, build_id) in now {
            let added = self.add_mapping(space, start, limit, offset, file, build_id);
            match self.counted(added, true) {
                Ok(e) => self.make_live(e),
                Err(e) => r = Err(e),
            }
        }
        r
    }

    fn holds_now(&self, space: u64, now: &[(u64, u64, u64, &[u8], &[u8])]) -> bool {
        let maps = self.maps.items();
        let order = self.live_order.items();
        let at = order.partition_point(|&e| maps.get(e as usize * MAP).copied().unwrap_or(0) < space);
        let held = order.get(at..).unwrap_or(&[]);
        let held = held.get(..held.partition_point(|&e| maps.get(e as usize * MAP).copied() == Some(space))).unwrap_or(&[]);
        held.len() == now.len()
            && held.iter().zip(now).all(|(&e, &(start, limit, offset, file, build_id))| {
                let m = maps.get(e as usize * MAP..e as usize * MAP + MAP).unwrap_or(&[]);
                let (hex, n) = hex_of(build_id);
                let (f, b) = (self.strings.found(file), self.strings.found(hex.get(..n).unwrap_or(&[])));
                m.get(1..6).is_some_and(|m| f.zip(b).is_some_and(|(f, b)| m == [start, limit, offset, f, b]))
            })
    }

    fn add_mapping(&mut self, space: u64, start: u64, limit: u64, offset: u64, file: &[u8], build_id: &[u8]) -> Result<usize, i32> {
        if start >= limit || file.len() > PROFILE_STRING_MAX || build_id.len() > PROFILE_BUILD_ID_MAX {
            return Err(ARMU_ERR_ARG);
        }
        let (hex, n) = hex_of(build_id);
        let id = hex.get(..n).unwrap_or(&[]);
        let next = self.strings.next();
        let (f, new_file) = self.strings.plan(file, next);
        let (b, new_id) = if id == file { (f, None) } else { self.strings.plan(id, next + u64::from(new_file.is_some())) };
        let record = [space, start, limit, offset, f, b];
        let h = hash_words(&record);
        if let Ok(e) = self.map_index.find(h, |e| self.maps.items().get(e * MAP..e * MAP + MAP) == Some(&record[..])) {
            return Ok(e);
        }
        let Profile { map_index, maps, live, live_order, strings, budget, map_budget, .. } = self;
        let mut charge = Both(budget, map_budget);
        map_index.reserve(1, &mut charge, |e| hash_words(maps.items().get(e * MAP..e * MAP + MAP).unwrap_or(&[])))?;
        maps.reserve(MAP, &mut charge)?;
        live.reserve(1, &mut charge)?;
        live_order.reserve((live.n + 1).saturating_sub(live_order.n), &mut charge)?;
        let slot = free_slot(map_index, h)?;
        strings.append([new_file, new_id], &mut charge)?;
        let e = maps.n / MAP;
        maps.push(&record, &mut charge)?;
        live.push(&[0], &mut charge)?;
        map_index.put(slot, e);
        Ok(e)
    }

    fn make_live(&mut self, e: usize) {
        if self.live.get(e) != Some(0) {
            return;
        }
        let Profile { live, live_order, maps, .. } = self;
        let key = |e: u64| {
            let m = maps.items().get(e as usize * MAP..).unwrap_or(&[]);
            (m.first().copied().unwrap_or(0), m.get(1).copied().unwrap_or(0))
        };
        let (n, k) = (live_order.n, key(e as u64));
        let at = live_order.items().partition_point(|&x| key(x) < k);
        let Some(order) = live_order.b.get_mut(at..=n) else { return };
        order.rotate_right(1);
        if let Some(first) = order.first_mut() {
            *first = e as u64;
        }
        live_order.n = n + 1;
        if let Some(l) = live.b.get_mut(e) {
            *l = 1;
        }
    }

    fn end_live(&mut self, ends: impl Fn(&[u64]) -> bool) {
        let Profile { live, live_order, maps, .. } = self;
        let mut kept = 0;
        for i in 0..live_order.n {
            let Some(e) = live_order.get(i) else { break };
            if ends(maps.items().get(e as usize * MAP..e as usize * MAP + MAP).unwrap_or(&[])) {
                if let Some(l) = live.b.get_mut(e as usize) {
                    *l = 0;
                }
            } else {
                if let Some(slot) = live_order.b.get_mut(kept) {
                    *slot = e;
                }
                kept += 1;
            }
        }
        live_order.n = kept;
    }

    fn location(&mut self, space: u64, addr: u64) -> Result<u64, i32> {
        let key = [space, addr, self.mapping_of(space, addr)];
        let h = hash_words(&key);
        if let Ok(e) = self.locations.find(h, |e| self.addrs.items().get(e * LOC..e * LOC + LOC) == Some(&key[..])) {
            return Ok(e as u64 + 1);
        }
        let Profile { locations, addrs, budget, .. } = self;
        locations.reserve(1, budget, |e| hash_words(addrs.items().get(e * LOC..e * LOC + LOC).unwrap_or(&[])))?;
        self.addrs.reserve(LOC, &mut self.budget)?;
        let slot = free_slot(&self.locations, h)?;
        let e = self.addrs.n / LOC;
        self.addrs.push(&key, &mut self.budget)?;
        self.locations.put(slot, e);
        Ok(e as u64 + 1)
    }

    fn mapping_of(&self, space: u64, addr: u64) -> u64 {
        let maps = self.maps.items();
        let field = |e: u64, i: usize| maps.get((e as usize).saturating_mul(MAP) + i).copied().unwrap_or(0);
        let order = self.live_order.items();
        let below = order.partition_point(|&e| (field(e, 0), field(e, 1)) <= (space, addr));
        match below.checked_sub(1).and_then(|i| order.get(i)) {
            Some(&e) if field(e, 0) == space && addr < field(e, 2) => e + 1,
            _ => 0,
        }
    }

    fn stack_at(&self, i: usize) -> &[u64] {
        let lo = if i == 0 { 0 } else { self.stack_ends.get(i - 1).unwrap_or(0) as usize };
        self.stack_words.items().get(lo..self.stack_ends.get(i).unwrap_or(0) as usize).unwrap_or(&[])
    }

    fn stack(&mut self, ids: &[u64]) -> Result<u64, i32> {
        let h = hash_words(ids);
        if let Ok(e) = self.stacks.find(h, |e| self.stack_at(e) == ids) {
            return Ok(e as u64);
        }
        let Profile { stacks, stack_words, stack_ends, budget, .. } = self;
        stacks.reserve(1, budget, |e| {
            let lo = if e == 0 { 0 } else { stack_ends.get(e - 1).unwrap_or(0) as usize };
            hash_words(stack_words.items().get(lo..stack_ends.get(e).unwrap_or(0) as usize).unwrap_or(&[]))
        })?;
        self.stack_words.reserve(ids.len(), &mut self.budget)?;
        self.stack_ends.reserve(1, &mut self.budget)?;
        let slot = free_slot(&self.stacks, h)?;
        let e = self.stack_ends.n;
        self.stack_words.push(ids, &mut self.budget)?;
        let end = self.stack_words.n as u64;
        self.stack_ends.push(&[end], &mut self.budget)?;
        self.stacks.put(slot, e);
        Ok(e as u64)
    }

    pub fn sample(&mut self, s: &Sample<'_>) -> Result<(), i32> {
        let types = self.types.n / 2;
        if types == 0 || s.values.len() != types || s.chain.len() > PROFILE_FRAMES_MAX {
            return Err(ARMU_ERR_ARG);
        }
        if s.thread.len() > PROFILE_STRING_MAX
            || s.key.len() > PROFILE_STRING_MAX
            || s.label.len() > PROFILE_STRING_MAX
            || s.key.is_empty() != s.label.is_empty()
        {
            return Err(ARMU_ERR_ARG);
        }
        let r = self.add(s, types);
        self.counted(r, false)
    }

    fn add(&mut self, s: &Sample<'_>, types: usize) -> Result<(), i32> {
        let mut ids = [0u64; PROFILE_FRAMES_MAX];
        for (i, (id, &addr)) in ids.iter_mut().zip(s.chain).enumerate() {
            // A return address is the instruction after the call: one byte before it lies in the call, as profile.proto asks of a caller's frame.
            *id = self.location(s.space, if i == 0 { addr } else { addr.saturating_sub(1) })?;
        }
        let stack = self.stack(ids.get(..s.chain.len()).unwrap_or(&[]))?;
        let head = [stack, s.tid as u64, self.string(s.thread)?, self.string(s.key)?, self.string(s.label)?];
        let width = HEAD + types;
        let h = hash_words(&head);
        let found = self.sample_index.find(h, |e| self.samples.items().get(e * width..e * width + HEAD) == Some(&head[..]));
        if let Ok(e) = found {
            let Some(record) = self.samples.b.get_mut(e * width + HEAD..e * width + width) else { return Err(ARMU_ERR_ARG) };
            for (v, &add) in record.iter_mut().zip(s.values) {
                *v = (*v as i64).saturating_add(add) as u64;
            }
            return Ok(());
        }
        let Profile { sample_index, samples, budget, .. } = self;
        sample_index.reserve(1, budget, |e| hash_words(samples.items().get(e * width..e * width + HEAD).unwrap_or(&[])))?;
        self.samples.reserve(width, &mut self.budget)?;
        let slot = free_slot(&self.sample_index, h)?;
        let e = self.samples.n / width;
        self.samples.push(&head, &mut self.budget)?;
        for &v in s.values {
            self.samples.push(&[v as u64], &mut self.budget)?;
        }
        self.sample_index.put(slot, e);
        Ok(())
    }

    pub fn write(&mut self, sink: &mut dyn FnMut(&[u8]) -> i32) -> Result<u64, i32> {
        let mut texts = [[0u8; 192]; 3];
        let lens = dropped_texts(&mut texts, self.drops, self.budget.limit as u64);
        let mut extra: [&[u8]; 5] = [&[]; 5];
        let mut extras = 0;
        let base = self.strings.next();
        let mut index_of = |p: &Profile, s: &'static [u8]| {
            p.strings.found(s).unwrap_or_else(|| {
                let i = base + extras as u64;
                if let Some(e) = extra.get_mut(extras) {
                    *e = s;
                }
                extras += 1;
                i
            })
        };
        let tid = index_of(self, b"tid");
        let thread = index_of(self, b"thread");
        let mut comments = [0u64; 3];
        for ((c, t), &n) in comments.iter_mut().zip(&texts).zip(&lens) {
            if n != 0 {
                *c = base + extras as u64;
                if let Some(e) = extra.get_mut(extras) {
                    *e = t.get(..n).unwrap_or(&[]);
                }
                extras += 1;
            }
        }
        let mut out = Out { sink, buf: [0; 4096], n: 0, total: 0, err: 0 };
        let p = &*self;
        let types = p.types.n / 2;
        for t in p.types.items().chunks(2) {
            let (name, unit) = (t.first().copied().unwrap_or(0), t.get(1).copied().unwrap_or(0));
            out.message(1, &|o: &mut dyn Emit| value_type(o, name, unit));
        }
        let width = HEAD + types;
        for r in p.samples.items().chunks(width) {
            out.message(2, &|o: &mut dyn Emit| p.sample_msg(o, r, tid, thread));
        }
        for (i, m) in p.maps.items().chunks(MAP).enumerate() {
            out.message(3, &|o: &mut dyn Emit| map_msg(o, i as u64 + 1, m));
        }
        for (i, l) in p.addrs.items().chunks(LOC).enumerate() {
            let (space, addr, then) = (l.first().copied().unwrap_or(0), l.get(1).copied().unwrap_or(0), l.get(2).copied().unwrap_or(0));
            let map = if then != 0 { then } else { p.mapping_of(space, addr) };
            out.message(4, &|o: &mut dyn Emit| {
                field_u(o, 1, i as u64 + 1);
                field_u(o, 2, map);
                field_u(o, 3, addr);
            });
        }
        for i in 0..base as usize {
            out.text_field(6, p.strings.at(i));
        }
        for s in extra.get(..extras).unwrap_or(&[]) {
            out.text_field(6, s);
        }
        if p.period_type != 0 {
            let at = (p.period_type - 1) * 2;
            let (name, unit) = (p.types.get(at).unwrap_or(0), p.types.get(at + 1).unwrap_or(0));
            out.message(11, &|o: &mut dyn Emit| value_type(o, name, unit));
            field_u(&mut out, 12, p.period as u64);
        }
        for &c in comments.iter().filter(|&&c| c != 0) {
            field_u(&mut out, 13, c);
        }
        field_u(&mut out, 14, p.types.get(0).unwrap_or(0));
        out.flush();
        if out.err != 0 {
            return Err(out.err);
        }
        Ok(out.total)
    }

    fn sample_msg(&self, o: &mut dyn Emit, r: &[u64], tid: u64, thread: u64) {
        let (stack, id, name, key, label) = (
            r.first().copied().unwrap_or(0),
            r.get(1).copied().unwrap_or(0),
            r.get(2).copied().unwrap_or(0),
            r.get(3).copied().unwrap_or(0),
            r.get(4).copied().unwrap_or(0),
        );
        let ids = self.stack_at(stack as usize);
        packed(o, 1, ids);
        packed(o, 2, r.get(HEAD..).unwrap_or(&[]));
        nested(o, 3, &|o: &mut dyn Emit| {
            field_u(o, 1, tid);
            field_u(o, 3, id);
        });
        if name != 0 {
            nested(o, 3, &|o: &mut dyn Emit| {
                field_u(o, 1, thread);
                field_u(o, 2, name);
            });
        }
        if key != 0 {
            nested(o, 3, &|o: &mut dyn Emit| {
                field_u(o, 1, key);
                field_u(o, 2, label);
            });
        }
    }
}

fn dropped_texts(texts: &mut [[u8; 192]; 3], d: Drops, limit: u64) -> [usize; 3] {
    let mut lens = [0; 3];
    let mut digits = [0u8; 20];
    let parts: [(u64, &[u8], bool, &[u8]); 3] = [
        (d.limit, b" samples dropped: the profile reached its limit of ", true, b" bytes"),
        (d.slot, b" samples dropped: an address, a chain or a string of theirs found no free slot in a hash table of the profile, as addresses chosen to collide do", false, b""),
        (d.mappings, b" mappings dropped: the profile reached its limit of ", true, b" bytes, of which mappings take at most a quarter, or found no free slot for them; their addresses have no mapping"),
    ];
    for ((text, len), (count, middle, with_limit, end)) in texts.iter_mut().zip(lens.iter_mut()).zip(parts) {
        if count == 0 {
            continue;
        }
        let mut n = 0;
        let mut put = |b: &[u8]| {
            for &c in b {
                if let Some(t) = text.get_mut(n) {
                    *t = c;
                    n += 1;
                }
            }
        };
        put(decimal(&mut digits, count));
        put(middle);
        if with_limit {
            put(decimal(&mut digits, limit));
        }
        put(end);
        *len = n;
    }
    lens
}
fn decimal(d: &mut [u8; 20], mut v: u64) -> &[u8] {
    let mut at = d.len();
    loop {
        at -= 1;
        if let Some(c) = d.get_mut(at) {
            *c = b'0' + (v % 10) as u8;
        }
        v /= 10;
        if v == 0 || at == 0 {
            break;
        }
    }
    d.get(at..).unwrap_or(&[])
}

trait Emit {
    fn put(&mut self, b: &[u8]);
}
struct Count(u64);
impl Emit for Count {
    fn put(&mut self, b: &[u8]) {
        self.0 = self.0.saturating_add(b.len() as u64);
    }
}
struct Out<'s> {
    sink: &'s mut dyn FnMut(&[u8]) -> i32,
    buf: [u8; 4096],
    n: usize,
    total: u64,
    err: i32,
}
impl Out<'_> {
    fn flush(&mut self) {
        if self.n != 0 && self.err == 0 {
            self.err = (self.sink)(self.buf.get(..self.n).unwrap_or(&[]));
        }
        self.n = 0;
    }
    fn message(&mut self, field: u32, body: &dyn Fn(&mut dyn Emit)) {
        nested(self, field, body);
    }
    // A string field: proto3 wants UTF-8, and a guest's bytes (a thread's name, a path) need not be, so each sequence that is not UTF-8 is written
    // as U+FFFD, as a lossy decoder reads it.
    fn text_field(&mut self, field: u32, b: &[u8]) {
        const REPLACEMENT: &[u8] = "\u{fffd}".as_bytes();
        let len = b.utf8_chunks().fold(0usize, |n, c| n + c.valid().len() + if c.invalid().is_empty() { 0 } else { REPLACEMENT.len() });
        varint(self, u64::from(field) << 3 | 2);
        varint(self, len as u64);
        for c in b.utf8_chunks() {
            self.put(c.valid().as_bytes());
            if !c.invalid().is_empty() {
                self.put(REPLACEMENT);
            }
        }
    }
}
impl Emit for Out<'_> {
    fn put(&mut self, b: &[u8]) {
        self.total = self.total.saturating_add(b.len() as u64);
        for chunk in b.chunks(self.buf.len()) {
            if self.n + chunk.len() > self.buf.len() {
                self.flush();
            }
            if let Some(to) = self.buf.get_mut(self.n..self.n + chunk.len()) {
                to.copy_from_slice(chunk);
                self.n += chunk.len();
            }
        }
    }
}

fn varint(o: &mut dyn Emit, mut v: u64) {
    let mut b = [0u8; 10];
    let mut n = 0;
    while let Some(slot) = b.get_mut(n) {
        n += 1;
        if v < 0x80 {
            *slot = v as u8;
            break;
        }
        *slot = (v as u8 & 0x7f) | 0x80;
        v >>= 7;
    }
    o.put(b.get(..n).unwrap_or(&[]));
}
// A field of varint type, left out when it is 0 (the default of proto3).
fn field_u(o: &mut dyn Emit, field: u32, v: u64) {
    if v != 0 {
        varint(o, u64::from(field) << 3);
        varint(o, v);
    }
}
fn nested(o: &mut dyn Emit, field: u32, body: &dyn Fn(&mut dyn Emit)) {
    let mut c = Count(0);
    body(&mut c);
    varint(o, u64::from(field) << 3 | 2);
    varint(o, c.0);
    body(o);
}
fn packed(o: &mut dyn Emit, field: u32, v: &[u64]) {
    if v.is_empty() {
        return;
    }
    nested(o, field, &|o: &mut dyn Emit| {
        for &x in v {
            varint(o, x);
        }
    });
}
fn value_type(o: &mut dyn Emit, name: u64, unit: u64) {
    field_u(o, 1, name);
    field_u(o, 2, unit);
}
fn map_msg(o: &mut dyn Emit, id: u64, m: &[u64]) {
    let at = |i: usize| m.get(i).copied().unwrap_or(0);
    field_u(o, 1, id);
    field_u(o, 2, at(1));
    field_u(o, 3, at(2));
    field_u(o, 4, at(3));
    field_u(o, 5, at(4));
    field_u(o, 6, at(5));
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;
    use std::vec::Vec;

    fn add(p: &mut Profile, addr: u64) -> Result<(), i32> {
        p.sample(&Sample { space: 0, chain: &[addr], values: &[1], tid: 1, thread: b"", key: b"", label: b"" })
    }
    fn text(p: &mut Profile) -> String {
        let mut out = Vec::new();
        assert!(p
            .write(&mut |b| {
                out.extend_from_slice(b);
                0
            })
            .is_ok());
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn samples_whose_addresses_collide_are_dropped_and_said_so() {
        let mut p = Profile::new(64 << 20);
        assert!(p.sample_type(b"samples", b"count").is_ok());
        let colliding: Vec<u64> = (1u64..).map(|i| 4 * i).filter(|&a| hash_words(&[0, a, 0]) & 0xffff == 0).take(2 * PROBE).collect();
        let dropped = colliding.iter().filter(|&&a| add(&mut p, a) == Err(ARMU_ERR_NOMEM)).count() as u64;
        assert_eq!(dropped, PROBE as u64);
        assert_eq!(p.dropped(), dropped);
        assert!(add(&mut p, 0x1234).is_ok());
        let t = text(&mut p);
        assert!(t.contains(&std::format!("{dropped} samples dropped: an address, a chain or a string of theirs found no free slot")));
        assert!(!t.contains("limit of"));
    }

    #[test]
    fn mappings_past_the_limit_are_dropped_and_said_so() {
        let mut p = Profile::new(4 << 10);
        assert!(p.sample_type(b"samples", b"count").is_ok());
        let long = [b'a'; 1000];
        let failed =
            (0..8u64).filter(|&i| p.mapping(0, i << 20, (i << 20) + 0x1000, 0, &long[..900 + i as usize], &[]) == Err(ARMU_ERR_NOMEM)).count();
        assert!(failed > 0);
        assert_eq!(p.dropped(), 0);
        assert!(text(&mut p).contains(&std::format!("{failed} mappings dropped: the profile reached its limit of 4096 bytes")));
    }

    #[test]
    fn mappings_in_a_loop_take_at_most_a_quarter_of_the_limit() {
        let mut p = Profile::new(1 << 20);
        assert!(p.sample_type(b"samples", b"count").is_ok());
        let mut failed = 0u64;
        for i in 0..100_000u64 {
            let at = 0x1000_0000 + (i << 12);
            if p.space_mappings(1, &[(at, at + 0x1000, 0, b"/jit", b"")]) == Err(ARMU_ERR_NOMEM) {
                failed += 1;
            }
            assert!(p.live_order.n <= 1);
        }
        assert!(failed > 90_000);
        assert!(p.map_budget.used <= (1 << 20) / 4);
        let added = (0..2000u64).filter(|&a| add(&mut p, 0x1000 + 4 * a).is_ok()).count();
        assert_eq!(added, 2000);
        assert!(text(&mut p).contains(&std::format!("{failed} mappings dropped")));
    }

    #[test]
    fn mapping_strings_leave_the_samples_their_share() {
        let mut p = Profile::new(128 << 10);
        p.sample_type(b"samples", b"count").unwrap();
        let before = p.budget.used;
        let mut path = [b'a'; PROFILE_STRING_MAX];
        let mut dropped = 0;
        for i in 0..64u8 {
            path[1] = b'!' + i;
            let strings = p.strings.ends.n;
            if p.mapping(1, 0x1000, 0x2000, 0, &path, &[i]) == Err(ARMU_ERR_NOMEM) {
                dropped += 1;
                assert_eq!(p.strings.ends.n, strings);
            }
        }
        assert!(dropped > 0 && dropped < 64);
        assert!(p.budget.used - before <= p.map_budget.limit);
        for addr in 0..128 {
            add(&mut p, addr).unwrap();
        }
    }

    #[test]
    fn a_build_id_is_read_from_the_gnu_note() {
        let mut f = std::vec![0u8; 0x200];
        f[..4].copy_from_slice(b"\x7fELF");
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[56..58].copy_from_slice(&1u16.to_le_bytes());
        f[64..68].copy_from_slice(&4u32.to_le_bytes()); // PT_NOTE
        f[72..80].copy_from_slice(&0x100u64.to_le_bytes());
        let mut notes = Vec::new();
        for (name, kind, desc) in [(&b"XYZ\0"[..], 3u32, &[9u8; 5][..]), (&b"GNU\0"[..], 3, &[0xab, 0xcd, 0xef][..])] {
            notes.extend_from_slice(&(name.len() as u32).to_le_bytes());
            notes.extend_from_slice(&(desc.len() as u32).to_le_bytes());
            notes.extend_from_slice(&kind.to_le_bytes());
            notes.extend_from_slice(name);
            notes.extend_from_slice(desc);
            notes.resize(notes.len().next_multiple_of(4), 0);
        }
        f[0x100..0x100 + notes.len()].copy_from_slice(&notes);
        f[96..104].copy_from_slice(&(notes.len() as u64).to_le_bytes());
        assert_eq!(crate::build_id(&f), Some(&[0xab, 0xcd, 0xef][..]));
        f[96..104].copy_from_slice(&(notes.len() as u64 - 4).to_le_bytes());
        assert_eq!(crate::build_id(&f), None);
        assert_eq!(hex_of(&[0xab, 0x01]).1, 4);
    }

    #[test]
    fn the_same_mappings_given_again_change_nothing() {
        let mut p = Profile::new(1 << 20);
        let set: [(u64, u64, u64, &[u8], &[u8]); 2] = [(0x1000, 0x2000, 0, b"/a", b"\x12\x34"), (0x3000, 0x4000, 0x1000, b"/a", b"\x12\x34")];
        assert!(p.space_mappings(5, &set).is_ok());
        assert!(p.space_mappings(6, &set[..1]).is_ok());
        let records = p.maps.n;
        assert!(p.space_mappings(5, &set).is_ok());
        assert_eq!((p.maps.n, p.live_order.n), (records, 3));
        assert!(p.space_mappings(5, &set[1..]).is_ok());
        assert_eq!(p.live_order.n, 2);
        assert_eq!(p.mapping_of(5, 0x1800), 0);
        assert_eq!(p.mapping_of(5, 0x3800), 2);
        assert_eq!(p.mapping_of(6, 0x1800), 3);
    }
}

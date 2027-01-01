#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;

pub(super) struct Arm<'e, 'b> {
    pub(super) e: &'e mut E<'b>,
    pub(super) at: usize,
    pub(super) count: u32,
    helper: bool,
    pub(super) local_flags: bool,
    pub(super) it: u8,
    #[cfg(armuser_a32_replay)]
    pub(super) replay_it: u8,
}
impl<'b> Deref for Arm<'_, 'b> {
    type Target = E<'b>;
    fn deref(&self) -> &Self::Target {
        self.e
    }
}
impl DerefMut for Arm<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.e
    }
}

// Keep the two Thumb halfwords distinct. The shared request bitmap is
// word-granular, so an extension admits both possible Thumb starts.
#[derive(Default)]
struct Sites([WordSet; 3]);

fn index(at: usize, thumb: Mode) -> usize {
    if thumb.thumb() {
        PAGE_WORDS + at / 2
    } else {
        at / 4
    }
}

pub(super) fn instruction(words: &[u32; PAGE_WORDS], at: usize, thumb: Mode) -> (u32, usize) {
    let mut bits = words.get(at / 4).copied().unwrap_or(0);
    if at & 2 != 0 {
        bits = bits >> 16 | words.get(at / 4 + 1).copied().unwrap_or(0) << 16;
    }
    if thumb.len(bits) == 2 {
        (bits & 65535, 2)
    } else {
        (bits, 4)
    }
}

#[derive(Clone, Copy)]
struct Source<'a> {
    words: &'a [u32; PAGE_WORDS],
    entry: u32,
    features: u64,
    extending: bool,
}

#[derive(Default)]
struct Reachable {
    live: Sites,
    heads: Sites,
    pending: Sites,
}
impl Sites {
    fn it_targets(&mut self, words: &[u32; PAGE_WORDS], mut at: usize, it: u8) {
        for remaining in (0..(4 - it.trailing_zeros())).rev() {
            let (bits, len) = instruction(words, at, Mode::Thumb);
            if remaining == 0 && at + len <= 4096 {
                if let Some((_, delta, _, mode)) = a32::decode_bytes(bits, true).branch() {
                    self.branch((at, Mode::Thumb), delta, Mode::from(mode));
                }
            }
            at += len;
        }
        self.add(at, Mode::Thumb);
    }

    fn add(&mut self, at: usize, thumb: Mode) -> bool {
        if at >= 4096 {
            return false;
        }
        let k = index(at, thumb);
        self.0.get_mut(k / PAGE_WORDS).is_some_and(|set| insert(set, k % PAGE_WORDS))
    }

    fn has(&self, k: usize) -> bool {
        self.0.get(k / PAGE_WORDS).and_then(|set| set.get(k % PAGE_WORDS / 32)).is_some_and(|bits| bits >> (k % 32) & 1 != 0)
    }

    fn branch(&mut self, (at, thumb): (usize, Mode), delta: u32, mode: Mode) {
        let bias = if !thumb.thumb() {
            8
        } else if mode.thumb() {
            4
        } else {
            4 - (offset(at) & 2)
        };
        self.add(crate::bits::index((offset(at)).wrapping_add(bias).wrapping_add(delta)), mode);
    }

    fn discover(e: &mut Arm<'_, '_>, source: Source, roots: WordSet) -> Self {
        let Source { entry, extending, .. } = source;
        let mut work = Reachable::default();
        let Reachable { pending, live, .. } = &mut work;
        let thumb = Mode::from(entry & 1 != 0);
        pending.add(crate::bits::index(entry) & !1, thumb);
        if cfg!(armuser_a32_replay) {
            // The recorder installs at most 36 bytes including successors.
            let start = crate::bits::index(entry) & !3;
            for at in (start..start + 36).step_by(if thumb.thumb() { 2 } else { 4 }) {
                live.add(at, thumb);
            }
            return work.live;
        }
        for (i, mut bits) in roots.into_iter().enumerate() {
            while bits != 0 {
                let at = (32 * i + crate::bits::index(bits.trailing_zeros())) * 4;
                bits &= bits - 1;
                if !thumb.thumb() || extending {
                    pending.add(at, Mode::Arm);
                }
                if thumb.thumb() || extending {
                    pending.add(at, Mode::Thumb);
                    pending.add(at + 2, Mode::Thumb);
                }
            }
        }
        // As for A64, walk each reachable instruction once, following
        // local direct targets, fallthrough and return sites.
        while let Some((i, bits)) = work.pending.0.iter_mut().flatten().enumerate().find(|(_, x)| **x != 0) {
            let k = i * 32 + crate::bits::index(bits.trailing_zeros());
            *bits &= *bits - 1;
            work.walk(e, source, k);
        }
        work.heads
    }
}
impl Reachable {
    fn walk(&mut self, e: &mut Arm, source: Source, k: usize) {
        let Self { live, heads, pending } = self;
        let Source { words, features, .. } = source;
        let (mut at, thumb) = site(k);
        heads.add(at, thumb);
        while live.add(at, thumb) {
            let (bits, len) = instruction(words, at, thumb);
            if bits == 0 {
                break;
            }
            let d = a32::decode_bytes(bits, thumb.thumb());
            if let Some((cond, delta, link, mode)) = d.branch() {
                pending.branch((at, thumb), delta, Mode::from(mode));
                if !link && cond >= 14 {
                    break;
                }
            } else if let Some((_, _, delta)) = d.compare_branch() {
                pending.add(crate::bits::index((offset(at)).wrapping_add(4).wrapping_add(delta)), Mode::Thumb);
            } else if d.ends_block() && d.condition >= 14 && !d.exchange().is_some_and(|(_, _, link)| link) {
                break;
            }
            if let Some(it) = d.it() {
                pending.it_targets(words, at + len, it);
                break;
            }
            let pos = e.n;
            e.at = at;
            e.count = 0;
            e.helper = false;
            e.arm_instruction(words, (thumb, bits), features);
            e.n = pos;
            at += len;
            if e.helper || d.branch().is_some_and(|(_, _, link, _)| link) || d.exchange().is_some_and(|(_, _, link)| link) {
                heads.add(at, thumb);
            }
        }
    }
}

fn site(k: usize) -> (usize, Mode) {
    if k < PAGE_WORDS {
        (4 * k, Mode::Arm)
    } else {
        (2 * (k - PAGE_WORDS), Mode::Thumb)
    }
}

impl Arm<'_, '_> {
    // Sample the path that reached the heat threshold, not both maps
    // (which also contain literals, padding and alternate decodings).
    // Follow a local back edge once so a threshold reached at the bottom
    // of a loop sees the whole loop. Probe the real lowering decisions.
    fn arm_hot(&mut self, words: &[u32; PAGE_WORDS], entry: u32, features: u64) -> bool {
        let thumb = Mode::from(entry & 1 != 0);
        let start = crate::bits::index(entry) & !1;
        let mut at = start;
        let mut helpers = 0;
        let mut total = 0;
        let pos = self.n;
        while at < 4096 && total < 32 {
            let (bits, len) = instruction(words, at, thumb);
            if bits == 0 {
                break;
            }
            total += 1;
            self.at = at;
            self.count = 0;
            helpers += usize::from(!self.arm_instruction(words, (thumb, bits), features));
            self.n = pos;
            let decoded = a32::decode_bytes(bits, thumb.thumb());
            if let Some((_, delta, link, mode)) = decoded.branch() {
                let target = crate::bits::index((offset(at)).wrapping_add(if thumb.thumb() { 4 } else { 8 }).wrapping_add(delta));
                if link || mode != thumb.thumb() || target >= start || at < start {
                    break;
                }
                at = target;
            } else if decoded.ends_block() {
                break;
            } else {
                at += len;
            }
            if at == start {
                break;
            }
        }
        // Short exits alone are too little evidence to blacklist a page.
        total < 4 || helpers * 2 <= total
    }

    fn arm_body(&mut self, source: Source, roots: WordSet) {
        // K is a byte offset with T in bit zero. A Thumb entry can start at
        // every halfword, including the back half of a wide instruction.
        // The common integer emitter uses locals F, A, B and R.
        self.locals(&[(3, I32), (3, I64)]);
        let sites = Sites::discover(self, source, roots);
        if !cfg!(armuser_shared_memory) {
            self.block(BLOCK);
        }
        self.block(LOOP);
        self.lp = self.open;
        self.arm_poll(Access::Load);
        self.block(LOOP);
        let (first, last) = self.arm_table_entries(&sites);
        for k in first..=last {
            if !sites.has(k) {
                continue;
            }
            self.end();
            self.arm_block(source, &sites, k);
        }
        self.end();
        self.end();
        if cfg!(armuser_shared_memory) {
            self.i32c(LEAVE);
        } else {
            self.ret(LEAVE);
            self.end();
            self.get(ST);
            self.get(CTX);
            self.get(ST);
            self.mem(I64_LOAD32_U, Self::arm_offset(15));
            self.i32c(0);
            self.link();
        }
        self.byte(END);
    }

    fn arm_table_entries(&mut self, sites: &Sites) -> (usize, usize) {
        let first = sites.0.as_flattened().iter().position(|&v| v != 0).unwrap_or(0) * 32;
        let last = sites.0.as_flattened().iter().rposition(|&v| v != 0).unwrap_or(0) * 32 + 31;
        let single = last < PAGE_WORDS || first >= PAGE_WORDS;
        if !single {
            arm_check_entry(self);
        }
        self.dispatch(
            (first, last),
            (|k| sites.has(k), |_, _| {}),
            (
                |e| {
                    Self::arm_table_index(e, first, single.then(|| Mode::from(first >= PAGE_WORDS)));
                },
                |e| {
                    if single {
                        arm_check_entry(e);
                    }
                },
            ),
        );
        (first, last)
    }
    fn arm_table_index(e: &mut E, first: usize, single_map: Option<Mode>) {
        e.get(K);
        if let Some(thumb) = single_map {
            // Rotate a mismatched entry tag above the table so a link in the other ISA lands on MISS.

            if thumb.thumb() {
                e.i32c(1);
                e.op(I32_XOR);
            }
            e.i32c(if thumb.thumb() { 1 } else { 2 });
            e.op(I32_ROTR);
            e.i32c(i64::from(offset(if thumb.thumb() { first - PAGE_WORDS } else { first })));
        } else {
            e.i32c(1);
            e.op(I32_SHR_U);
            e.i32c(i64::from(offset(PAGE_WORDS)));
            e.op(I32_ADD);
            e.get(K);
            e.i32c(2);
            e.op(I32_SHR_U);
            e.get(K);
            e.i32c(1);
            e.op(I32_AND);
            e.op(SELECT);
            e.i32c(i64::from(offset(first)));
        }
        e.op(I32_SUB);
    }
    fn arm_block(&mut self, source: Source, sites: &Sites, k: usize) {
        let Source { words, features, .. } = source;
        let (mut at, thumb) = site(k);
        self.count = 0;
        loop {
            self.at = at;
            let (bits, len) = instruction(words, at, thumb);
            #[cfg(armuser_a32_replay)]
            if thumb.thumb() {
                self.arm_replay_it(words, source.entry, features);
            }
            if !cfg!(armuser_a32_replay) && at + len > 4096 {
                self.arm_exit(0, 0);
                self.ret(INTERP);
                break;
            }
            if bits == 0 && self.count != 0 {
                self.arm_exit(0, 0);
                self.ret(LEAVE);
                break;
            }
            if !self.arm_instruction(words, (thumb, bits), features) {
                break;
            }
            let d = a32::decode_bytes(bits, thumb.thumb());
            if d.it().is_some() || d.ends_block() && d.condition >= 14 && d.compare_branch().is_none() {
                break;
            }
            if self.arm_fallthrough(&mut at, len, (k, sites)) {
                break;
            }
        }
    }
    fn arm_fallthrough(&mut self, at: &mut usize, len: usize, (k, sites): (usize, &Sites)) -> bool {
        *at += len;
        self.count += 1;
        if cfg!(armuser_a32_replay) {
            self.arm_exit(offset(len), 0);
            self.ret(LEAVE);
            return true;
        }
        if *at == 4096 {
            self.arm_cross(offset(len), 0);
            return true;
        }
        let next = index(*at, site(k).1);
        if sites.has(next) {
            self.e.acct_const(self.count);
            let skip = (k + 1..next).filter(|&i| sites.has(i)).count();
            if skip != 0 {
                self.op(BR);
                self.u(u64::from(offset(skip)));
            }
            return true;
        }
        false
    }
    pub(super) fn arm_helper(&mut self) {
        self.arm_call(Access::Load);
    }

    pub(super) fn arm_call(&mut self, access: Access) {
        self.helper = true;
        if self.it != 0 {
            self.arm_set_it(self.it);
        }
        self.arm_exit(0, 0);
        self.get(ST);
        self.get(CTX);
        self.e.i32c(i64::from(offset(self.at >> 1)));
        self.get(ST);
        self.mem(I64_LOAD32_U, Self::arm_offset(15));
        self.op(CALL);
        self.u(STEP);
        self.set(K);
        if access.store() {
            self.arm_poll(Access::Store);
            self.op(BR);
            self.e.u(u64::from((self.e.open - self.e.lp).saturating_sub(1)));
        } else {
            self.br_loop();
        }
    }

    pub(super) fn arm_page_end(&mut self, end: usize) {
        if end == 4096 {
            // A relocated page can end at 2^32, where only a taken branch has a successor.
            self.get(CTX);
            self.mem(I32_LOAD, ctx!(base));
            self.i32c(-4096);
            self.op(I32_EQ);
            self.block(IF);
            self.arm_helper();
            self.end();
        }
    }

    fn arm_instruction(&mut self, words: &[u32; PAGE_WORDS], (thumb, bits): (Mode, u32), features: u64) -> bool {
        let len = thumb.len(bits);
        if bits != 0 && self.at + len <= 4096 {
            self.arm_page_end(self.at + len);
            let i = a32::decode_bytes(bits, thumb.thumb());
            if let Some(it) = i.it() {
                self.arm_it(words, it, features);
                return true;
            }
            if self.arm_op(i, (thumb, bits), features) {
                return true;
            }
        }
        self.arm_helper();
        false
    }

    pub(super) fn arm_op(&mut self, i: a32::Instruction, (thumb, bits): (Mode, u32), features: u64) -> bool {
        let local_flags = core::mem::take(&mut self.local_flags) && self.count != 0 && self.it == 0;
        if let Some((cond, mut m)) = i.multiply() {
            if self.it != 0 && m.flags == Flags::OutsideIt {
                m.flags = Flags::Never;
            }
            self.arm_multiply(cond, m);
            return true;
        }
        self.arm_flow((thumb, bits), i, if local_flags { FlagSource::Local } else { FlagSource::State })
            || self.arm_data_instruction(i, thumb)
            || i.multiple().is_some_and(|(cond, t)| self.arm_multiple(cond, t))
            || i.transfer().is_some_and(|(cond, t)| self.arm_transfer(cond, t, thumb))
            || self.arm_dual(i, thumb)
            || self.arm_bits(i)
            || self.arm_vector(i, thumb, features)
    }

    pub(super) fn arm_pc(&mut self, thumb: Mode) {
        self.arm_addr(thumb.bias());
    }

    pub(super) fn arm_source(&mut self, reg: u8, thumb: Mode) {
        if reg == 15 {
            self.arm_pc(thumb);
        } else {
            self.arm_reg(reg);
        }
    }
    pub(super) fn arm_addr(&mut self, step: u32) {
        self.get(CTX);
        self.mem(I32_LOAD, ctx!(base));
        self.e.i32c(i64::from(offset(self.at).wrapping_add(step).cast_signed()));
        self.op(I32_ADD);
    }
    pub(super) fn arm_exit(&mut self, step: u32, retired: u32) {
        self.get(ST);
        self.arm_addr(step);
        self.mem(I32_STORE, Self::arm_offset(15));
        self.e.acct_const(self.count + retired);
    }
    fn arm_poll(&mut self, access: Access) {
        if access.store() {
            // A store can retire its own pinned page. Keep CODE pending until the next checkpoint, as on interpreter fallthrough.
            self.must_stop_at(crate::jit::emit::Budget::Caller);
            self.i32c(i64::from((!crate::state::ATTN_CODE).cast_signed()));
            self.op(I32_AND);
        } else {
            self.must_stop();
        }
        self.block(IF);
        self.ret(LEAVE);
        self.end();
    }

    pub(super) fn arm_offset(reg: u8) -> u32 {
        offset(core::mem::offset_of!(a32::State, r)) + 4 * u32::from(reg)
    }

    pub(super) fn arm_reg(&mut self, reg: u8) {
        self.get(ST);
        self.mem(I32_LOAD, Self::arm_offset(reg));
    }

    pub(super) fn arm_condition(&mut self, cond: u8) {
        if cond < 14 {
            self.get(ST);
            self.mem(I32_LOAD, APSR_OFFSET);
            self.set(F);
            self.arm_local_condition(cond);
        }
    }

    pub(super) fn arm_local_condition(&mut self, cond: u8) {
        self.packed_cond(cond >> 1, FlagSource::Local);
        if cond & 1 != 0 {
            self.op(I32_EQZ);
        }
        self.block(IF);
    }
}

fn arm_check_entry(e: &mut E) {
    e.get(K);
    e.i32c(i64::from(a32::State::HELPER_LEAVE));
    e.op(I32_GE_U);
    e.block(IF);
    // Helpers encode LEAVE and INTERP above the page's entry range.
    e.get(K);
    e.i32c(i64::from(a32::State::HELPER_LEAVE));
    e.op(I32_SUB);
    e.op(RETURN);
    e.end();
}

// ARM has already published PC and the count. Only aligned targets outside IT can enter a page.
// A link starts a new helper window and tags the byte offset with the instruction set.
pub(in crate::jit) fn link(e: &mut E) {
    e.link_body(
        None,
        (|_, _| {}, |_, _| {}),
        (
            |e, a| {
                e.get(a);
                e.op(I32_WRAP_I64);
                e.i32c(3);
                e.get(ST);
                e.mem(I32_LOAD8_U, crate::a32::THUMB_OFFSET);
                e.op(I32_SHR_U);
                e.op(I32_AND);
                e.get(ST);
                e.mem(I32_LOAD8_U, crate::a32::IT_OFFSET);
                e.op(I32_OR);
                e.op(I32_EQZ);
            },
            |e| {
                e.op(I32_WRAP_I64);
                e.i32c(4095);
                e.op(I32_AND);
                e.get(ST);
                e.mem(I32_LOAD8_U, crate::a32::THUMB_OFFSET);
                e.op(I32_OR);
                e.get(CTX);
                e.get(CTX);
                e.mem(I64_LOAD, ctx!(used));
                e.mem(I64_STORE, ctx!(arm_window));
                e.get(CTX);
                e.i32c(0);
                e.mem(I32_STORE, ctx!(arm_helpers));
            },
        ),
    );
}

fn encoder(buf: &mut [u8], n: usize, base: u64, frames: crate::jit::key::Frames) -> E<'_> {
    E {
        b: buf,
        n,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        sites: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        acc: 0,
        r_reg: None,
        base,
        frames: frames.0,
        pieces: None,
        inline_access: false,
    }
}
impl<'e, 'b> Arm<'e, 'b> {
    fn new(e: &'e mut E<'b>, #[cfg(armuser_a32_replay)] replay_it: u8) -> Self {
        Self {
            e,
            at: 0,
            count: 0,
            helper: false,
            local_flags: false,
            it: 0,
            #[cfg(armuser_a32_replay)]
            replay_it,
        }
    }
}
pub(in crate::jit) fn compile_arm(
    m: &mut Mem,
    (page, base, w): (PageHead<'_>, u64, Worker),
    state: &a32::State,
    replacing: Option<u32>,
) -> Option<(u32, u32)> {
    let entry = state.entry();
    let engine = m.engine();
    let recording = engine.jit.record.load(Relaxed);
    let _loading = Loading::begin(engine, w);
    let mut words = [0; PAGE_WORDS];
    if engine.arm_page(base, Some(&mut words))?.addr() != page.addr() {
        return None;
    }
    let frames = m.frame_view().1 != 0;
    let mut buf = Block::<u8>::zeroed(if cfg!(armuser_a32_replay) { 32768 } else { MODULE_BYTES })?;
    let (sec, start) = arm_prefix(&mut buf, crate::jit::key::Frames(frames))?;
    let mut e = encoder(&mut buf, start + 5, base, crate::jit::key::Frames(frames));
    let mut arm = Arm::new(
        &mut e,
        #[cfg(armuser_a32_replay)]
        state.replay_it(),
    );
    if replacing.is_none() && !cfg!(armuser_a32_replay) && !arm.arm_hot(&words, entry, engine.arm_features) {
        engine.jit.bump(REFUSED, 1);
        return None;
    }
    arm.arm_body(Source { words: &words, entry, extending: replacing.is_some(), features: engine.arm_features }, requested(page, w));
    patch_size(e.b, start, e.n)?;
    patch_size(e.b, sec, e.n)?;
    let (lo, hi) = crate::jit::key::arm_key(&words, engine.arm_features, crate::jit::key::Frames(frames));
    arm_section(&mut e, lo, hi);
    if !e.ok {
        engine.jit.bump(REFUSED, 1);
        return None;
    }
    let code = e.b.get(..e.n)?;
    let slot = load(engine, code, (1, u64::from(replacing.unwrap_or(0))), w).map_err(|reason| engine.jit.bump(reason, 1)).ok()?;
    engine.jit.hold(u64::from(offset(e.n)));
    engine.jit.bump(COMPILED, 1);
    if recording {
        crate::api::jit_recorded(engine, lo, hi, base, code, &words);
    }
    Some((slot, offset(e.n)))
}

fn arm_prefix(buf: &mut [u8], frames: crate::jit::key::Frames) -> Option<(usize, usize)> {
    prefix(
        buf,
        1,
        crate::jit::container::Module {
            frames,
            pieces: None,
            recording: crate::jit::container::Recording(false),
            target: crate::jit::container::Target::Arm,
        },
    )
}
fn arm_section(e: &mut E, lo: u64, hi: u64) {
    const CUSTOM_SECTION: u8 = 0;
    const KEY_SECTION_BYTES: u8 = 21;
    const NAME_BYTES: u8 = 3;
    const ARM_KEY_VERSION: u8 = 2;
    e.byte(CUSTOM_SECTION);
    e.byte(KEY_SECTION_BYTES);
    e.byte(NAME_BYTES);
    for b in *b"arm" {
        e.byte(b);
    }
    e.byte(ARM_KEY_VERSION);
    for b in lo.to_le_bytes().into_iter().chain(hi.to_le_bytes()) {
        e.byte(b);
    }
}

#[cfg(test)]
fn probe(first: u32, second: u32, entry: u32) -> (Sites, usize) {
    let mut words = [0; PAGE_WORDS];
    words[0] = first;
    words[1] = second;
    let buf = &mut [0; 4096];
    let mut e = encoder(buf, 0, 0, crate::jit::key::Frames(false));
    let mut arm = Arm::new(
        &mut e,
        #[cfg(armuser_a32_replay)]
        0,
    );
    let features = crate::features::arm::all();
    let source = Source { words: &words, entry, extending: false, features };
    let sites = Sites::discover(&mut arm, source, WordSet::default());
    arm.arm_body(source, WordSet::default());
    assert!(e.ok);
    let end = e.n;
    e.get(ST);
    e.mem(I32_LOAD, APSR_OFFSET);
    let load = e.b.get(end..e.n).unwrap_or_default();
    let loads = e.b.get(..end).unwrap_or_default().windows(load.len().max(1)).filter(|w| *w == load).count();
    (sites, loads)
}

#[cfg(test)]
#[test]
fn branch_sites() {
    // IT EQ; B +4. The target and the skipped path are both entries.
    let (sites, _) = probe(0xe002_bf08, 0, 1);
    assert!(sites.has(index(10, Mode::Thumb)));
    assert!(sites.has(index(4, Mode::Thumb)));
}

#[cfg(test)]
#[test]
fn compare_branch() {
    // CMP followed by BNE. Only the merge of the preserved APSR bits needs a load.
    assert_eq!(probe(0xe350_0000, 0x1aff_fffd, 0).1, 1);
    assert_eq!(probe(0xd1fd_2800, 0, 1).1, 1);
    // A branch to itself is also an entry and must reload APSR.
    assert_eq!(probe(0xe350_0000, 0x1aff_fffe, 0).1, 2);
    // TST preserves V, so BVS must read the merged flags.
    assert_eq!(probe(0xe310_0001, 0x6aff_fffd, 0).1, 3);
    assert_eq!(probe(0x0350_0000, 0x1aff_fffd, 0).1, 3);
}

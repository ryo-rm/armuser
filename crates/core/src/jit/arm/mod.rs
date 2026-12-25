// A single page dispatcher for ARM and Thumb. Entry with live ITSTATE
// stays in the interpreter. Only the private IT path suppresses OutsideIt flags.
mod bits;
mod data;
mod flow;
mod it;
mod mem;
mod vector;

use super::container::{insert, load, patch_size, prefix, requested, WordSet, MODULE_BYTES};
use super::emit::{A, B, CTX, E, F, HA, INTERP, K, LEAVE, R, READ, ST, START, WIDE, WRITE};
use super::stats::{COMPILED, REFUSED};
use super::JitCtx;
use super::{Loading, Worker};
use crate::a32::{self, Count, Data, Destination, Direction, Flags, Operand, Transfer, APSR_OFFSET};
use crate::engine::{Block, PageHead};
use crate::state::PAGE_WORDS;
use crate::vmem::Mem;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::Ordering::Relaxed;

struct Arm<'e, 'b> {
    e: &'e mut E<'b>,
    at: usize,
    count: u32,
    helper: bool,
    local_flags: bool,
    it: u8,
    #[cfg(armuser_a32_replay)]
    replay_it: u8,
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

fn index(at: usize, thumb: bool) -> usize {
    if thumb {
        PAGE_WORDS + at / 2
    } else {
        at / 4
    }
}

fn instruction(words: &[u32; PAGE_WORDS], at: usize, thumb: bool) -> (u32, usize) {
    let mut bits = words.get(at / 4).copied().unwrap_or(0);
    if at & 2 != 0 {
        bits = bits >> 16 | words.get(at / 4 + 1).copied().unwrap_or(0) << 16;
    }
    if thumb && (bits as u16) < 0xe800 {
        (bits & 65535, 2)
    } else {
        (bits, 4)
    }
}

impl Sites {
    fn add(&mut self, at: usize, thumb: bool) -> bool {
        if at >= 4096 {
            return false;
        }
        let k = index(at, thumb);
        self.0.get_mut(k / PAGE_WORDS).is_some_and(|set| insert(set, k % PAGE_WORDS))
    }

    fn has(&self, k: usize) -> bool {
        self.0.get(k / PAGE_WORDS).is_some_and(|set| set[k % PAGE_WORDS / 32] >> (k % 32) & 1 != 0)
    }

    fn branch(&mut self, at: usize, thumb: bool, delta: u32, mode: bool) {
        let bias = if !thumb {
            8
        } else if mode {
            4
        } else {
            4 - (at as u32 & 2)
        };
        self.add((at as u32).wrapping_add(bias).wrapping_add(delta) as usize, mode);
    }

    fn discover(e: &mut Arm<'_, '_>, features: u64, words: &[u32; PAGE_WORDS], entry: u32, roots: WordSet, extending: bool) -> Self {
        let mut live = Self::default();
        let mut heads = Self::default();
        let mut pending = Self::default();
        let thumb = entry & 1 != 0;
        pending.add(entry as usize & !1, thumb);
        if cfg!(armuser_a32_replay) {
            // The recorder installs at most 36 bytes including successors.
            let start = entry as usize & !3;
            for at in (start..start + 36).step_by(if thumb { 2 } else { 4 }) {
                live.add(at, thumb);
            }
            return live;
        }
        for (i, mut bits) in roots.into_iter().enumerate() {
            while bits != 0 {
                let at = (32 * i + bits.trailing_zeros() as usize) * 4;
                bits &= bits - 1;
                if !thumb || extending {
                    pending.add(at, false);
                }
                if thumb || extending {
                    pending.add(at, true);
                    pending.add(at + 2, true);
                }
            }
        }
        // As for A64, walk each reachable instruction once, following
        // local direct targets, fallthrough and return sites.
        while let Some((i, bits)) = pending.0.iter_mut().flatten().enumerate().find(|(_, x)| **x != 0) {
            let k = i * 32 + bits.trailing_zeros() as usize;
            *bits &= *bits - 1;
            let (mut at, thumb) = site(k);
            heads.add(at, thumb);
            while live.add(at, thumb) {
                let (bits, len) = instruction(words, at, thumb);
                if bits == 0 {
                    break;
                }
                let d = a32::decode_bytes(bits, thumb);
                if let Some((cond, delta, link, mode)) = d.branch() {
                    pending.branch(at, thumb, delta, mode);
                    if !link && cond >= 14 {
                        break;
                    }
                } else if let Some((_, _, delta)) = d.compare_branch() {
                    pending.add((at as u32).wrapping_add(4).wrapping_add(delta) as usize, true);
                } else if d.ends_block() && d.condition >= 14 && !d.exchange().is_some_and(|(_, _, link)| link) {
                    break;
                }
                if let Some(it) = d.it() {
                    at += len;
                    for remaining in (0..(4 - it.trailing_zeros())).rev() {
                        let (bits, len) = instruction(words, at, true);
                        if remaining == 0 && at + len <= 4096 {
                            if let Some((_, delta, _, mode)) = a32::decode_bytes(bits, true).branch() {
                                pending.branch(at, true, delta, mode);
                            }
                        }
                        at += len;
                    }
                    pending.add(at, true);
                    break;
                }
                let pos = e.n;
                e.at = at;
                e.count = 0;
                e.helper = false;
                e.arm_instruction(words, at, thumb, bits, features);
                e.n = pos;
                at += len;
                if e.helper || d.branch().is_some_and(|(_, _, link, _)| link) || d.exchange().is_some_and(|(_, _, link)| link) {
                    heads.add(at, thumb);
                }
            }
        }
        heads
    }
}

fn site(k: usize) -> (usize, bool) {
    if k < PAGE_WORDS {
        (4 * k, false)
    } else {
        (2 * (k - PAGE_WORDS), true)
    }
}

impl Arm<'_, '_> {
    // Sample the path that reached the heat threshold, not both maps
    // (which also contain literals, padding and alternate decodings).
    // Follow a local back edge once so a threshold reached at the bottom
    // of a loop sees the whole loop. Probe the real lowering decisions.
    fn arm_hot(&mut self, words: &[u32; PAGE_WORDS], entry: u32, features: u64) -> bool {
        let thumb = entry & 1 != 0;
        let start = entry as usize & !1;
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
            helpers += usize::from(!self.arm_instruction(words, at, thumb, bits, features));
            self.n = pos;
            let decoded = a32::decode_bytes(bits, thumb);
            if let Some((_, delta, link, mode)) = decoded.branch() {
                let target = (at as u32).wrapping_add(if thumb { 4 } else { 8 }).wrapping_add(delta) as usize;
                if link || mode != thumb || target >= start || at < start {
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

    fn arm_body(&mut self, words: &[u32; PAGE_WORDS], entry: u32, roots: WordSet, extending: bool, features: u64) {
        // K is a byte offset with T in bit zero. A Thumb entry can start at
        // every halfword, including the back half of a wide instruction.
        // The common integer emitter uses locals F, A, B and R.
        for byte in [2, 3, 0x7f, 3, 0x7e] {
            self.byte(byte);
        }
        let sites = Sites::discover(self, features, words, entry, roots, extending);
        if !cfg!(armuser_shared_memory) {
            self.block(0x02);
        }
        self.block(0x03);
        self.lp = self.open;
        self.arm_poll(false);
        self.block(0x03);
        let first = sites.0.as_flattened().iter().position(|&v| v != 0).unwrap_or(0) * 32;
        let last = sites.0.as_flattened().iter().rposition(|&v| v != 0).unwrap_or(0) * 32 + 31;
        let single = last < PAGE_WORDS || first >= PAGE_WORDS;
        if !single {
            arm_check_entry(self);
        }
        self.dispatch(
            first,
            last,
            |k| sites.has(k),
            |_, _| {},
            |e| {
                e.get(K);
                if single {
                    // Rotate a mismatched entry tag above the table so a link in the other ISA lands on MISS.
                    let thumb = first >= PAGE_WORDS;
                    if thumb {
                        e.i32c(1);
                        e.op(0x73);
                    }
                    e.i32c(if thumb { 1 } else { 2 });
                    e.op(0x78);
                    e.i32c(if thumb { first - PAGE_WORDS } else { first } as i64);
                } else {
                    e.i32c(1);
                    e.op(0x76);
                    e.i32c(PAGE_WORDS as i64);
                    e.op(0x6a);
                    e.get(K);
                    e.i32c(2);
                    e.op(0x76);
                    e.get(K);
                    e.i32c(1);
                    e.op(0x71);
                    e.op(0x1b);
                    e.i32c(first as i64);
                }
                e.op(0x6b);
            },
            |e| {
                if single {
                    arm_check_entry(e);
                }
            },
        );
        for k in first..=last {
            if !sites.has(k) {
                continue;
            }
            self.end();
            let (mut at, thumb) = site(k);
            self.count = 0;
            loop {
                self.at = at;
                let (bits, len) = instruction(words, at, thumb);
                #[cfg(armuser_a32_replay)]
                if thumb {
                    self.arm_replay_it(words, entry, features);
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
                if !self.arm_instruction(words, at, thumb, bits, features) {
                    break;
                }
                let d = a32::decode_bytes(bits, thumb);
                if d.it().is_some() || d.ends_block() && d.condition >= 14 && d.compare_branch().is_none() {
                    break;
                }
                at += len;
                self.count += 1;
                if cfg!(armuser_a32_replay) {
                    self.arm_exit(len as u32, 0);
                    self.ret(LEAVE);
                    break;
                }
                if at == 4096 {
                    self.arm_cross(len as u32, 0);
                    break;
                }
                let next = index(at, thumb);
                if sites.has(next) {
                    self.e.acct_const(self.count);
                    let skip = (k + 1..next).filter(|&i| sites.has(i)).count();
                    if skip != 0 {
                        self.op(0x0c);
                        self.u(skip as u64);
                    }
                    break;
                }
            }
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
            self.mem(0x35, Self::arm_offset(15));
            self.i32c(0);
            self.link();
        }
        self.byte(0x0b);
    }

    fn arm_helper(&mut self) {
        self.arm_call(false);
    }

    fn arm_call(&mut self, store: bool) {
        self.helper = true;
        if self.it != 0 {
            self.arm_set_it(self.it);
        }
        self.arm_exit(0, 0);
        self.get(ST);
        self.get(CTX);
        self.e.i32c((self.at >> 1) as i64);
        self.get(ST);
        self.mem(0x35, Self::arm_offset(15));
        self.op(0x10);
        self.u(0);
        self.set(K);
        if store {
            self.arm_poll(true);
            self.op(0x0c);
            self.e.u((self.e.open - self.e.lp).saturating_sub(1) as u64);
        } else {
            self.br_loop();
        }
    }

    fn arm_page_end(&mut self, end: usize) {
        if end == 4096 {
            // A relocated page can end at 2^32, where only a taken branch has a successor.
            self.get(CTX);
            self.mem(0x28, ctx!(base));
            self.i32c(-4096);
            self.op(0x46);
            self.block(0x04);
            self.arm_helper();
            self.end();
        }
    }

    fn arm_instruction(&mut self, words: &[u32; PAGE_WORDS], offset: usize, thumb: bool, bits: u32, features: u64) -> bool {
        let len = if thumb && (bits as u16) < 0xe800 { 2 } else { 4 };
        if bits != 0 && offset + len <= 4096 {
            self.arm_page_end(offset + len);
            let i = a32::decode_bytes(bits, thumb);
            if let Some(it) = i.it() {
                self.arm_it(words, it, features);
                return true;
            }
            if self.arm_op(i, thumb, bits, features) {
                return true;
            }
        }
        self.arm_helper();
        false
    }

    fn arm_op(&mut self, i: a32::Instruction, thumb: bool, bits: u32, features: u64) -> bool {
        let local_flags = core::mem::take(&mut self.local_flags) && self.count != 0 && self.it == 0;
        if let Some((cond, mut m)) = i.multiply() {
            if self.it != 0 && m.flags == Flags::OutsideIt {
                m.flags = Flags::Never;
            }
            self.arm_multiply(cond, m);
            return true;
        }
        self.arm_flow(thumb, bits, i, local_flags)
            || self.arm_data_instruction(i, thumb)
            || i.multiple().is_some_and(|(cond, t)| self.arm_multiple(cond, t))
            || i.transfer().is_some_and(|(cond, t)| self.arm_transfer(cond, t, thumb))
            || self.arm_dual(i, thumb)
            || self.arm_bits(i)
            || self.arm_vector(i, thumb, features)
    }

    fn arm_pc(&mut self, thumb: bool) {
        self.arm_addr(if thumb { 4 } else { 8 });
    }

    fn arm_source(&mut self, reg: u8, thumb: bool) {
        if reg == 15 {
            self.arm_pc(thumb);
        } else {
            self.arm_reg(reg);
        }
    }
    fn arm_addr(&mut self, step: u32) {
        self.get(CTX);
        self.mem(0x28, ctx!(base));
        self.e.i32c(i64::from((self.at as u32).wrapping_add(step) as i32));
        self.op(0x6a);
    }
    fn arm_exit(&mut self, step: u32, retired: u32) {
        self.get(ST);
        self.arm_addr(step);
        self.mem(0x36, Self::arm_offset(15));
        self.e.acct_const(self.count + retired);
    }
    fn arm_poll(&mut self, store: bool) {
        if store {
            // A store can retire its own pinned page. Keep CODE pending until the next checkpoint, as on interpreter fallthrough. The end
            // of an activation is not one: only the caller's budget stops here.
            self.must_stop_at(true);
            self.i32c(i64::from(!crate::state::ATTN_CODE as i32));
            self.op(0x71);
        } else {
            self.must_stop();
        }
        self.block(0x04);
        self.ret(LEAVE);
        self.end();
    }

    fn arm_offset(reg: u8) -> u32 {
        core::mem::offset_of!(a32::State, r) as u32 + 4 * u32::from(reg)
    }

    fn arm_reg(&mut self, reg: u8) {
        self.get(ST);
        self.mem(0x28, Self::arm_offset(reg));
    }

    fn arm_condition(&mut self, cond: u8) {
        if cond < 14 {
            self.get(ST);
            self.mem(0x28, APSR_OFFSET);
            self.set(F);
            self.arm_local_condition(cond);
        }
    }

    fn arm_local_condition(&mut self, cond: u8) {
        self.packed_cond(cond >> 1, true);
        if cond & 1 != 0 {
            self.op(0x45);
        }
        self.block(0x04);
    }
}

fn arm_check_entry(e: &mut E) {
    e.get(K);
    e.i32c(i64::from(a32::State::HELPER_LEAVE));
    e.op(0x4f);
    e.block(0x04);
    // Helpers encode LEAVE and INTERP above the page's entry range.
    e.get(K);
    e.i32c(i64::from(a32::State::HELPER_LEAVE));
    e.op(0x6b);
    e.op(0x0f);
    e.end();
}

// ARM has already published PC and the count. Only aligned targets outside IT can enter a page.
// A link starts a new helper window and tags the byte offset with the instruction set.
pub(super) fn link(e: &mut E) {
    e.link_body(
        None,
        |_, _| {},
        |_, _| {},
        |e, a| {
            e.get(a);
            e.op(0xa7);
            e.i32c(3);
            e.get(ST);
            e.mem(0x2d, crate::a32::THUMB_OFFSET);
            e.op(0x76);
            e.op(0x71);
            e.get(ST);
            e.mem(0x2d, crate::a32::IT_OFFSET);
            e.op(0x72);
            e.op(0x45);
        },
        |e| {
            e.op(0xa7);
            e.i32c(4095);
            e.op(0x71);
            e.get(ST);
            e.mem(0x2d, crate::a32::THUMB_OFFSET);
            e.op(0x72);
            e.get(CTX);
            e.get(CTX);
            e.mem(0x29, ctx!(used));
            e.mem(0x37, ctx!(arm_window));
            e.get(CTX);
            e.i32c(0);
            e.mem(0x36, ctx!(arm_helpers));
        },
    );
}

pub(super) fn compile_arm(m: &mut Mem, page: PageHead<'_>, base: u64, w: Worker, state: &a32::State, replacing: Option<u32>) -> Option<(u32, u32)> {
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
    let (sec, start) = prefix(&mut buf, frames, 1, None, false, true)?;
    let mut e = E {
        b: &mut buf,
        n: start + 5,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        base,
        frames,
        pieces: None,
        inline_access: false,
    };
    let mut arm = Arm {
        e: &mut e,
        at: 0,
        count: 0,
        helper: false,
        local_flags: false,
        it: 0,
        #[cfg(armuser_a32_replay)]
        replay_it: state.replay_it(),
    };
    if replacing.is_none() && !cfg!(armuser_a32_replay) && !arm.arm_hot(&words, entry, engine.arm_features) {
        engine.jit.bump(REFUSED, 1);
        return None;
    }
    arm.arm_body(&words, entry, requested(page, w), replacing.is_some(), engine.arm_features);
    patch_size(e.b, start, e.n)?;
    patch_size(e.b, sec, e.n)?;
    let (lo, hi) = super::key::arm_key(&words, engine.arm_features, frames);
    e.byte(0);
    e.byte(21);
    e.byte(3);
    for b in *b"arm" {
        e.byte(b);
    }
    e.byte(2);
    for b in lo.to_le_bytes().into_iter().chain(hi.to_le_bytes()) {
        e.byte(b);
    }
    if !e.ok {
        engine.jit.bump(REFUSED, 1);
        return None;
    }
    let code = e.b.get(..e.n)?;
    let slot = load(engine, code, 1, u64::from(replacing.unwrap_or(0)), w).map_err(|reason| engine.jit.bump(reason, 1)).ok()?;
    engine.jit.hold(e.n as u64);
    engine.jit.bump(COMPILED, 1);
    if recording {
        crate::api::jit_recorded(engine, lo, hi, base, code, &words);
    }
    Some((slot, e.n as u32))
}

#[cfg(test)]
fn probe(first: u32, second: u32, entry: u32) -> (Sites, usize) {
    let mut words = [0; PAGE_WORDS];
    words[0] = first;
    words[1] = second;
    let buf = &mut [0; 4096];
    let mut e = E {
        b: buf,
        n: 0,
        ok: true,
        open: 0,
        lp: 0,
        operand_site: 0,
        span_local: 0,
        portable: false,
        lvl: [0; PAGE_WORDS],
        g_ok: false,
        base: 0,
        frames: false,
        pieces: None,
        inline_access: false,
    };
    let mut arm = Arm {
        e: &mut e,
        at: 0,
        count: 0,
        helper: false,
        local_flags: false,
        it: 0,
        #[cfg(armuser_a32_replay)]
        replay_it: 0,
    };
    let features = crate::features::arm::all();
    let sites = Sites::discover(&mut arm, features, &words, entry, WordSet::default(), false);
    arm.arm_body(&words, entry, WordSet::default(), false, features);
    assert!(e.ok);
    let end = e.n;
    e.get(ST);
    e.mem(0x28, APSR_OFFSET);
    let load = &e.b[end..e.n];
    let loads = e.b[..end].windows(load.len()).filter(|w| *w == load).count();
    (sites, loads)
}

#[cfg(test)]
#[test]
fn branch_sites() {
    // IT EQ; B +4. The target and the skipped path are both entries.
    let (sites, _) = probe(0xe002_bf08, 0, 1);
    assert!(sites.has(index(10, true)));
    assert!(sites.has(index(4, true)));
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

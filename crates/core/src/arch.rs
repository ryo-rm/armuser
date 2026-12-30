#![forbid(unsafe_code)]

use crate::engine::{Chunk, Cursor, Page, Record, Regs};
use crate::run::Exit;
use crate::state::{Flow, RawEvent};
use crate::vmem::Mem;

#[derive(Default)]
pub(crate) struct A64;

pub(crate) enum Fetch<'c, I: Record> {
    Cached(Chunk<'c, I>),
    #[cfg(feature = "aarch32")]
    Single(I),
}

pub(crate) trait Isa {
    type State;
    type Insn: Record;
    fn pc(st: &Self::State) -> u64;
    fn aligned(st: &Self::State, pc: u64) -> bool;
    fn load<'c>(chunk: Chunk<'c, Self::Insn>, off: u64, st: &Self::State) -> Option<&'c Self::Insn>;
    fn decoded<'c>(st: &Self::State, m: &Mem, page: Page<'c, Self::Insn>, pc: u64) -> Option<Chunk<'c, Self::Insn>>;
}

pub(crate) struct Machine<'a, 'm, S> {
    pub(crate) st: &'a mut S,
    pub(crate) m: &'a mut Mem<'m>,
}

// A chunk borrows its cursor. A checkpoint needs that cursor exclusively,
// so the loop must discard both the chunk and its base before reusing it.
#[derive(Clone, Copy)]
pub(crate) struct Window<'c, I: Record> {
    pub(crate) chunk: Chunk<'c, I>,
    pub(crate) base: u64,
}

pub(crate) struct Straight<'a> {
    pub(crate) pc: &'a mut u64,
    pub(crate) next: &'a mut u64,
    pub(crate) n: &'a mut u64,
}

pub(crate) struct Step<'a, 'r> {
    pub(crate) pc: u64,
    pub(crate) next: &'a mut u64,
    pub(crate) shown: Option<&'a mut Regs<'r>>,
}

pub(crate) struct FetchAt<'c, 'r> {
    pub(crate) cur: &'c Cursor<'r>,
    pub(crate) pc: u64,
    #[cfg(all(armuser_a32_replay, feature = "aot"))]
    pub(crate) replay_entry: bool,
}

#[cfg(feature = "aot")]
pub(crate) struct Entry<'a, 'c, I: Record> {
    pub(crate) page: Page<'c, I>,
    pub(crate) base: u64,
    pub(crate) pc: u64,
    pub(crate) used: &'a mut u64,
    pub(crate) limit: u64,
}

pub(crate) trait Exec: Isa {
    fn straight<'c>(&mut self, machine: Machine<Self::State>, window: Window<'c, Self::Insn>, progress: Straight) -> (Option<&'c Self::Insn>, Flow);
    fn step<const EXACT: bool>(&mut self, ins: &Self::Insn, machine: Machine<Self::State>, step: Step) -> Flow;
}

#[cfg(feature = "aot")]
pub(crate) enum Entered {
    No,
    Interp,
    Boundary,
    #[cfg(feature = "aarch32")]
    Stop,
    #[cfg(armuser_a32_replay)]
    Unavailable,
}

pub(crate) trait Arch: Exec + Default {
    const VARIABLE: bool;
    fn checkpoint(&mut self) {}
    #[inline(always)]
    fn distance(start: u64, end: u64) -> u64 {
        if Self::VARIABLE {
            0
        } else {
            end.wrapping_sub(start) >> Self::Insn::POSITION_SHIFT
        }
    }
    fn boundary(bstart: u64, pc: u64) -> bool;
    #[cfg(armuser_a32_replay)]
    const REPLAY_ENTRY: bool;
    fn bad(i: &Self::Insn) -> Option<u32>;
    fn block_len(page: Page<'_, Self::Insn>, start: usize) -> u32;
    fn fetch_far<'c>(&mut self, m: &mut Mem, st: &Self::State, at: FetchAt<'c, '_>) -> Result<Fetch<'c, Self::Insn>, Exit>;
    fn hostcall(st: &mut Self::State, m: &mut Mem, pc: u64, ran: u64) -> RawEvent;
    fn finish(self, machine: Machine<Self::State>, pc: u64, exit: Exit) -> RawEvent;
    #[cfg(feature = "aot")]
    fn compiled(&mut self, machine: Machine<Self::State>, entry: Entry<Self::Insn>, cache: &mut crate::jit::ContextCache) -> Entered;
}

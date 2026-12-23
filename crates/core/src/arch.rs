use super::Exit;
use crate::engine::{Chunk, Cursor, Page, Record, Regs};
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

pub(crate) trait Exec: Isa {
    fn straight<'c>(
        &mut self,
        chunk: Chunk<'c, Self::Insn>,
        cbase: u64,
        pc: &mut u64,
        next: &mut u64,
        st: &mut Self::State,
        m: &mut Mem,
        n: &mut u64,
    ) -> (Option<&'c Self::Insn>, Flow);
    fn step<const EXACT: bool>(
        &mut self,
        ins: &Self::Insn,
        st: &mut Self::State,
        m: &mut Mem,
        pc: u64,
        next: &mut u64,
        shown: &mut Option<&mut Regs>,
    ) -> Flow;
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
    fn fetch_far<'c>(&mut self, m: &mut Mem, cur: &'c Cursor, pc: u64, st: &Self::State, replay_entry: bool) -> Result<Fetch<'c, Self::Insn>, Exit>;
    fn hostcall(st: &mut Self::State, m: &mut Mem, pc: u64, ran: u64) -> RawEvent;
    fn finish(self, st: &mut Self::State, m: &mut Mem, pc: u64, exit: Exit) -> RawEvent;
    #[cfg(feature = "aot")]
    fn compiled(
        &mut self,
        st: &mut Self::State,
        m: &mut Mem,
        page: Page<'_, Self::Insn>,
        base: u64,
        pc: u64,
        used: &mut u64,
        limit: u64,
        cache: &mut crate::jit::ContextCache,
    ) -> Entered;
}

// expect: E0502
// The same for what the run loop reads: a chunk of the cursor's page, a record of the chunk and the instruction in the record all end at
// the check point.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{Cursor, Pin};
fn main() {
    fn keep(pin: &mut Pin, cur: &mut Cursor) -> bool {
        let Some(insn) = cur.page().and_then(|(page, _base)| page.chunk(0)).and_then(|chunk| chunk.at(0).load().insn()) else { return false };
        pin.checkpoint(cur);
        insn.rd == 0
    }
    let _ = keep;
}

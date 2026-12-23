// Which page a cursor is in is decided by the core alone: code outside cannot hand a cursor a page of another cpu, which that cpu's
// check point would free under it.
#![forbid(unsafe_code)]
use armuser_core::__private::decode::Insn;
use armuser_core::__private::engine::{Chunk, Cursor, Page};
fn main() {
    fn take(cur: &Cursor, page: Page<Insn>, chunk: Chunk) {
        let _ = cur.enter(page, 0, chunk);
    }
    let _ = take;
}

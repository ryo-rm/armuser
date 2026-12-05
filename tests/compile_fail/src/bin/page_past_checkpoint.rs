// expect: E0502
// A decoded page borrows the cursor it came from, and a check point takes the cursor by exclusive reference: a page kept across the
// check point, after which the engine may free it, is refused. (With `page` unused after the check point, this compiles.)
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{Cursor, Pin};
fn main() {
    fn keep(pin: &mut Pin, cur: &mut Cursor) -> bool {
        let Some((page, _base)) = cur.page() else { return false };
        pin.checkpoint(cur);
        page.load(0).is_empty()
    }
    let _ = keep;
}

// expect: E0624
// RawEngine::page turns a token into the decoded page it names; a token that outlived its slot or its engine would name freed memory.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{PageRef, RawEngine};
fn main() {
    fn take(e: &RawEngine, r: PageRef) {
        let _ = e.page(r);
    }
    let _ = take;
}

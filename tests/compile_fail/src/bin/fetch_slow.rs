// expect: E0603
// A decoded page can be freed while the engine is borrowed, so only the core's own run loop may hold one.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::RawEngine;
use armuser_core::__private::state::Ctx;
fn main() {
    fn take(e: &RawEngine, cx: &mut Ctx) {
        let _ = armuser_core::__private::memory::fetch_slow(e, cx, 0);
    }
    let _ = take;
}

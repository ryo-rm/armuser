// expect: E0603
// A decoded page can be freed while the engine is borrowed, so only the core's own run loop may hold one.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::RawEngine;
fn main() {
    fn take(e: &RawEngine, cx: &mut armuser_core::__private::state::Ctx) {
        let _ = armuser_core::__private::memory::page_install(e, cx, 0, 0);
    }
    let _ = take;
}

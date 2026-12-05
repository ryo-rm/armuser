// expect: E0624
// A slot of the direct region hands out its page token only to the core's code that holds the layout.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::Slot;
fn main() {
    fn take(s: &Slot) {
        let _ = s.get();
    }
    let _ = take;
}

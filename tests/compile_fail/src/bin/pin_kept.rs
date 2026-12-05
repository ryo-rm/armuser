// expect: E0624
// What a cpu keeps from one run to the next is reached by the core alone: code outside cannot take the pages a cpu remembers and give
// them to a cpu of another engine.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::Pin;
fn main() {
    fn take(pin: &mut Pin) {
        let _ = pin.near();
    }
    let _ = take;
}

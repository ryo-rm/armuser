// expect: E0624
// Nor may a token be stored in a slot from outside: the slot would then name a page of another engine, or none that exists.
#![forbid(unsafe_code)]
use armuser_core::__private::engine::{PageRef, Slot};
fn main() {
    fn put(s: &Slot) {
        s.set(PageRef::NONE);
    }
    let _ = put;
}

// expect: E0133
// A span made from a raw pointer is unsafe to make, so code under forbid(unsafe_code) cannot make one.
#![forbid(unsafe_code)]
use armuser_core::__private::vmem::Span;
fn main() {
    let mut byte = 0u8;
    let _ = Span::from_raw(&mut byte, 1);
}

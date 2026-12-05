// expect: E0133
// A frame table made from a raw pointer is unsafe to make, so code under forbid(unsafe_code) cannot hand the engine pointers it would follow.
#![forbid(unsafe_code)]
use armuser_core::__private::vmem::Frames;
fn main() {
    let table = [core::ptr::null_mut::<u8>(); 2];
    let _ = Frames::from_raw(table.as_ptr(), 2);
}

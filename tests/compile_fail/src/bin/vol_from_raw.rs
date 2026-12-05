// expect: E0133
// The volatile view of a caller's buffer is unsafe to make from a pointer: safe code reads and writes guest memory with slices (Engine::read).
#![forbid(unsafe_code)]
use armuser_core::__private::vmem::Vol;
fn main() {
    let mut byte = 0u8;
    let _ = Vol::from_raw(&mut byte, 1);
}

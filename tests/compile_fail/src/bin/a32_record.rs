#![forbid(unsafe_code)]
fn main() {
    let _ = armuser_core::__private::a32::Engine::new_a32().unwrap().jit_record(true);
}

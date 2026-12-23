#![forbid(unsafe_code)]
fn main() {
    let _ = armuser_core::Engine::new().unwrap().map_vacant(0, 4096, armuser_core::Prot::R);
}

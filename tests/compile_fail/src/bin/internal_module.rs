// expect: E0603
// The modules of the core are not part of its API: outside the crate nothing names one, so that what a later release changes inside breaks no user.
#![forbid(unsafe_code)]
fn main() {
    let _ = armuser_core::state::ATTN_STOP;
}

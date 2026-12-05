// armuser unicorn: the Unicorn engine C API for AArch64 user-mode code, on the public core API. The contract is in include/armuser/compat/unicorn.h.
// The layer uses the core (and may use the loader), never the Linux layer. Unsafe code is confined to the C entry points (api.rs), the calls into the
// embedder's callbacks (hooks.rs), the calls into the core (machine.rs) and the memory hook the core calls (emu.rs, `hook`).
#![deny(unsafe_code)]

#[allow(unsafe_code)]
pub mod api;
mod consts;
mod emu;
#[allow(unsafe_code)]
mod hooks;
#[allow(unsafe_code)]
mod machine;
mod regions;
mod regs;

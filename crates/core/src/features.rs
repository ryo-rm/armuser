#![forbid(unsafe_code)]

// ARMv8-A AArch32 EL0. CP15 identification registers remain inaccessible,
// so no row exposes an ID field. TPIDRURO is a separate user TLS facility.
// HWCAP_HALF describes halfword memory accesses. The FP16 conversions
// are part of VFPv4. The cryptographic extension and CRC32 report AT_HWCAP2 bits.
#[cfg(feature = "aarch32")]
pub(crate) mod arm;

mod levels;
pub use levels::*;

#[cfg(feature = "aarch32")]
#[path = "arm/key.rs"]
mod arm;
#[cfg(feature = "aarch32")]
pub(crate) use arm::arm_header;
#[cfg(feature = "aarch32")]
pub(super) use arm::arm_key;

mod page;
pub use page::*;

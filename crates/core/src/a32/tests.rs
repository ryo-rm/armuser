#![forbid(unsafe_code)]

extern crate std;
use super::*;

#[path = "../../../../tests/unit/classes/a32_aot.rs"]
mod aot;
#[path = "../../../../tests/unit/classes/a32_cache.rs"]
mod cache;
#[path = "../../../../tests/unit/classes/a32_crypto.rs"]
mod crypto_steps;
#[path = "../../../../tests/unit/classes/a32_event.rs"]
mod event;
#[path = "../../../../tests/unit/classes/a32.rs"]
mod steps;
#[path = "../../../../tests/unit/classes/thumb.rs"]
mod thumb_steps;
#[path = "../../../../tests/unit/classes/a32_neon.rs"]
mod vectors;
#[path = "../../../../tests/unit/classes/a32_vfp.rs"]
mod vfp_steps;
use event::{observed, TestResult};
use steps::{fixture, one};

mod classification;

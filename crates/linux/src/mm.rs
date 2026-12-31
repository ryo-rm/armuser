#[cfg(test)]
mod adapters;
mod advise;
mod brk;
mod file;
mod map;
mod mappings;
#[cfg(test)]
mod model;
mod names;
mod placement;
mod protect;
mod remap;
mod unmap;

pub(crate) use map::{Contents, ObjectMap};
pub(crate) use mappings::*;

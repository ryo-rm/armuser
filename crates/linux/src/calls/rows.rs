#![forbid(unsafe_code)]
use super::{async_events, files, identity, ipc, memory, processes, signals, sockets};
use crate::table::Call;

const GROUPS: [&[Call]; 8] =
    [files::ROWS, async_events::ROWS, signals::ROWS, memory::ROWS, processes::ROWS, identity::ROWS, ipc::ROWS, sockets::ROWS];
const TOTAL: usize = crate::generated::syscalls::SYSCALLS.len();

const fn assemble() -> [Call; TOTAL] {
    let Some(&first) = files::ROWS.first() else { unreachable!() };
    let mut all = [first; TOTAL];
    let mut slots = all.as_mut_slice();
    let mut groups = GROUPS.as_slice();
    while let Some((&rows, rest)) = groups.split_first() {
        let (group, remaining) = slots.split_at_mut(rows.len());
        group.copy_from_slice(rows);
        slots = remaining;
        groups = rest;
    }
    assert!(slots.is_empty(), "missing system call rows");
    all
}

pub(crate) static ALL: [Call; TOTAL] = assemble();

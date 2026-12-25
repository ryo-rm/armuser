// The call table, one file per group of system calls so that the groups can change independently. Each file holds its rows as ROWS; ALL is their concatenation,
// and syscall.rs names it CALLS. A row belongs to exactly one group, and the check in table.rs fails the build for a pinned call with no row or two.
mod files;
// The state the groups keep beyond their rows, one file each, and the hooks the shared code calls for them (hooks.rs).
mod async_events;
pub(crate) mod datagrams_state;
pub(crate) mod handles_state;
pub(crate) mod hooks;
mod identity;
pub(crate) mod identity_state;
pub(crate) mod ipc;
mod memory;
pub(crate) mod netlink_state;
pub(crate) mod options_state;
pub(crate) mod packets_state;
pub(crate) mod passing_state;
mod processes;
pub(crate) mod queues_state;
pub(crate) mod sigevents_state;
mod signals;
mod sockets;
pub(crate) mod sockets_state;
pub(crate) mod timers_state;

const GROUPS: [&[Call]; 8] =
    [files::ROWS, async_events::ROWS, signals::ROWS, memory::ROWS, processes::ROWS, identity::ROWS, ipc::ROWS, sockets::ROWS];
const TOTAL: usize = files::ROWS.len()
    + async_events::ROWS.len()
    + signals::ROWS.len()
    + memory::ROWS.len()
    + processes::ROWS.len()
    + identity::ROWS.len()
    + ipc::ROWS.len()
    + sockets::ROWS.len();

const fn assemble() -> [Call; TOTAL] {
    let mut all = [GROUPS[0][0]; TOTAL];
    let (mut g, mut n) = (0, 0);
    while g < GROUPS.len() {
        let mut i = 0;
        while i < GROUPS[g].len() {
            all[n] = GROUPS[g][i];
            n += 1;
            i += 1;
        }
        g += 1;
    }
    all
}

pub(crate) static ALL: [Call; TOTAL] = assemble();

use crate::table::Call;

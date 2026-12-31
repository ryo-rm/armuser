#![forbid(unsafe_code)]

// An open master owns one devpts name. A slave can outlive that name, and a
// duplicated descriptor holds the same open end until its last close.
mod io;
mod ioctl;
mod line;
mod master;
mod session;
#[cfg(test)]
mod tests;
pub(crate) use master::Master;
use session::Access;
pub(crate) use session::Session;

use super::hooks::Kind;
use super::identity_state::{capable, creds, CAP_SYS_ADMIN};
use crate::answer::{Answer, Halt};
use crate::events::{POLLERR, POLLHUP, POLLIN, POLLOUT, POLLPRI, POLLRDNORM, POLLWRNORM};
use crate::host::*;
use crate::procfs::{Link, Node, What};
use crate::syscall::{O_NONBLOCK, S_IFCHR};
use crate::thread::Wait;
use crate::{File, Proc, Special};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};
use armuser_linux_logic::open::OpenFlags;
use armuser_linux_logic::terminal::line::{Letter, Plain};
use armuser_linux_logic::terminal::{slave_device, Claim, Flow, Flush, Pending, ReadAccess, Settings, Side, Termios, CAP};
use core::cell::RefCell;

const OUTPUT: usize = 8192;
// At most eight bytes per letter (expanded tab or visual erase),
// plus the control character and newline of a reprint.
const ECHO_ROOM: usize = CAP * 8 + 16;
const PENDING: usize = 16 * 1024;
const SIGWINCH: u64 = 28;
// Reserve the queues in full and allow for the shared state and its table entry.
const COST: usize = OUTPUT + size_of::<Letter>() * CAP + PENDING + ECHO_ROOM + size_of::<Pair>() + 256;
pub(super) const UNSUPPORTED: &str = "terminal control request";

#[derive(Default)]
pub(crate) struct Global {
    pairs: BTreeMap<u32, Rc<RefCell<Pair>>>,
    devices: BTreeMap<What, ArmuHostStat>,
    hangups: bool,
    startup: master::Startup,
    stdio: Option<u32>,
}

impl Global {
    pub(crate) fn active(&self) -> bool {
        !self.pairs.is_empty()
    }
    pub(crate) fn indices(&self) -> impl Iterator<Item = u32> + '_ {
        self.pairs.iter().filter_map(|(&i, p)| p.borrow().master.then_some(i))
    }
    pub(crate) fn live(&self, i: u32) -> bool {
        self.pairs.get(&i).is_some_and(|p| p.borrow().master)
    }
}

struct Pair {
    index: u32,
    session: Option<Rc<Session>>,
    stat: ArmuHostStat,
    master: bool,
    outside: bool,
    slaves: u32,
    opened: bool,
    locked: bool,
    exclusive: [bool; 2],
    stopped: [bool; 2],
    // Visible prefix when output is suspended or echoes await a flush.
    delivered: Option<usize>,
    erasing: bool,
    termios: Termios,
    size: [u8; 8],
    packet: bool,
    status: u8,
    column: usize,
    input: line::Input,
    pending: VecDeque<u8>,
    output: VecDeque<u8>,
    // Reader and writer wake-ups on the slave (0) and master (1).
    wakes: [(u64, u64); 2],
}

impl Pair {
    fn new(p: &Proc, index: u32) -> Self {
        let [uid, gid] = creds(p);
        Self {
            index,
            session: None,
            stat: ArmuHostStat { uid: uid.fs, gid: gid.fs, mode: S_IFCHR | 0o620, rdev: u64::from(slave_device(index)), ..ArmuHostStat::default() },
            master: true,
            outside: false,
            slaves: 0,
            opened: false,
            locked: true,
            exclusive: [false; 2],
            stopped: [false; 2],
            delivered: None,
            erasing: false,
            termios: Termios::default(),
            size: [0; 8],
            packet: false,
            status: 0,
            column: 0,
            input: line::Input::new(),
            pending: VecDeque::with_capacity(PENDING),
            output: VecDeque::with_capacity(OUTPUT + ECHO_ROOM),
            wakes: [(0, 0); 2],
        }
    }

    fn resize(&mut self, p: &mut Proc, size: [u8; 8]) {
        if self.size != size {
            self.size = size;
            self.foreground_signal(p, SIGWINCH);
        }
    }

    fn drain_output(&mut self, len: usize) {
        self.output.drain(..len);
        self.delivered = self.delivered.map(|n| n.saturating_sub(len));
    }

    fn accept(&mut self, p: &mut Proc, bytes: &[u8], batch: &mut Batch) -> usize {
        if !self.writable() {
            return 0;
        }
        let mut rest = bytes;
        if self.pending.is_empty() {
            while let Some((&c, tail)) = rest.split_first() {
                if !self.input_byte(p, c, batch) {
                    break;
                }
                rest = tail;
            }
        }
        // Once one byte has to wait, the whole suffix follows it without
        // consulting the line discipline until the next refill.
        let count = rest.len().min(PENDING.saturating_sub(self.pending.len()));
        self.pending.extend(rest.iter().take(count).copied());
        bytes.len().saturating_sub(rest.len()).saturating_add(count)
    }

    fn arrive(&mut self, side: Side) {
        let r = &mut side.select_mut(&mut self.wakes).0;
        *r = r.wrapping_add(1);
    }

    fn wake_writer(&mut self, side: Side) {
        let w = &mut side.select_mut(&mut self.wakes).1;
        *w = w.wrapping_add(1);
    }

    fn wake(&mut self) {
        for (r, w) in &mut self.wakes {
            *r = r.wrapping_add(1);
            *w = w.wrapping_add(1);
        }
    }

    fn set(&mut self, termios: Termios, pending: Pending) {
        let old = core::mem::replace(&mut self.termios, termios);
        if old.external() || termios.external() {
            self.packet_event(0x40);
        }
        if old.ixon() && !termios.ixon() {
            self.suspend(Side::Slave, Flow::Start);
        }
        if old.standard_stop() != termios.standard_stop() {
            self.status &= !0x30;
            self.packet_event(if old.standard_stop() { 0x10 } else { 0x20 });
        }
        if pending == Pending::Discard {
            self.flush(Side::Slave, Flush::Input);
        } else if old.canonical() != termios.canonical() {
            self.input.switch(&termios);
        }
        self.wake();
    }
}

struct Batch {
    output: usize,
    column: usize,
    queued: usize,
    enqueued: bool,
    plain: Plain,
}

impl Batch {
    fn new(pair: &Pair) -> Self {
        Self { output: pair.output.len(), column: pair.column, queued: pair.pending.len(), enqueued: false, plain: pair.termios.plain() }
    }
}

fn side_of(node: Node) -> Side {
    if matches!(node.what, What::Ptmx | What::PtsPtmx) {
        Side::Master
    } else {
        Side::Slave
    }
}

pub(crate) struct End {
    pair: Rc<RefCell<Pair>>,
    side: Side,
    pub(crate) node: Node,
    access: ReadAccess,
}

pub(crate) enum TerminalChange {
    Mode(u32),
    Owner(u32, u32),
    Times([i64; 2], bool),
}

impl Proc {
    pub(crate) fn terminal_stat(&self, node: Node) -> ArmuHostStat {
        let table = self.h.state().terminals.borrow();
        let mut stat = if node.what == What::Slave {
            if let Some(pair) = table.pairs.get(&node.n) {
                let pair = pair.borrow();
                ArmuHostStat { nlink: u32::from(pair.master), ..pair.stat }
            } else {
                ArmuHostStat { mode: S_IFCHR | 0o666, rdev: u64::from(slave_device(node.n)), ..ArmuHostStat::default() }
            }
        } else {
            let rdev = if node.what == What::Tty { 0x500 } else { 0x502 };
            table.devices.get(&node.what).copied().unwrap_or(ArmuHostStat { mode: S_IFCHR | 0o666, nlink: 1, rdev, ..ArmuHostStat::default() })
        };
        stat.ino = self.ino_of(node);
        stat
    }

    pub(crate) fn change_terminal_path(&self, path: &[u8], change: TerminalChange) -> Option<Answer> {
        if !matches!(path, b"/dev/tty" | b"/dev/ptmx") && !self.devpts_child(path) {
            return None;
        }
        match self.node_at(path) {
            Some(node) if node.kind() == S_IFCHR => Some(self.change_terminal(node, change)),
            None if self.is_missing(path) => Some(Err(Errno::ENOENT.into())),
            _ => None,
        }
    }

    pub(crate) fn change_terminal(&self, node: Node, change: TerminalChange) -> Answer {
        let mut stat = self.terminal_stat(node);
        match change {
            TerminalChange::Mode(mode) => {
                if !self.owns(&stat) {
                    return Err(Errno::EPERM.into());
                }
                stat.mode = S_IFCHR | (mode & 0o7777);
            }
            TerminalChange::Owner(uid, gid) => {
                self.check_owner(&stat, uid, gid)?;
                if uid != ARMU_HOST_ID_KEEP {
                    stat.uid = uid;
                }
                if gid != ARMU_HOST_ID_KEEP {
                    stat.gid = gid;
                }
                if let Some(mode) = Self::without_setid(stat) {
                    stat.mode = S_IFCHR | mode;
                }
            }
            TerminalChange::Times([access, modified], given) => {
                if !self.owns(&stat) && (given || !self.permits_fs(&stat, 2)) {
                    return Err(if given { Errno::EPERM } else { Errno::EACCES }.into());
                }
                if access != ARMU_HOST_TIME_OMIT {
                    stat.atime_ns = access;
                }
                if modified != ARMU_HOST_TIME_OMIT {
                    stat.mtime_ns = modified;
                }
            }
        }
        let mut table = self.h.state().terminals.borrow_mut();
        if node.what == What::Slave {
            let pair = table.pairs.get(&node.n).ok_or(Errno::ENOENT)?;
            pair.borrow_mut().stat = stat;
        } else {
            table.devices.insert(node.what, stat);
        }
        Ok(0)
    }

    pub(crate) fn open_terminal(&mut self, node: Node, status: u32, flags: OpenFlags) -> Answer {
        if !self.has_free_fd() {
            return Err(Errno::EMFILE.into());
        }
        let pair = if side_of(node) == Side::Master {
            self.new_pair(Errno::ENOSPC)?
        } else {
            let index = if node.what == What::Tty { self.tty_index().ok_or(Errno::ENXIO)? } else { node.n };
            let pair = self.h.state().terminals.borrow().pairs.get(&index).cloned().ok_or(Errno::ENOENT)?;
            {
                let mut state = pair.borrow_mut();
                if !state.master || state.locked {
                    return Err(Errno::EIO.into());
                }
                if state.exclusive[0] && !capable(self, CAP_SYS_ADMIN) {
                    return Err(Errno::EBUSY.into());
                }
                if node.what == What::Slave && !flags.contains(OpenFlags::NOCTTY) && ReadAccess::from_status(status) == ReadAccess::Allowed {
                    // Automatic acquisition is optional. Only TIOCSCTTY reports a refusal.
                    let _ = state.acquire(self, ReadAccess::Allowed, Claim::Free);
                }
            }
            pair
        };
        let file = self.terminal_file(pair, node, status);
        self.install(file, flags.contains(OpenFlags::CLOEXEC), 0)
    }

    fn new_pair(&self, no_memory: Errno) -> Result<Rc<RefCell<Pair>>, Errno> {
        let mut table = self.h.state().terminals.borrow_mut();
        let index = (0..4096).find(|i| !table.pairs.contains_key(i)).ok_or(Errno::ENOSPC)?;
        if !self.charge(byte_count(COST)) {
            return Err(no_memory);
        }
        let pair = Rc::new(RefCell::new(Pair::new(self, index)));
        table.pairs.insert(index, pair.clone());
        Ok(pair)
    }

    fn terminal_file(&self, pair: Rc<RefCell<Pair>>, node: Node, status: u32) -> Rc<File> {
        let side = side_of(node);
        if side == Side::Slave {
            let mut state = pair.borrow_mut();
            state.slaves = state.slaves.saturating_add(1);
            state.opened = true;
        }
        let mut f = File::new(self.h, -1, status);
        let s = self.terminal_stat(node);
        f.ino = s.ino;
        f.chr = true;
        f.rdev = s.rdev;
        f.special = Some(Special::Terminal(End { pair, side, node, access: ReadAccess::from_status(status) }));
        Rc::new(f)
    }
}

impl End {
    pub(crate) fn link(&self, f: &Rc<File>) -> Link {
        if self.node.what == What::Tty {
            return Link::Path(b"/dev/tty".to_vec());
        }
        if self.side == Side::Master {
            return Link::Path(if self.node.what == What::PtsPtmx { b"/dev/pts/ptmx".to_vec() } else { b"/dev/ptmx".to_vec() });
        }
        let pair = self.pair.borrow();
        if pair.master {
            Link::Path(format!("/dev/pts/{}", pair.index).into_bytes())
        } else {
            Link::Object(format!("/dev/pts/{} (deleted)", pair.index).into_bytes(), f.clone())
        }
    }
}

#[derive(Clone)]
pub(crate) struct Read {
    pub file: Rc<File>,
    settings: Option<Settings>,
    pub(crate) recheck: bool,
}

impl PartialEq for Read {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.file, &other.file) && self.settings == other.settings && self.recheck == other.recheck
    }
}

impl Kind for End {
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        Some(p.terminal_stat(self.node))
    }
    fn fs_magic(&self) -> u64 {
        self.node.magic()
    }
    fn close(&self, f: &File) {
        let mut pair = self.pair.borrow_mut();
        if self.side == Side::Master {
            pair.hang_up(f.host.state());
            pair.master = false;
            pair.input.clear();
            pair.pending.clear();
        } else {
            pair.slaves = pair.slaves.saturating_sub(1);
        }
        pair.release_end(f.host.state());
    }
    fn wakes(&self, _f: &File, _posted: u64) -> (u64, u64) {
        *self.side.select(&self.pair.borrow().wakes)
    }
    fn poll(&self, f: &File, events: u16, _pending: u64) -> u16 {
        let pair = self.pair.borrow();
        let read = events & (POLLIN | POLLRDNORM);
        let write = events & (POLLOUT | POLLWRNORM);
        if !pair.master {
            return read | write | POLLERR | POLLHUP;
        }
        if pair.outside {
            f.host.state().host_wait.set(true);
        }
        let mut ready = if self.side == Side::Master && pair.opened && pair.slaves == 0 { POLLHUP } else { 0 };
        if self.side == Side::Master {
            if pair.status != 0 {
                ready |= events & POLLPRI | read;
            }
            if pair.available() != 0 {
                ready |= read;
            }
            if pair.writable() {
                ready |= write;
            }
        } else {
            if pair.readable() {
                ready |= read;
            }
            if pair.output.len() < OUTPUT && !pair.stopped[0] {
                ready |= write;
            }
        }
        ready
    }
    fn write(&self, p: &mut Proc, f: &File, Buffer { addr, len: n }: Buffer) -> Answer {
        self.write_parts(p, f, &[(addr, n.min(crate::syscall::IO_MAX))])
    }
}

impl Pair {
    fn release_end(&mut self, host: &HostState) {
        if !self.master && self.slaves == 0 {
            host.terminals.borrow_mut().pairs.remove(&self.index);
            host.release(byte_count(COST));
        } else if !self.master || self.slaves == 0 {
            self.wake();
        }
    }
}

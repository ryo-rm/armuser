pub mod line;
mod termios;
pub use termios::{Settings, Termios};

use crate::args::uint;
use crate::descriptors::Ioctl;
use crate::errno::Errno;
use crate::open::OpenFlags;

pub const CAP: usize = 4096;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Side {
    Master,
    Slave,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Master => Self::Slave,
            Self::Slave => Self::Master,
        }
    }

    pub fn select<T>(self, [slave, master]: &[T; 2]) -> &T {
        match self {
            Self::Master => master,
            Self::Slave => slave,
        }
    }

    pub fn select_mut<T>(self, [slave, master]: &mut [T; 2]) -> &mut T {
        match self {
            Self::Master => master,
            Self::Slave => slave,
        }
    }
}

// Linux dev_t puts the high bits of the minor above the major.
pub fn slave_device(index: u32) -> u32 {
    0x8800 | (index & 0xff) | ((index & !0xff) << 12)
}

pub fn dimensions(rows: u32, columns: u32) -> Result<[u8; 4], Errno> {
    let dimension = |n| u16::try_from(n).ok().filter(|&v| v != 0).ok_or(Errno::EINVAL);
    let [a, b] = dimension(rows)?.to_le_bytes();
    let [c, d] = dimension(columns)?.to_le_bytes();
    Ok([a, b, c, d])
}

#[derive(Clone, Copy)]
pub enum Flush {
    Input,
    Output,
    Both,
}

impl Flush {
    pub fn parse(arg: u64) -> Result<Self, Errno> {
        match arg {
            0 => Ok(Self::Input),
            1 => Ok(Self::Output),
            2 => Ok(Self::Both),
            _ => Err(Errno::EINVAL),
        }
    }

    pub fn packet(self) -> u8 {
        match self {
            Self::Input => 1,
            Self::Output => 2,
            Self::Both => 3,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Stop,
    Start,
}

pub enum FlowControl {
    Local(Flow),
    Send(Flow),
}

impl FlowControl {
    pub fn parse(arg: u64) -> Result<Self, Errno> {
        match arg {
            0 => Ok(Self::Local(Flow::Stop)),
            1 => Ok(Self::Local(Flow::Start)),
            2 => Ok(Self::Send(Flow::Stop)),
            3 => Ok(Self::Send(Flow::Start)),
            _ => Err(Errno::EINVAL),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Layout {
    Termio,
    Termios,
    Termios2,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Keep,
    Discard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReadAccess {
    Allowed,
    Denied,
}

impl ReadAccess {
    pub fn from_status(status: u32) -> Self {
        if matches!(status & 3, 0 | 2) {
            Self::Allowed
        } else {
            Self::Denied
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    Free,
    Steal,
}

#[derive(Clone, Copy)]
pub enum Job {
    Acquire(Claim),
    Release,
    GetGroup(u64),
    GetSession(u64),
    SetGroup(u64),
}

#[derive(Clone, Copy)]
pub enum Query {
    Number,
    GetLock,
    GetPacket,
    GetExclusive,
    Device,
    LockedFields,
    GetDiscipline,
    GetSize,
    Available,
    OutputQueue,
    Get(Layout),
}

#[derive(Clone, Copy)]
pub enum Request {
    Peer(OpenFlags, u32),
    Control(Control),
    Other,
}

#[derive(Clone, Copy)]
pub enum Control {
    SetLock(u64),
    Signal(u64),
    SetPacket(u64),
    Flush(u64),
    Break,
    Flow(u64),
    SetExclusive(bool),
    SetDiscipline(u64),
    Inject(u64),
    Console,
    Modem,
    Query(Query, u64),
    Set(Layout, u64, Pending),
    SetSize(u64),
    Job(Job),
}

impl Request {
    // Flow and flush selectors are checked only after job control.
    pub fn parse(Ioctl { request, arg, .. }: Ioctl, side: Side) -> Option<Self> {
        Some(match request {
            0x5451 | 0x5450 | 0x5421 => return None, // FIOCLEX, FIONCLEX, FIONBIO
            0x5441 => {
                // TIOCGPTPEER retains O_CLOEXEC and does not force O_LARGEFILE.
                let flags = OpenFlags::from_bits_truncate(uint(arg));
                let remove = OpenFlags::CREAT.union(OpenFlags::EXCL).union(OpenFlags::TRUNC).union(OpenFlags::NOCTTY);
                Self::Peer(flags, uint(arg) & !remove.bits())
            }
            _ => Control::parse(request, arg, side).map_or(Self::Other, Self::Control),
        })
    }
}

impl Control {
    fn parse(request: u64, arg: u64, side: Side) -> Option<Self> {
        Some(match request {
            0x80045430 if side == Side::Master => Self::Query(Query::Number, arg),
            0x80045439 if side == Side::Master => Self::Query(Query::GetLock, arg),
            0x40045431 if side == Side::Master => Self::SetLock(arg),
            0x40045436 if side == Side::Master => Self::Signal(arg),
            0x80045438 if side == Side::Master => Self::Query(Query::GetPacket, arg),
            0x5420 if side == Side::Master => Self::SetPacket(arg),
            0x540b => Self::Flush(arg),
            0x5409 | 0x5425 | 0x5427 | 0x5428 => Self::Break,
            0x540a => Self::Flow(arg),
            0x540c | 0x540d => Self::SetExclusive(request == 0x540c),
            0x80045440 => Self::Query(Query::GetExclusive, arg),
            0x80045432 => Self::Query(Query::Device, arg),
            0x5456 => Self::Query(Query::LockedFields, arg),
            0x5424 => Self::Query(Query::GetDiscipline, arg),
            0x5423 => Self::SetDiscipline(arg),
            0x5412 => Self::Inject(arg),
            0x541d => Self::Console,
            0x5415..=0x5418 | 0x541c | 0x541e..=0x541f => Self::Modem,
            0x5413 => Self::Query(Query::GetSize, arg),
            0x5414 => Self::SetSize(arg),
            0x541b => Self::Query(Query::Available, arg),
            0x5411 => Self::Query(Query::OutputQueue, arg),
            _ => return Self::attributes_or_job(request, arg),
        })
    }

    fn attributes_or_job(request: u64, arg: u64) -> Option<Self> {
        let pending = if matches!(request, 0x5404 | 0x5408 | 0x402c542d) { Pending::Discard } else { Pending::Keep };
        Some(match request {
            0x5405 => Self::Query(Query::Get(Layout::Termio), arg),
            0x5406..=0x5408 => Self::Set(Layout::Termio, arg, pending),
            0x5401 => Self::Query(Query::Get(Layout::Termios), arg),
            0x5402..=0x5404 => Self::Set(Layout::Termios, arg, pending),
            0x802c542a => Self::Query(Query::Get(Layout::Termios2), arg),
            0x402c542b..=0x402c542d => Self::Set(Layout::Termios2, arg, pending),
            0x540e => Self::Job(Job::Acquire(if arg == 1 { Claim::Steal } else { Claim::Free })),
            0x5422 => Self::Job(Job::Release),
            0x540f => Self::Job(Job::GetGroup(arg)),
            0x5429 => Self::Job(Job::GetSession(arg)),
            0x5410 => Self::Job(Job::SetGroup(arg)),
            _ => return None,
        })
    }

    // Slave settings count as writes even through the master. Flow and break act locally.
    pub fn checks_background(self, side: Side) -> bool {
        matches!(self, Self::Set(..)) || (side == Side::Slave && matches!(self, Self::Flow(_) | Self::Flush(_) | Self::Break))
    }
}

pub fn terminal_signal(arg: u64) -> Result<u64, Errno> {
    match arg {
        2 | 3 | 20 => Ok(arg), // SIGINT, SIGQUIT, SIGTSTP
        _ => Err(Errno::EINVAL),
    }
}

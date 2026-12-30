#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::descriptors::Ioctl;
use armuser_linux_logic::terminal::{terminal_signal, Control, FlowControl, Layout, Query, Request};

impl End {
    pub(crate) fn ioctl(&self, p: &mut Proc, call: Ioctl) -> Option<Answer> {
        let request = match Request::parse(call, self.side)? {
            Request::Peer(flags, status) => return Some(self.open_peer(p, flags, status)),
            Request::Control(control) => Some(control),
            Request::Other => None,
        };
        let mut pair = self.pair.borrow_mut();
        if !pair.master {
            return Some(Err(Errno::EIO.into()));
        }
        let request = request?;
        if request.checks_background(self.side) {
            if let Some(result) = pair.background(p, Access::Write) {
                return Some(result);
            }
        }
        Some(pair.control(p, self, request))
    }

    fn open_peer(&self, p: &mut Proc, flags: OpenFlags, status: u32) -> Answer {
        if self.side != Side::Master {
            return Err(Errno::EIO.into());
        }
        let node = Node { n: self.pair.borrow().index, ..Node::of(What::Slave) };
        if flags.contains(OpenFlags::PATH) {
            return p.install_node(node, format!("/dev/pts/{}", node.n).into_bytes(), flags);
        }
        p.open_terminal(node, status, flags)
    }
}

impl Pair {
    fn control(&mut self, p: &mut Proc, end: &End, request: Control) -> Answer {
        match request {
            Control::Query(q, addr) => return self.query(p, end.side, (q, addr)),
            Control::Job(job) => return self.job_control(p, end, job),
            Control::SetLock(addr) => self.locked = p.mem.read_u32(addr).ok_or(Errno::EFAULT)? != 0,
            Control::Signal(arg) => self.foreground_signal(p, terminal_signal(arg)?),
            Control::SetPacket(addr) => {
                self.packet = p.mem.read_u32(addr).ok_or(Errno::EFAULT)? != 0;
                if !self.packet {
                    self.status = 0;
                }
            }
            Control::Flush(arg) => self.flush(end.side, Flush::parse(arg)?),
            Control::Break => {}
            Control::Flow(arg) => self.flow(p, end.side, FlowControl::parse(arg)?)?,
            Control::SetExclusive(exclusive) => *end.side.select_mut(&mut self.exclusive) = exclusive,
            Control::SetDiscipline(addr) => {
                if p.mem.read_u32(addr).ok_or(Errno::EFAULT)? != 0 {
                    return Err(p.limit_halt("ioctl", UNSUPPORTED, "TIOCSETD"));
                }
            }
            // The oracle kernel disables unprivileged TIOCSTI.
            Control::Inject(_) if !capable(p, CAP_SYS_ADMIN) => return Err(Errno::EIO.into()),
            Control::Inject(addr) => self.inject(p, end.side, p.mem.read_u8(addr).ok_or(Errno::EFAULT)?)?,
            Control::Console if !capable(p, CAP_SYS_ADMIN) => return Err(Errno::EPERM.into()),
            Control::Console => return Err(p.limit_halt("ioctl", UNSUPPORTED, "TIOCCONS")),
            Control::Modem => return Err(Errno::ENOTTY.into()),
            Control::Set(layout, addr, pending) => self.set(self.attributes(p, layout, addr)?, pending),
            Control::SetSize(addr) => self.resize(p, p.mem.read_array(addr).ok_or(Errno::EFAULT)?),
        }
        Ok(0)
    }

    fn attributes(&self, p: &Proc, layout: Layout, addr: u64) -> Result<Termios, Errno> {
        Ok(match layout {
            Layout::Termio => self.termios.with_legacy(p.mem.read_array(addr).ok_or(Errno::EFAULT)?),
            Layout::Termios => self.termios.with_bytes(p.mem.read_array(addr).ok_or(Errno::EFAULT)?),
            Layout::Termios2 => Termios::extended(p.mem.read_array(addr).ok_or(Errno::EFAULT)?),
        })
    }

    fn query(&self, p: &mut Proc, side: Side, (query, addr): (Query, u64)) -> Answer {
        let mut put = |bytes: &[u8]| {
            p.put(addr, bytes).ok_or(Errno::EFAULT)?;
            Ok(0)
        };
        let word = match query {
            Query::Number => self.index,
            Query::GetLock => u32::from(self.locked),
            Query::GetPacket => u32::from(self.packet),
            Query::GetExclusive => u32::from(*side.select(&self.exclusive)),
            Query::Device => slave_device(self.index),
            Query::LockedFields => return put(&[0; 36]),
            Query::GetDiscipline | Query::OutputQueue => 0,
            Query::Get(Layout::Termio) => return put(&self.termios.legacy()),
            Query::Get(Layout::Termios) => return put(self.termios.bytes()),
            Query::Get(Layout::Termios2) => return put(self.termios.all()),
            Query::GetSize => return put(&self.size),
            Query::Available => {
                let count = if side == Side::Master { self.available() } else { self.input.count() };
                u32::try_from(count).unwrap_or(u32::MAX)
            }
        };
        put(&word.to_le_bytes())
    }
}

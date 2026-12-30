#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::netlink::interface::{self, Layout, Reply, Request};

impl Proc {
    pub(crate) fn interface_ioctl(&mut self, socket: Option<Rc<Sock>>, code: u64, arg: u64) -> Answer {
        let socket = socket.ok_or(Errno::ENOTTY)?;
        if code == interface::SET_FLAGS && !identity_state::capable(self, identity_state::CAP_NET_ADMIN) {
            return Err(Errno::EPERM.into());
        }
        let layout = crate::abi!(self, Layout::Arm, Layout::Wide);
        let request = Request::parse(socket.family, code)?;
        if matches!(request, Request::List) {
            return self.interface_list(arg, layout);
        }
        let raw = self.mem.read_vec(arg, u64::from(layout.size())).ok_or(Errno::EFAULT)?;
        match request.answer(&raw, layout)? {
            Reply::Name => {
                self.put(arg, interface::name()).ok_or(Errno::EFAULT)?;
                self.put(arg.saturating_add(15), &[0]).ok_or(Errno::EFAULT)?;
            }
            Reply::Timestamp(ptr) => {
                let command = self.mem.read_u32(ptr).ok_or(Errno::EFAULT)?;
                self.put(ptr, &interface::timestamp(command)?).ok_or(Errno::EFAULT)?;
            }
            Reply::Value(bytes) => {
                self.put(arg.saturating_add(16), &bytes).ok_or(Errno::EFAULT)?;
            }
        }
        Ok(0)
    }

    fn interface_list(&mut self, arg: u64, layout: Layout) -> Answer {
        let len = self.mem.read_u32(arg).ok_or(Errno::EFAULT)?.cast_signed();
        let buf = crate::abi!(self, self.mem.read_u32(arg.saturating_add(4)).map(u64::from), self.mem.read_u64(arg.saturating_add(8)))
            .ok_or(Errno::EFAULT)?;
        let size = layout.size();
        let written = if buf == 0 {
            size
        } else if len >= size.cast_signed() {
            self.put(buf, &layout.entry()).ok_or(Errno::EFAULT)?;
            size
        } else {
            0
        };
        self.put(arg, &written.to_le_bytes()).ok_or(Errno::EFAULT)?;
        Ok(0)
    }
}

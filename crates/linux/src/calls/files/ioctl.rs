#![forbid(unsafe_code)]

use super::super::netlink_state::{
    SIOCGIFADDR, SIOCGIFBRDADDR, SIOCGIFCONF, SIOCGIFDSTADDR, SIOCGIFFLAGS, SIOCGIFHWADDR, SIOCGIFINDEX, SIOCGIFMAP, SIOCGIFMETRIC, SIOCGIFMTU,
    SIOCGIFNAME, SIOCGIFNETMASK, SIOCGIFTXQLEN,
};
use crate::answer::Answer;
use crate::syscall::*;
use armuser_linux_logic::args::{int, Args};
use armuser_linux_logic::descriptors::Ioctl;
use armuser_linux_logic::errno::Errno;

const FIOASYNC: u64 = 0x5452;
// The requests that change a network interface or a route: SIOCADDRT, SIOCDELRT, SIOCSIFNAME, SIOCSIFFLAGS, SIOCSIFADDR, SIOCSIFDSTADDR,
// SIOCSIFBRDADDR, SIOCSIFNETMASK, SIOCSIFMETRIC, SIOCSIFMTU, SIOCSIFHWADDR and SIOCSIFTXQLEN.
const SIOCSIF: [u64; 12] = [0x890b, 0x890c, 0x8923, 0x8914, 0x8916, 0x8918, 0x891a, 0x891c, 0x891e, 0x8922, 0x8924, 0x8943];

impl Proc {
    pub(super) fn ioctl(&mut self, args: Args) -> Answer {
        let call = Ioctl::parse(args)?;
        let file = self.data_file(u64::from(call.fd.get())).ok_or(Errno::EBADF)?;
        if file.host_serves(call.request) {
            return self.device_ioctl(&file, call);
        }
        if let Some(Special::Terminal(end)) = &file.special {
            if let Some(answer) = end.ioctl(self, call) {
                return answer;
            }
        }
        self.common_ioctl(&file, call)
    }

    fn common_ioctl(&mut self, f: &File, Ioctl { fd, request, arg }: Ioctl) -> Answer {
        let fd = u64::from(fd.get());
        let random = f.chr && matches!(f.rdev, RDEV_RANDOM | RDEV_URANDOM);
        match request {
            FICLONE if !random => {
                self.data_file(arg).ok_or(Errno::EBADF)?;
                Err(Errno::EOPNOTSUPP.into())
            }
            FIOCLEX | FIONCLEX => {
                if let Some(entry) = usize::try_from(fd).ok().and_then(|i| self.fds.get_mut(i)) {
                    entry.cloexec = request == FIOCLEX;
                }
                Ok(0)
            }
            FIONBIO | FIONREAD | TIOCOUTQ if !random || request == FIONBIO => self.control_int(fd, request, arg),
            0x8901 | 0x8902 if f.socket().is_some() => {
                let pid = self.mem.read_u32(arg).ok_or(Errno::EFAULT)?;
                self.control_fd(fd, F_SETOWN, u64::from(pid))
            }
            0x8903 | 0x8904 if f.socket().is_some() => {
                // A negative process group is data in the output word.
                let result = self.control_fd(fd, F_GETOWN, 0);
                let pid = int(self.finish_call(result).cast_unsigned());
                self.put(arg, &pid.to_le_bytes()).ok_or(Errno::EFAULT)?;
                Ok(0)
            }
            FIOASYNC => self.async_flag(f, arg),
            SIOCGIFNAME | SIOCGIFCONF | SIOCGIFFLAGS | SIOCGIFADDR | SIOCGIFDSTADDR | SIOCGIFBRDADDR | SIOCGIFNETMASK | SIOCGIFMETRIC
            | SIOCGIFMTU | SIOCGIFHWADDR | SIOCGIFINDEX | SIOCGIFTXQLEN | SIOCGIFMAP
                if !random =>
            {
                self.interface_ioctl(f.socket().cloned(), request, arg)
            }
            0x8946 | 0x8914 if f.socket().is_some() => self.interface_ioctl(f.socket().cloned(), request, arg),
            _ if SIOCSIF.contains(&request) && f.socket().is_some() => Err(Errno::EPERM.into()),
            _ if random => Err(Errno::EINVAL.into()),
            _ => Err(Errno::ENOTTY.into()),
        }
    }
}

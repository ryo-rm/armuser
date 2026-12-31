#![forbid(unsafe_code)]

use super::*;
use crate::answer::Halt;
use armuser_linux_logic::io::{byte_count, Buffer};
use armuser_linux_logic::sockets::control::{Control, Item, Output, Policy, Width, SCM_CREDENTIALS, SOL_SOCKET};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::syscall::calls) enum Install {
    Keep,
    CloseOnExec,
}

#[cfg(all(test, feature = "aarch32"))]
pub(crate) struct Scan<'a>(Control<'a>);

#[cfg(all(test, feature = "aarch32"))]
impl<'a> Scan<'a> {
    #[expect(clippy::fn_params_excessive_bools, reason = "the AArch32 layout test supplies the SCM flag separately")]
    pub(crate) fn new(raw: &'a [u8], word: usize, scm: bool) -> Self {
        let width = if word == 4 { Width::Four } else { Width::Eight };
        let policy = if scm { Policy::Local } else { Policy::Internet };
        Self(Control::new(raw, width, policy))
    }
}

#[cfg(all(test, feature = "aarch32"))]
impl<'a> Iterator for Scan<'a> {
    type Item = Result<Item<'a>, i32>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|i| i.map_err(Errno::get))
    }
}

impl Proc {
    pub(crate) fn sender_cred(&self) -> Cred {
        let [user, group] = identity_state::creds(self);
        Cred { pid: self.cred().pid, uid: user.real, gid: group.real }
    }

    fn names_a_process(&self, id: i64) -> bool {
        self.task(id).is_some()
            || self.processes().any(|p| p.pgid == id || p.sid == id)
            || self.world.zombies.iter().any(|z| z.pgid == id || z.sid == id)
    }

    fn claimed(&self, [pid, uid, gid]: [u32; 3]) -> Result<Cred, Errno> {
        let [user, group] = identity_state::creds(self).map(|c| [c.real, c.eff, c.saved]);
        let may = |cap| identity_state::capable(self, cap);
        if (pid != self.cred().pid && !may(identity_state::CAP_SYS_ADMIN))
            || (!user.contains(&uid) && !may(identity_state::CAP_SETUID))
            || (!group.contains(&gid) && !may(identity_state::CAP_SETGID))
        {
            return Err(Errno::EPERM);
        }
        if !self.names_a_process(i64::from(pid.cast_signed())) {
            return Err(Errno::ESRCH);
        }
        if uid == identity_state::NO_ID || gid == identity_state::NO_ID {
            return Err(Errno::EINVAL);
        }
        Ok(Cred { pid, uid, gid })
    }

    #[cfg(all(test, feature = "aarch32"))]
    pub(crate) fn read_control(&self, at: u64, len: u64) -> Result<Vec<u8>, i64> {
        self.control_bytes(Buffer { addr: at, len }).map_err(Errno::negated)
    }
    fn control_bytes(&self, buf: Buffer) -> Result<Vec<u8>, Errno> {
        if buf.len >= CONTROL_MAX {
            return Err(Errno::ENOBUFS);
        }
        self.mem.read_vec(buf.addr, buf.len).ok_or(Errno::EFAULT)
    }

    pub(in crate::syscall::calls) fn outgoing(&self, s: &Sock, buf: Buffer, call: &str) -> Result<Attachment, Halt> {
        if buf.len == 0 {
            return Ok(Attachment::default());
        }
        let raw = self.control_bytes(buf)?;
        let mut files = Vec::new();
        let mut cred = None;
        let policy = if s.netlink().is_some() {
            Policy::Netlink
        } else if s.local() {
            Policy::Local
        } else {
            Policy::Internet
        };
        for item in Control::new(&raw, crate::abi!(self, Width::Four, Width::Eight), policy) {
            match item? {
                Item::Rights(fds) => {
                    for fd in fds.as_chunks::<4>().0 {
                        let fd = u64::from(u32::from_le_bytes(*fd));
                        files.push(self.file(fd).cloned().ok_or(Errno::EBADF)?);
                    }
                }
                Item::Dropped => {}
                Item::Credentials(claim) => cred = Some(self.claimed(claim)?),
                Item::Unknown if policy != Policy::Internet => return Err(Errno::EINVAL.into()),
                Item::OtherLevel if policy != Policy::Internet => {}
                Item::Unknown | Item::OtherLevel => return Err(self.limit_halt(call, "with ancillary data", "")),
            }
        }
        if !files.is_empty() && !self.charge(byte_count(files.len()).saturating_mul(IN_FLIGHT_COST)) {
            return Err(Errno::ENOBUFS.into());
        }
        let files = files.into_iter().map(|file| PassedFile { file, user: None }).collect();
        Ok(Attachment { files, cred })
    }

    pub(in crate::syscall::calls) fn queue_rights(&self, with: &mut Attachment) -> Result<Vec<PassedFile>, Errno> {
        if with.files.is_empty() {
            return Ok(Vec::new());
        }
        let flight = &self.h.state().flight;
        let [user, _] = identity_state::creds(self);
        let user = user.real;
        let mut counts = flight.count.try_borrow_mut().map_err(|_| Errno::EIO)?;
        let flying = counts.get(&user).copied().unwrap_or(0);
        let may = |cap| identity_state::capable(self, cap);
        if !may(identity_state::CAP_SYS_RESOURCE) && !may(identity_state::CAP_SYS_ADMIN) && flying > byte_count(identity_state::nofile(self)) {
            return Err(Errno::ETOOMANYREFS);
        }
        let mut sockets = flight.sockets.try_borrow_mut().map_err(|_| Errno::EIO)?;
        sockets.retain(|w| w.strong_count() != 0);
        counts.insert(user, flying.saturating_add(byte_count(with.files.len())));
        for transfer in &mut with.files {
            transfer.user = Some(user);
            let file = transfer.file();
            if file.socket().is_some() && !sockets.iter().any(|w| core::ptr::eq(w.as_ptr(), Rc::as_ptr(file))) {
                sockets.push(Rc::downgrade(file))
            }
        }
        Ok(core::mem::take(&mut with.files))
    }

    pub(in crate::syscall::calls) fn give_control(&mut self, buf: Buffer, got: Delivery, install: Install) -> (u64, bool) {
        let room = if buf.addr == 0 { 0 } else { buf.len };
        let mut out = Output::new(crate::abi!(self, Width::Four, Width::Eight), room);
        for (level, kind, data) in got.control {
            if let Some((bytes, whole)) = out.message(level, kind, &data) {
                if self.put(buf.addr.saturating_add(out.used), &bytes).is_some() {
                    out.advance(whole)
                } else {
                    out.cut = true
                }
            }
        }
        if let Some(c) = got.cred {
            let data = [c.pid.to_le_bytes(), c.uid.to_le_bytes(), c.gid.to_le_bytes()].concat();
            if let Some((bytes, whole)) = out.message(SOL_SOCKET, SCM_CREDENTIALS, &data) {
                if self.put(buf.addr.saturating_add(out.used), &bytes).is_some() {
                    out.advance(whole)
                }
            }
        }
        if !got.files.is_empty() {
            let at = buf.addr.saturating_add(out.used);
            let fds = self.install_rights(&mut out, got.files, install);
            self.output_rights(at, &mut out, fds);
        }
        (out.used, out.cut)
    }

    fn install_rights(&mut self, out: &mut Output, files: Vec<Rc<File>>, install: Install) -> Vec<i32> {
        let sent = files.len();
        let mut fds = Vec::new();
        for f in files.into_iter().take(out.fds_room()) {
            let Ok(fd) = self.install(f, install == Install::CloseOnExec, 0) else { break };
            let Ok(fd) = i32::try_from(fd) else { break };
            fds.push(fd)
        }
        out.cut |= fds.len() < sent;
        fds
    }

    fn output_rights(&mut self, at: u64, out: &mut Output, fds: Vec<i32>) {
        if fds.is_empty() {
            return;
        }
        if let Some((bytes, whole)) = out.rights(&fds) {
            if self.put(at, &bytes).is_some() {
                out.advance(whole);
                return;
            }
        }
        // No installed descriptor can survive a fault writing the list.
        for fd in fds {
            if let Some(slot) = usize::try_from(fd).ok().and_then(|n| self.fds.get_mut(n)) {
                *slot = Default::default()
            }
        }
        out.cut = true;
    }
}

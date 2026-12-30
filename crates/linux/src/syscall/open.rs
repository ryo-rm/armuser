#![forbid(unsafe_code)]

use super::*;
use crate::answer::Answer;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::open::OpenFlags;

impl Proc {
    // A shared mapping can name the target through a different link.
    pub(super) fn shares(&self, path: &[u8]) -> bool {
        let maps = &self.h.state().shared_maps;
        maps.borrow().holds(path) || !maps.borrow().is_empty() && self.canonical_file(path).is_ok_and(|real| maps.borrow().holds(&real))
    }

    // O_PATH | O_NOFOLLOW names the link without opening anything on the host.
    pub(super) fn open_link(&mut self, path: Vec<u8>, flags: OpenFlags) -> Answer {
        let charged = FILE_BYTES.saturating_add(byte_count(path.len()));
        if !self.charge(charged) {
            return Err(Errno::ENFILE.into());
        }
        let mut file = File::new(self.h, -1, OpenFlags::PATH.union(OpenFlags::NOFOLLOW).bits());
        file.link = true;
        file.name = Some(Place::new(self.h, path, false, true));
        file.charged.set(charged);
        self.install(Rc::new(file), flags.contains(OpenFlags::CLOEXEC), 0)
    }

    #[cfg(feature = "aarch32")]
    pub(super) fn arm_truncation(&self, flags: OpenFlags, path: &[u8], worst: u64) -> Option<Errno> {
        if self.mem.is_arm()
            && flags.contains(OpenFlags::TRUNC)
            && !flags.contains(OpenFlags::LARGEFILE)
            && !flags.contains(OpenFlags::DIRECTORY)
            && !flags.exclusive()
            && self.stat_of(path, !flags.contains(OpenFlags::NOFOLLOW)).is_some_and(|s| crate::a32::calls::large_regular(&s))
        {
            self.h.state().release(worst);
            return Some(Errno::EOVERFLOW);
        }
        None
    }

    #[cfg(feature = "aarch32")]
    pub(super) fn large_open(&self, flags: OpenFlags, s: &ArmuHostStat) -> bool {
        self.mem.is_arm() && !flags.contains(OpenFlags::PATH) && !flags.contains(OpenFlags::LARGEFILE) && crate::a32::calls::large_regular(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_has_no_data_and_releases_its_charge_on_close() {
        let state = crate::host::Shared::new(Default::default());
        let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
        let before = state.charged.get();
        let flags = OpenFlags::PATH.union(OpenFlags::NOFOLLOW).union(OpenFlags::CLOEXEC);
        assert_eq!(p.open_link(b"/link".to_vec(), flags).ok(), Some(0));
        assert!(p.fds.first().unwrap().cloexec);
        assert_eq!(p.test_call(25, [0, 3, 0, 0, 0, 0]), (O_PATH | u64::from(OpenFlags::NOFOLLOW.bits())).cast_signed());
        assert_eq!(p.test_call(63, [0; 6]), Errno::EBADF.negated());
        assert_eq!(p.test_call(57, [0; 6]), 0);
        assert_eq!(state.charged.get(), before);
    }
}

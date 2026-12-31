#![forbid(unsafe_code)]

use super::*;
use crate::answer::{Answer, Halt};
use armuser_linux_logic::io;
use armuser_linux_logic::{errno::Errno, io::byte_count};

impl Proc {
    pub(super) fn chdir(&mut self, path_addr: u64) -> Answer {
        let path = self.string(path_addr).map_err(Halt::from_error)?;
        self.cwd = self.chdir_target(&path).map_err(Halt::from_error)?;
        Ok(0)
    }
    // The working directory that chdir of the path rel makes: a directory the process may reach and search, named without the links the path went
    // through, as getcwd reports it. A run started from a core asks it of the working directory the core names. Err is the negative errno.
    pub(crate) fn chdir_target(&self, rel: &[u8]) -> Result<Rc<Place>, i64> {
        if byte_count(rel.len()) >= PATH_MAX {
            return Err(Errno::ENAMETOOLONG.negated());
        }
        let path = self.resolve_name(i64::from(AT_FDCWD), rel)?;
        self.follows(&path, true)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, 0, &mut s);
        if r < 0 {
            return Err(i64::from(r));
        }
        if s.mode & 0o170000 != 0o040000 {
            return Err(Errno::ENOTDIR.negated());
        }
        if !self.permits_fs(&s, 1) {
            return Err(Errno::EACCES.negated());
        }
        let real = self.canonical(&path)?;
        let node = self.node_at(&real);
        let place = Place::new(self.h, if real.is_empty() { b"/".to_vec() } else { real }, true, false);
        if let Some(node) = node {
            self.track_node(node, &place);
        }
        Ok(place)
    }

    // fchdir: the directory of an open descriptor, an O_PATH one included. getcwd names the directory, whatever links the open went through.
    pub(super) fn enter_directory(&mut self, fd: io::Fd) -> Answer {
        let place = self.directory_file(fd).map_err(Halt::from_error)?;
        if place.state() == State::Named {
            // O_PATH can open a directory without search permission.
            if self.stat_of(&place.path(), true).is_some_and(|s| !self.permits_fs(&s, 1)) {
                return Err(Errno::EACCES.into());
            }
            self.settle_name(&place).map_err(Halt::from_error)?;
        }
        self.cwd = place;
        Ok(0)
    }

    pub(super) fn copy_directory_name(&mut self, dst: io::Buffer) -> Answer {
        let mut name = self.cwd.named().ok_or(Errno::ENOENT)?;
        let len = byte_count(name.len()).saturating_add(1);
        if len > dst.len {
            return Err(Errno::ERANGE.into());
        }
        name.push(0);
        self.put(dst.addr, &name).ok_or(Errno::EFAULT)?;
        Ok(len)
    }
}

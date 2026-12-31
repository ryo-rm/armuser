use crate::answer::Answer;
use crate::Proc;
use armuser_linux_logic::args::{uint, Args};
use armuser_linux_logic::descriptors::paths::{length, Access, At, ChangeOwner, Directory, Owner, Pair, ReadLink, Statx};
use armuser_linux_logic::io::{Buffer, Fd};

impl Proc {
    pub(super) fn current_directory(&mut self, [addr, len, ..]: Args) -> Answer {
        let dst = Buffer { addr, len };
        self.copy_directory_name(dst)
    }

    pub(super) fn change_directory(&mut self, [path, ..]: Args) -> Answer {
        self.chdir(path)
    }

    pub(super) fn change_directory_fd(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.enter_directory(fd)
    }

    pub(super) fn directory_entries(&mut self, args: Args) -> Answer {
        let q = Directory::parse(args)?;
        self.directory_records(u64::from(q.fd.get()), Buffer { addr: q.addr, len: u64::from(q.count) })
    }

    pub(super) fn stat_at_path(&mut self, [dir, path, buf, flags, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.stat_by_name(at, buf, u64::from(uint(flags)))
    }

    pub(super) fn stat_descriptor(&mut self, [fd, buf, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.fstat(u64::from(fd.get()), buf)
    }

    pub(super) fn extended_stat(&mut self, args: Args) -> Answer {
        let q = Statx::parse(args)?;
        self.stat_extended(q)
    }

    pub(super) fn filesystem_stat(&mut self, [path, buf, ..]: Args) -> Answer {
        self.filesystem_by_path(path, buf)
    }

    pub(super) fn filesystem_stat_fd(&mut self, [fd, buf, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.filesystem_by_fd(u64::from(fd.get()), buf)
    }

    pub(super) fn list_attributes(&mut self, [path, ..]: Args) -> Answer {
        self.listxattr(path, None)
    }

    pub(super) fn list_attributes_fd(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.listxattr(0, Some(u64::from(fd.get())))
    }

    pub(super) fn get_attribute(&mut self, [path, name, ..]: Args) -> Answer {
        self.attribute(path, None, name)
    }

    pub(super) fn get_attribute_fd(&mut self, [fd, name, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.attribute(0, Some(u64::from(fd.get())), name)
    }

    pub(super) fn make_directory(&mut self, [dir, path, mode, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.make_entry(at, uint(mode) & 0o1777)
    }

    pub(super) fn unlink_entry(&mut self, [dir, path, flags, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.remove_entry(at, u64::from(uint(flags)))
    }

    pub(super) fn rename_entry(&mut self, [a, b, c, d, ..]: Args) -> Answer {
        self.rename_with_flags([a, b, c, d, 0, 0])
    }

    pub(super) fn rename_with_flags(&mut self, args: Args) -> Answer {
        let q = Pair::rename(args)?;
        self.move_entry(q)
    }

    pub(super) fn change_times(&mut self, [dir, path, times, flags, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.update_times(at, times, u64::from(uint(flags)))
    }

    pub(super) fn read_link(&mut self, args: Args) -> Answer {
        let q = ReadLink::parse(args)?;
        self.read_link_at(q.at, q.dst)
    }

    pub(super) fn change_mode_fd(&mut self, [fd, mode, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.change_file_mode(u64::from(fd.get()), uint(mode))
    }

    pub(super) fn change_mode(&mut self, [dir, path, mode, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.change_path_mode(at, uint(mode))
    }

    pub(super) fn change_owner_fd(&mut self, [fd, uid, gid, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        let owner = Owner::new(uid, gid);
        self.fchown(u64::from(fd.get()), owner)
    }

    pub(super) fn change_owner(&mut self, args: Args) -> Answer {
        let q = ChangeOwner::parse(args)?;
        self.change_path_owner(q)
    }

    pub(super) fn symbolic_link(&mut self, [target, dir, path, ..]: Args) -> Answer {
        let at = At::new(dir, path);
        self.create_symlink(target, at)
    }

    pub(super) fn hard_link(&mut self, args: Args) -> Answer {
        let q = Pair::link(args)?;
        self.link_entry(q)
    }

    pub(super) fn truncate_path(&mut self, [path, raw, ..]: Args) -> Answer {
        self.resize_path(path, length(raw)?)
    }

    pub(super) fn truncate_descriptor(&mut self, [fd, raw, ..]: Args) -> Answer {
        let len = length(raw)?;
        let fd = Fd::parse(fd)?;
        self.resize_file(u64::from(fd.get()), len)
    }

    pub(super) fn check_access(&mut self, [dir, path, mode, ..]: Args) -> Answer {
        self.access_with_flags([dir, path, mode, 0, 0, 0])
    }

    pub(super) fn access_with_flags(&mut self, args: Args) -> Answer {
        let q = Access::parse(args)?;
        self.faccessat(q)
    }
}

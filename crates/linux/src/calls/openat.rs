#![forbid(unsafe_code)]

use crate::answer::{Answer, Halt};
use crate::host::{ArmuHostStat, FileKind, ARMU_HOST_AT_SYMLINK_NOFOLLOW};
use crate::procfs::Opened;
use crate::syscall::{Tail, DIR_BYTES, FILE_BYTES};
use crate::{File, Proc};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::open::{Open, OpenFlags as Flags};

impl Proc {
    pub(crate) fn openat(&mut self, [dirfd, path, flags, mode, ..]: Args) -> Answer {
        let request = Open::parse(dirfd, path, flags, mode)?;
        let flags = request.flags;
        let (path, tail) = self.resolve_entry(request.dirfd, request.path).map_err(Halt::from_error)?;
        let path = match self.open_virtual(path, tail, flags)? {
            Opened::Done(answer) => return Ok(answer),
            Opened::Host(path) => self.open_directory(path, tail, flags)?,
        };
        if flags.contains(Flags::NOFOLLOW) && (flags.contains(Flags::PATH) || flags.contains(Flags::DIRECTORY)) && self.is_link(&path) {
            if flags.contains(Flags::DIRECTORY) {
                return Err(Errno::ENOTDIR.into());
            }
            return self.open_link(path, flags);
        }
        if flags.contains(Flags::CREAT) && path.starts_with(b"/proc/") && self.stat_of(&path, false).is_none() {
            return Err(Errno::ENOENT.into());
        }
        self.open_host(path, tail, request)
    }

    fn open_directory(&self, path: Vec<u8>, tail: Tail, flags: Flags) -> Result<Vec<u8>, Halt> {
        if tail == Tail::Name {
            return Ok(path);
        }
        if !flags.contains(Flags::CREAT) {
            return self.must_be_dir(path, false).map_err(Halt::from_error);
        }
        // A trailing slash permits a missing final name only if the parent exists.
        let parent = match path.iter().rposition(|&c| c == b'/') {
            Some(0) | None => b"/",
            Some(cut) => path.get(..cut).ok_or_else(|| Halt::internal("invalid parent path"))?,
        };
        let exists = self.h.path_stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW).is_ok();
        let parent_exists = self.h.path_stat(parent, 0).is_ok();
        if exists || (tail == Tail::Slash && parent_exists) {
            Err(Errno::EISDIR.into())
        } else {
            Err(Errno::ENOENT.into())
        }
    }

    fn is_link(&self, path: &[u8]) -> bool {
        self.h.path_stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW).is_ok_and(|stat| stat.kind() == FileKind::Symlink)
    }

    fn open_host(&mut self, path: Vec<u8>, tail: Tail, request: Open) -> Answer {
        let flags = request.flags;
        let owner = self.check_open(&path, flags)?;
        // Reserve before creating or truncating. File owns the charge as soon as open succeeds.
        let charge = FILE_BYTES.saturating_add(byte_count(path.len())).saturating_add(DIR_BYTES);
        if !self.charge(charge) {
            return Err(Errno::ENFILE.into());
        }
        #[cfg(feature = "aarch32")]
        if let Some(error) = self.arm_truncation(flags, &path, charge) {
            return Err(error.into());
        }
        let (fd, host_flags) = match self.h.open_checked(&path, flags, request.mode & !self.umask) {
            Ok(handle) => handle,
            Err(error) => {
                self.h.state().release(charge);
                if matches!(error, Halt::Errno(Errno::ENOENT)) && !flags.contains(Flags::NOFOLLOW) {
                    return self.open_link_target(&path, tail, flags);
                }
                return Err(error);
            }
        };
        let mut status = flags.status();
        if !flags.contains(Flags::PATH) && crate::arm_only!(!self.mem.is_arm(), true) {
            status |= Flags::LARGEFILE.bits();
        }
        let file = File::opened(self.h, fd, status, path, host_flags);
        file.charged.set(charge);
        if let Some(birth) = owner {
            self.own_new_fd(fd, &birth)?;
        }
        let stat = self.h.file_stat(fd)?;
        self.install_open(file, flags, stat)
    }

    // A link on the host can lead back into the virtual tree.
    fn open_link_target(&mut self, path: &[u8], tail: Tail, flags: Flags) -> Answer {
        if let Some(target) = self.host_link_into(path) {
            if let Opened::Done(answer) = self.open_virtual(target, tail, flags)? {
                return Ok(answer);
            }
        }
        Err(Errno::ENOENT.into())
    }

    fn install_open(&mut self, mut file: File, flags: Flags, stat: ArmuHostStat) -> Answer {
        #[cfg(feature = "aarch32")]
        if self.large_open(flags, &stat) {
            return Err(Errno::EOVERFLOW.into());
        }
        let kind = stat.kind();
        if flags.contains(Flags::DIRECT) && kind != FileKind::Regular {
            return Err(Errno::EINVAL.into());
        }
        file.dir = kind == FileKind::Directory;
        file.chr = kind == FileKind::Character;
        file.rdev = stat.rdev;
        file.ino = stat.ino;
        file.file_identity = (file.dir || kind == FileKind::Regular).then_some(stat.file_identity);
        if kind == FileKind::Regular && flags.writes() {
            file.writing = Some(self.h.state().busy.borrow_mut().write(stat.ino));
        }
        if flags.contains(Flags::TRUNC) {
            self.file_changed(crate::shared_file::key(&file), 0, 0);
        }
        if !file.dir {
            self.h.state().release(DIR_BYTES);
            file.charged.set(file.charged.get().saturating_sub(DIR_BYTES));
        }
        self.install(Rc::new(file), flags.contains(Flags::CLOEXEC), 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, HostState, Shared};
    use crate::{GUEST_LO, PAGE};
    use core::ffi::c_void;

    const OPENAT: u64 = 56;

    extern "C" fn open(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32) -> i32 {
        42
    }
    extern "C" fn stat(_: *mut c_void, _: i32, _: *mut ArmuHostStat) -> i32 {
        0
    }

    #[test]
    fn host_failure_releases_the_charge_without_installing() {
        let host = Shared::new(HostState { table: ArmuHost { open: Some(open), ..Default::default() }, ..Default::default() });
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        p.put(GUEST_LO, b"/file\0").unwrap();
        let before = host.charged.get();
        assert_eq!(p.test_call(OPENAT, [0, GUEST_LO, 0, 0, 0, 0]), Errno::ENOSYS.negated());
        assert_eq!(host.charged.get(), before);
        assert!(p.file(0).is_none());
    }

    extern "C" fn fetch(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
        crate::ARMU_HOST_FETCH_FIRST
    }

    fn process(test: impl FnOnce(&mut Proc)) {
        let table = ArmuHost { open: Some(open), fstat: Some(stat), read: Some(fetch), ..Default::default() };
        let host = Shared::new(HostState { table, ..Default::default() });
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        p.put(GUEST_LO, b"/file\0").unwrap();
        test(&mut p);
    }

    #[test]
    fn absolute_path_installs_a_close_on_exec_descriptor() {
        process(|p| {
            assert_eq!(p.test_call(OPENAT, [99, GUEST_LO, u64::from(Flags::CLOEXEC.bits()), 0, 0, 0]), 0);
            assert!(p.fds.first().unwrap().cloexec);
            assert_eq!(p.file(0).unwrap().handle(), 42);
        });
    }

    #[test]
    fn open_names_the_path_before_the_host_can_create_a_file() {
        let row = crate::table::call("openat").unwrap();
        assert!(matches!(row.names, [crate::fetch::Named::Str(1)]));
    }

    #[test]
    fn first_read_of_an_open_file_can_request_a_fetch() {
        process(|p| {
            assert_eq!(p.test_call(OPENAT, [0, GUEST_LO, 0, 0, 0, 0]), 0);
            assert!(matches!(p.read_file([0, GUEST_LO, 1, 0, 0, 0]), Err(Halt::FetchFirst)));
            assert!(p.h.state().source.fetch.file_wanted());
            assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'/'));
        });
    }

    #[test]
    fn failed_ownership_stops_before_installing_the_file() {
        process(|p| {
            p.gid = 1;
            let before = p.h.state().charged.get();
            let flags = Flags::CREAT.union(Flags::EXCL);
            assert_eq!(p.test_call(OPENAT, [0, GUEST_LO, u64::from(flags.bits()), 0, 0, 0]), 0);
            assert!(matches!(p.stopped, Some((crate::ARMU_STOP_HOST, _))));
            assert_eq!(p.h.state().charged.get(), before);
            assert!(p.file(0).is_none());
        });
    }

    #[test]
    fn unterminated_path_crosses_the_mapping() {
        process(|p| {
            let last = GUEST_LO + PAGE - 1;
            p.put(last, b"x").unwrap();
            assert_eq!(p.test_call(OPENAT, [99, last, 0, 0, 0, 0]), Errno::EFAULT.negated());
        });
    }

    #[test]
    fn direct_io_checks_the_path_before_the_file_kind() {
        process(|p| assert_eq!(p.test_call(OPENAT, [0, 0, u64::from(Flags::DIRECT.bits()), 0, 0, 0]), Errno::EFAULT.negated()));
    }
}

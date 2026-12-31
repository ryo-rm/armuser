use super::*;
use crate::host::{ArmuHostStat, FileKind, ARMU_HOST_AT_SYMLINK_NOFOLLOW};
use crate::syscall::AT_FDCWD;
use armuser_linux_logic::descriptors::paths::{AttributeTarget, SetAttribute};

impl Proc {
    fn attribute_target(&self, target: AttributeTarget) -> Result<(bool, Option<ArmuHostStat>), Halt> {
        let (plain, stat) = match target {
            AttributeTarget::Descriptor(fd) => {
                let file = self.data_file(u64::from(fd.get())).ok_or(Errno::EBADF)?;
                let plain = file.pipe.is_none() && !file.chr && file.special.is_none();
                (plain, self.file_stat(&file).ok())
            }
            AttributeTarget::Path { addr, follow } => {
                let path = self.resolve_following(i64::from(AT_FDCWD), addr, follow).map_err(Halt::from_error)?;
                let mut stat = ArmuHostStat::default();
                let result = self.stat_path(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut stat);
                if result < 0 {
                    return Err(Halt::from_error(i64::from(result)));
                }
                (matches!(stat.kind(), FileKind::Regular | FileKind::Directory), Some(stat))
            }
        };
        if let Some(s) = stat {
            s.writable_mount()?;
        }
        Ok((plain, stat))
    }

    fn attribute_name(&self, addr: u64) -> Result<Vec<u8>, Halt> {
        let name = self.string(addr).map_err(Halt::from_error)?;
        if name.is_empty() || name.len() > 255 {
            return Err(Errno::ERANGE.into());
        }
        Ok(name)
    }

    pub(super) fn set_attribute(&self, at: AttributeAt, args: Args) -> Answer {
        let q = SetAttribute::parse(at, args)?;
        self.attribute_name(q.name)?;
        let value = q.value?;
        if value.len != 0 && self.mem.reach(value.addr, value.len) != value.len {
            return Err(Errno::EFAULT.into());
        }
        self.attribute_target(q.target?)?;
        Err(Errno::EOPNOTSUPP.into())
    }

    // Remove looks up the target before reading the name.
    pub(super) fn remove_attribute(&self, at: AttributeAt, [raw, name, ..]: Args) -> Answer {
        let (plain, stat) = self.attribute_target(at.target(raw)?)?;
        let name = self.attribute_name(name)?;
        if name.starts_with(b"user.") {
            if !plain {
                return Err(Errno::EPERM.into());
            }
            if let Some(s) = stat {
                let [user, _] = identity_state::creds(self);
                if s.kind() == FileKind::Directory
                    && s.mode & 0o1000 != 0
                    && s.uid != user.fs
                    && !identity_state::capable(self, identity_state::CAP_FOWNER)
                {
                    return Err(Errno::EPERM.into());
                }
                if !self.permits_fs(&s, 2) {
                    return Err(Errno::EACCES.into());
                }
            }
        } else if name.starts_with(b"trusted.") || name.starts_with(b"security.") {
            if !identity_state::capable(self, identity_state::CAP_SYS_ADMIN) {
                return Err(Errno::EPERM.into());
            }
        } else {
            return Err(Errno::EOPNOTSUPP.into());
        }
        Err(Errno::ENODATA.into())
    }
}

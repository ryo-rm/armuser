mod entries;

pub use entries::{DEV, FILE_MAX, ROOT};

pub const PROC_SUPER_MAGIC: u64 = 0x9fa0;
pub const SYSFS_MAGIC: u64 = 0x6265_6572;
pub const DIR: u32 = 0o040000;
pub const REG: u32 = 0o100000;
pub const LNK: u32 = 0o120000;
const CHR: u32 = 0o020000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Auxv,
    Cgroup,
    Cmdline,
    Comm,
    Environ,
    FdInfo,
    GidMap,
    Limits,
    Maps,
    Smaps,
    Mountinfo,
    Mounts,
    PidStat,
    Statm,
    Status,
    UidMap,
    Unix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkName {
    SelfLink,
    ThreadSelf,
    MountsLink,
    Cwd,
    Exe,
    Fd,
    RootLink,
    DevStdin,
    DevStdout,
    DevStderr,
    DevFd,
    DevShm,
    NetLink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SystemFile {
    Cpuinfo,
    Filesystems,
    Loadavg,
    Meminfo,
    Stat,
    Uptime,
    Version,
    Setting(&'static str),
    BootArgs,
    Devices,
    FileCount,
    Hostname,
    Osrelease,
    KernelVersion,
    Ostype,
    PidMax,
    Uuid,
    BootId,
    Overcommit,
    MaxMapCount,
    Tainted,
    PipeMaxSize,
    CoreId,
    PackageId,
    ClusterId,
    CoreList,
    CoreMask,
    PackageList,
    PackageMask,
    Possible,
    Present,
    Online,
    Offline,
    KernelMax,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Root,
    SysDir,
    SysKernel,
    SysRandom,
    SysVm,
    SysUser,
    ProcFs,
    SysFsKernel,
    Process, // a directory: /proc/PID, or /proc/PID/task/TID when the node has a tid
    TaskDir,
    FdDir,
    FdInfoDir,
    SysFs,
    SysDevices,
    SysSystem,
    SysCpu,
    CpuN,
    Topology,
    Ptmx,
    PtsPtmx,
    Pts,
    Slave,
    Tty,
    Text(Field),
    Symlink(LinkName),
    System(SystemFile),
    Net,
}

// One file of the tree. pid is the process of a file below /proc/PID, tid its thread below task/, n the number of a descriptor or a processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Node {
    pub what: What,
    pub pid: i64,
    pub tid: i64,
    pub n: u32,
}

impl Node {
    pub fn of(what: What) -> Node {
        Node { what, pid: 0, tid: 0, n: 0 }
    }
    pub fn with(self, what: What) -> Node {
        Node { what, ..self }
    }

    pub fn kind(self) -> u32 {
        use What::*;
        match self.what {
            Root | ProcFs | SysDir | SysKernel | SysRandom | SysVm | SysUser | SysFsKernel | Process | Net | TaskDir | FdDir | FdInfoDir | SysFs
            | SysDevices | SysSystem | SysCpu | CpuN | Topology | Pts => DIR,
            Ptmx | PtsPtmx | Slave | Tty => CHR,
            Symlink(_) => LNK,
            Text(_) | System(_) => REG,
        }
    }

    pub fn magic(self) -> u64 {
        use What::*;
        if matches!(self.what, Pts | PtsPtmx | Slave) {
            0x1cd1
        } else if matches!(self.what, Ptmx | Tty) {
            0x0102_1994
        } else if self.sysfs() {
            SYSFS_MAGIC
        } else {
            PROC_SUPER_MAGIC
        }
    }

    pub fn sysfs(self) -> bool {
        use SystemFile::*;
        use What::*;
        matches!(
            self.what,
            SysFs
                | SysDevices
                | SysSystem
                | SysCpu
                | CpuN
                | Topology
                | System(
                    CoreId
                        | PackageId
                        | ClusterId
                        | CoreList
                        | CoreMask
                        | PackageList
                        | PackageMask
                        | Possible
                        | Present
                        | Online
                        | Offline
                        | KernelMax
                )
        )
    }

    pub fn permissions(self) -> u32 {
        use Field::*;
        use SystemFile::*;
        use What::*;
        if matches!(self.what, Pts) {
            0o755
        } else if self.what == FdDir {
            0o500
        } else if matches!(self.what, Text(Environ | Auxv)) {
            0o400
        } else if matches!(
            self.what,
            System(Setting(_) | Hostname | PidMax | Overcommit | MaxMapCount | Tainted | PipeMaxSize) | Text(Comm | UidMap | GidMap)
        ) {
            0o644
        } else {
            match self.kind() {
                LNK => 0o777,
                DIR if self.sysfs() => 0o755,
                DIR => 0o555,
                _ => 0o444,
            }
        }
    }
}

// The decimal number a name is, without a sign or a leading zero.
pub fn number(name: &[u8]) -> Option<i64> {
    if name.len() > 1 && name.first() == Some(&b'0') || name.iter().any(|c| !c.is_ascii_digit()) {
        return None;
    }
    core::str::from_utf8(name).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_components_are_canonical() {
        assert_eq!(number(b"0"), Some(0));
        assert_eq!(number(b"923"), Some(923));
        for bad in [b"".as_slice(), b"00", b"01", b"+1", b"-2", b"9223372036854775808", b"1/2"] {
            assert_eq!(number(bad), None);
        }
    }

    #[test]
    fn only_the_process_directory_lists_task() {
        let process = Node::of(What::Process);
        let thread = Node { tid: 1, ..process };
        assert_eq!(process.entries().last(), Some(&(b"task".as_slice(), What::TaskDir)));
        assert_eq!(process.entries().split_last().unwrap().1, thread.entries());
    }
}

use super::{Field, LinkName, Node, SystemFile, What};

pub const ROOT: &[(&[u8], What)] = &[
    (b"cmdline", What::System(SystemFile::BootArgs)),
    (b"devices", What::System(SystemFile::Devices)),
    (b"cpuinfo", What::System(SystemFile::Cpuinfo)),
    (b"fs", What::ProcFs),
    (b"filesystems", What::System(SystemFile::Filesystems)),
    (b"loadavg", What::System(SystemFile::Loadavg)),
    (b"meminfo", What::System(SystemFile::Meminfo)),
    (b"mounts", What::Symlink(LinkName::MountsLink)),
    (b"net", What::Symlink(LinkName::NetLink)),
    (b"self", What::Symlink(LinkName::SelfLink)),
    (b"stat", What::System(SystemFile::Stat)),
    (b"sys", What::SysDir),
    (b"thread-self", What::Symlink(LinkName::ThreadSelf)),
    (b"uptime", What::System(SystemFile::Uptime)),
    (b"version", What::System(SystemFile::Version)),
];
const PROCESS: &[(&[u8], What)] = &[
    (b"auxv", What::Text(Field::Auxv)),
    (b"cgroup", What::Text(Field::Cgroup)),
    (b"cmdline", What::Text(Field::Cmdline)),
    (b"comm", What::Text(Field::Comm)),
    (b"cwd", What::Symlink(LinkName::Cwd)),
    (b"environ", What::Text(Field::Environ)),
    (b"exe", What::Symlink(LinkName::Exe)),
    (b"fd", What::FdDir),
    (b"fdinfo", What::FdInfoDir),
    (b"gid_map", What::Text(Field::GidMap)),
    (b"limits", What::Text(Field::Limits)),
    (b"maps", What::Text(Field::Maps)),
    (b"mountinfo", What::Text(Field::Mountinfo)),
    (b"mounts", What::Text(Field::Mounts)),
    (b"net", What::Net),
    (b"root", What::Symlink(LinkName::RootLink)),
    (b"smaps", What::Text(Field::Smaps)),
    (b"stat", What::Text(Field::PidStat)),
    (b"statm", What::Text(Field::Statm)),
    (b"status", What::Text(Field::Status)),
    (b"uid_map", What::Text(Field::UidMap)),
    (b"task", What::TaskDir), // of a process only: the last row
];
const SYS: &[(&[u8], What)] = &[(b"fs", What::SysFsKernel), (b"kernel", What::SysKernel), (b"user", What::SysUser), (b"vm", What::SysVm)];
pub const FILE_MAX: &str = "40165";
const FS: &[(&[u8], What)] = &[
    (b"file-max", What::System(SystemFile::Setting(FILE_MAX))),
    (b"file-nr", What::System(SystemFile::FileCount)),
    (b"pipe-max-size", What::System(SystemFile::PipeMaxSize)),
];
const KERNEL: &[(&[u8], What)] = &[
    (b"cap_last_cap", What::System(SystemFile::Setting("40"))),
    (b"overflowgid", What::System(SystemFile::Setting("65534"))),
    (b"overflowuid", What::System(SystemFile::Setting("65534"))),
    (b"randomize_va_space", What::System(SystemFile::Setting("2"))),
    (b"shmmax", What::System(SystemFile::Setting("18446744073692774399"))),
    (b"shmall", What::System(SystemFile::Setting("18446744073692774399"))),
    (b"shmmni", What::System(SystemFile::Setting("4096"))),
    (b"sem", What::System(SystemFile::Setting("32000\t1024000000\t500\t32000"))),
    (b"msgmni", What::System(SystemFile::Setting("32000"))),
    (b"msgmax", What::System(SystemFile::Setting("8192"))),
    (b"msgmnb", What::System(SystemFile::Setting("16384"))),
    (b"hostname", What::System(SystemFile::Hostname)),
    (b"osrelease", What::System(SystemFile::Osrelease)),
    (b"ostype", What::System(SystemFile::Ostype)),
    (b"pid_max", What::System(SystemFile::PidMax)),
    (b"random", What::SysRandom),
    (b"tainted", What::System(SystemFile::Tainted)),
    (b"version", What::System(SystemFile::KernelVersion)),
];
const RANDOM: &[(&[u8], What)] = &[(b"boot_id", What::System(SystemFile::BootId)), (b"uuid", What::System(SystemFile::Uuid))];
const VM: &[(&[u8], What)] = &[
    (b"mmap_min_addr", What::System(SystemFile::Setting("4096"))),
    (b"max_map_count", What::System(SystemFile::MaxMapCount)),
    (b"overcommit_memory", What::System(SystemFile::Overcommit)),
];
const CPU: &[(&[u8], What)] = &[
    (b"kernel_max", What::System(SystemFile::KernelMax)),
    (b"offline", What::System(SystemFile::Offline)),
    (b"online", What::System(SystemFile::Online)),
    (b"possible", What::System(SystemFile::Possible)),
    (b"present", What::System(SystemFile::Present)),
];
// The entries of /dev that are there when the host has none of the name.
pub const DEV: &[(&[u8], What)] = &[
    (b"fd", What::Symlink(LinkName::DevFd)),
    (b"ptmx", What::Ptmx),
    (b"pts", What::Pts),
    (b"shm", What::Symlink(LinkName::DevShm)),
    (b"stderr", What::Symlink(LinkName::DevStderr)),
    (b"stdin", What::Symlink(LinkName::DevStdin)),
    (b"stdout", What::Symlink(LinkName::DevStdout)),
    (b"tty", What::Tty),
];

const TOPOLOGY: &[(&[u8], What)] = &[
    (b"core_id", What::System(SystemFile::CoreId)),
    (b"cluster_id", What::System(SystemFile::ClusterId)),
    (b"physical_package_id", What::System(SystemFile::PackageId)),
    (b"core_cpus", What::System(SystemFile::CoreMask)),
    (b"thread_siblings", What::System(SystemFile::CoreMask)),
    (b"core_cpus_list", What::System(SystemFile::CoreList)),
    (b"thread_siblings_list", What::System(SystemFile::CoreList)),
    (b"package_cpus", What::System(SystemFile::PackageMask)),
    (b"core_siblings", What::System(SystemFile::PackageMask)),
    (b"cluster_cpus", What::System(SystemFile::PackageMask)),
    (b"package_cpus_list", What::System(SystemFile::PackageList)),
    (b"core_siblings_list", What::System(SystemFile::PackageList)),
    (b"cluster_cpus_list", What::System(SystemFile::PackageList)),
];

impl Node {
    // The fixed part of a directory in listing order.
    pub fn entries(self) -> &'static [(&'static [u8], What)] {
        use What::*;
        match self.what {
            Root => ROOT,
            Net => &[(b"unix", Text(Field::Unix))],
            SysDir => SYS,
            SysKernel => KERNEL,
            SysRandom => RANDOM,
            SysVm => VM,
            SysUser => &[(b"max_user_namespaces", System(SystemFile::Setting("1750")))],
            SysFsKernel => FS,
            Process if self.tid != 0 => PROCESS.split_last().map_or(&[], |(_, thread)| thread),
            Process => PROCESS,
            SysFs => &[(b"devices", SysDevices)],
            SysDevices => &[(b"system", SysSystem)],
            SysSystem => &[(b"cpu", SysCpu)],
            CpuN => &[(b"topology", Topology)],
            Topology => TOPOLOGY,
            SysCpu => CPU,
            Pts => &[(b"ptmx", PtsPtmx)],
            FdDir | FdInfoDir | TaskDir | ProcFs | Ptmx | PtsPtmx | Tty | Slave | Text(_) | System(_) | Symlink(_) => &[],
        }
    }
}

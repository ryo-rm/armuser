use super::ArmuHost;
use alloc::collections::BTreeMap;
use alloc::rc::Weak;
use core::cell::{Cell, RefCell};

impl ArmuHost {
    // Whether the table has every function a host must have (host.h says which may be null, and what the layer answers for each).
    pub(crate) fn complete(&self) -> bool {
        self.read.is_some()
            && self.write.is_some()
            && self.seek.is_some()
            && self.close.is_some()
            && self.open.is_some()
            && self.stat.is_some()
            && self.fstat.is_some()
            && self.readdir.is_some()
            && self.clock.is_some()
            && self.random.is_some()
            && self.mkdir.is_some()
            && self.unlink.is_some()
            && self.rename.is_some()
            && self.utimens.is_some()
            && self.readlink.is_some()
            && self.chmod.is_some()
            && self.fchmod.is_some()
            && self.chown.is_some()
            && self.fchown.is_some()
            && self.symlink.is_some()
            && self.ftruncate.is_some()
            && self.statfs.is_some()
    }
}
impl Default for ArmuHost {
    fn default() -> ArmuHost {
        ArmuHost::EMPTY
    }
}

// What the layer keeps about the host outside the table, so that a restored run can go on with a host of its own (linux.h, "Snapshot and restore").
#[derive(Default)]
pub(crate) struct HostState {
    // The copy of the caller's table that armu_linux_new took, with what a shorter table lacks left null. Written before the first Host is made.
    pub table: ArmuHost,
    // A notification or timer wake the run has not counted yet (ArmuLinux::pass). The mark is here and not in ArmuLinux because armu_linux_notify comes
    // from a host function, inside armu_linux_step, which holds the one exclusive reference to the run: this state is only ever shared.
    pub notified: Cell<bool>,
    pub job_changes: RefCell<Vec<crate::proc::ProcessEvent>>,
    // armu_linux_step is in progress. A host function that calls the layer on the run it was called from is refused by this mark, which the entry
    // points read before they take the run (Handle in lib.rs).
    pub running: Cell<bool>,
    pub epoch: Cell<u32>,       // counts restores: a file whose epoch is not this one holds a handle of a host that is gone
    pub mono_offset: Cell<i64>, // added to the host's monotonic clock to give the guest a clock that a restore does not set back
    pub mono_last: Cell<i64>,   // the last value the guest's monotonic clock gave (Host::clock)
    pub objects: Cell<u64>,     // the shared objects made since the run began (shared.rs)
    pub ran_ns: Cell<u64>,      // the CPU time every thread of every process has run since the run began (the user time of /proc/stat)
    #[cfg(target_family = "wasm")]
    pub replay_limit: Cell<u64>,
    #[cfg(target_family = "wasm")]
    pub replay_restore: Cell<bool>,
    pub(crate) locks: RefCell<crate::lock::Locks>, // the record locks of every process
    pub(crate) ofd_holders: Cell<i64>,
    pub(crate) shared_maps: RefCell<crate::lock::SharedMaps>, // the files that processes map MAP_SHARED as copies (mm.rs)
    // The shared objects of files (shared_file.rs), one for each file that a mapping shares, and whether one could not be written back.
    pub(crate) files: RefCell<BTreeMap<crate::shared_file::FileKey, Weak<crate::shared::Object>>>,
    pub(crate) lost_write: Cell<bool>,
    pub(crate) places: RefCell<crate::place::Places>, // the names of the working directories and open files, which renames rewrite
    pub(crate) busy: RefCell<crate::lock::Busy>,      // the files that are written or executed
    pub(crate) ipc: RefCell<crate::syscall::calls::ipc::Ipc>, // the System V objects of every process
    // What the processes share of the handles and of the queues (calls/handles_state.rs, calls/queues_state.rs).
    pub(crate) handles: RefCell<crate::syscall::calls::handles_state::Global>,
    pub(crate) queues: RefCell<crate::syscall::calls::queues_state::Global>,
    // The descriptors in flight (calls/passing_state.rs).
    pub(crate) flight: crate::syscall::calls::passing_state::Flight,
    // The names of the sockets (calls/sockets_state.rs).
    pub(crate) sockets: RefCell<crate::syscall::calls::sockets_state::Global>,
    pub(crate) startup: Cell<crate::Startup>,
    pub(crate) terminals: RefCell<crate::syscall::calls::terminals_state::Global>,
    pub(crate) charged: Cell<u64>,         // the bytes charged to the budget of host memory (calls/hooks.rs)
    pub(crate) timerfds: Cell<u64>,        // the timerfds that are open, in all processes (calls/timers_state.rs, armed)
    pub stale: Cell<Option<&'static str>>, // a file opened again after a restore is not the file it was: the run stops at the end of the system call (syscall.rs, dispatch)
    pub host_wait: Cell<bool>, // the system call in progress asked the host for bytes, room or events and got none: a wait it starts is one the host can end
    // The ends of the connections from outside the run that the embedder holds (calls/inbound_state.rs).
    pub(crate) inbound: RefCell<crate::syscall::calls::sockets_state::inbound_state::Inbound>,
    // The ports of the datagram sockets (calls/datagrams_state.rs).
    pub(crate) datagrams: RefCell<crate::syscall::calls::datagrams_state::Global>,
    // The netlink sockets, for the ports they hold (calls/netlink_state.rs).
    pub(crate) netlink: RefCell<crate::syscall::calls::netlink_state::Global>,
    // The first touches recorded, when the run asks for them (touch.rs).
    pub(crate) touch: RefCell<crate::touch::TouchLog>,
    pub(crate) profile_period: Cell<u64>,
    pub(crate) profile: RefCell<Option<armuser_elf::Profile>>,
    pub(crate) spaces: Cell<u64>,
    #[cfg(armuser_sched_trace)]
    pub(crate) traced_key: Cell<Option<[u32; 4]>>,
    // The page source of the run and its counts, when the run has one (source.rs).
    pub(crate) source: crate::source::State,
    pub(crate) hostcall_region_size: Cell<u64>, // armu_linux_config.hostcall_region_size: every engine is made with the region (hostcall.rs)
    pub(crate) direct_mmap: Cell<bool>,
    pub(crate) processors: Cell<u32>,
    pub(crate) reported_memory_bytes: u64,
    pub(crate) monotonic_passthrough: bool,
    pub(crate) start_ns: Cell<i64>,     // origin of guest uptime on the adjusted monotonic clock
    pub(crate) boot_id: Cell<[u8; 16]>, // /proc/sys/kernel/random/boot_id, zeros until it is first read
    pub(crate) inos: Cell<u64>,         // the inode numbers given to files without a handle of the host
    pub(crate) node_inos: RefCell<(BTreeMap<crate::procfs::Node, u32>, u32)>, // those of the files of /proc, and the last one given
    pub(crate) jit: crate::jit::Session,
    pub(crate) host_devices: Cell<bool>, // armu_linux_config.host_devices: the layer forwards the calls of the devices of the host (device.rs)
    // The process whose ioctl is inside armu_host.ioctl, for armu_linux_ioctl_read and _write, which the host calls on the run while the step holds it (device.rs).
    pub(crate) device_call: Cell<Option<core::ptr::NonNull<crate::Proc>>>,
}

impl HostState {
    pub(crate) fn new_ino(&self) -> u64 {
        self.inos.set(self.inos.get().wrapping_add(1));
        self.inos.get()
    }
}

// The one owner of the HostState of a run. It is a raw pointer and not a Box, because the state is shared for as long as it lives: every Host of the
// run and armu_linux_notify reach it while a run is in progress, and each reaches it through a shared reference made from this one pointer. A Box
// would claim to be the only way to it.
pub(crate) struct Shared(core::ptr::NonNull<HostState>);

#[allow(unsafe_code)]
impl Shared {
    pub fn new(state: HostState) -> Shared {
        Shared(core::ptr::NonNull::from(Box::leak(Box::new(state))))
    }
    pub fn as_ptr(&self) -> *const HostState {
        self.0.as_ptr()
    }
    // The table and the state behind the methods of Host. Every Host must be gone before this owner is dropped: ArmuLinux declares it last.
    pub fn host(&self) -> Host {
        Host(unsafe { core::ptr::addr_of!((*self.0.as_ptr()).table) }, self.0.as_ptr())
    }
}
#[allow(unsafe_code)]
impl core::ops::Deref for Shared {
    type Target = HostState;
    fn deref(&self) -> &HostState {
        unsafe { self.0.as_ref() }
    }
}
#[allow(unsafe_code)]
impl Drop for Shared {
    fn drop(&mut self) {
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

// The host table behind safe methods. Buffers are slices, so the host is never handed a length that its slice does not hold, and a count the host
// returns is clamped to the buffer it was given. A function the table does not have answers what host.h gives for it: ARMU_ERRNO_ENOSYS, or
// ARMU_ERRNO_EAGAIN from sleep and every event asked from poll; armu_linux_new has refused a table that lacks a required one.
#[derive(Clone, Copy)]
pub(crate) struct Host(pub(super) *const ArmuHost, pub(super) *const HostState);

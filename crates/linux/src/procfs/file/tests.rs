use super::*;
use crate::host::Shared;
use crate::syscall::calls::identity_state::{set_limit, RLIMIT_NOFILE};
use crate::syscall::Tail;
use crate::{GUEST_LO, PAGE};
use armuser_linux_logic::open::OpenFlags;

fn process(test: impl FnOnce(&mut Proc)) {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    test(&mut p);
}

#[test]
fn tail_and_exclusivity_refusals_precede_inode_assignment() {
    process(|p| {
        let exclusive = OpenFlags::CREAT.union(OpenFlags::EXCL);
        let path = b"/proc/self/stat";
        let node = p.node_at(path).unwrap();
        let seen = |p: &Proc| p.h.state().node_inos.borrow().0.contains_key(&node);
        assert!(matches!(p.open_virtual(path.to_vec(), Tail::Slash, exclusive), Err(Halt::Errno(Errno::ENOTDIR))));
        assert!(!seen(p));
        assert!(matches!(p.open_virtual(path.to_vec(), Tail::Name, exclusive), Err(Halt::Errno(Errno::EEXIST))));
        assert!(!seen(p));
        assert!(matches!(p.open_virtual(path.to_vec(), Tail::Name, OpenFlags::from_bits_truncate(0)), Ok(Opened::Done(_))));
        assert!(seen(p));
    });
}

#[test]
fn truncating_a_reopened_memfd_precedes_the_descriptor_limit() {
    process(|p| {
        let fd = p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]).cast_unsigned();
        assert_eq!(p.test_call(64, [fd, GUEST_LO, 8, 0, 0, 0]), 8);
        set_limit(p, RLIMIT_NOFILE, (0, 0));
        let path = format!("/proc/self/fd/{fd}").into_bytes();
        let flags = OpenFlags::TRUNC.union(OpenFlags::WRONLY);
        assert!(matches!(p.open_virtual(path, Tail::Name, flags), Err(Halt::Errno(Errno::EMFILE))));
        let file = p.file(fd).unwrap();
        assert_eq!(file.memfd().unwrap().size(), 0);
        assert_eq!(file.pos.get(), 8);
    })
}

#[test]
fn a_fault_caches_the_text_and_a_positioned_read_does_not_advance() {
    process(|p| {
        let proc = ProcFile::new(p.node_at(b"/proc/self/comm").unwrap());
        let file = File::new(p.h, -1, 0);
        p.th.comm[..4].copy_from_slice(b"abc\0");
        assert!(matches!(proc.read(p, &file, Buffer { addr: 0, len: 4 }), Err(Halt::Errno(Errno::EFAULT))));
        assert_eq!(file.pos.get(), 0);
        assert_eq!(file.charged.get(), 4);
        p.th.comm[..4].copy_from_slice(b"def\0");
        let request = Transfer { buf: Buffer { addr: GUEST_LO, len: 1 }, pos: 1 };
        assert_eq!(proc.at(p, &file, false, request).ok(), Some(1));
        assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'b'));
        assert_eq!(file.pos.get(), 0);
        assert_eq!(proc.read(p, &file, Buffer { addr: GUEST_LO, len: 1 }).ok(), Some(1));
        assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'd'));
        assert_eq!(file.pos.get(), 1);
    })
}

#[test]
fn short_directory_reads_keep_the_snapshot_until_rewind() {
    process(|p| {
        let dir = ProcFile::new(Node::of(What::Root));
        let mut file = File::new(p.h, -1, 0);
        file.dir = true;
        let before = p.ipc_cap();
        assert_eq!(dir.dirents(p, &file, &mut [0; 23], &mut 0, false), Errno::EINVAL.negated());
        assert!(file.charged.get() > 0);
        assert_eq!(file.cookie.get(), 0);
        assert_eq!(dir.dirents(p, &file, &mut [0; 24], &mut 0, false), 24);
        assert_eq!(file.cookie.get(), 1);
        assert_eq!(p.ipc_cap() + file.charged.get(), before);
        assert!(matches!(dir.seek(p, &file, i64::MAX, 1), Err(Halt::Errno(Errno::EINVAL))));
        assert_eq!(file.cookie.get(), 1);
        assert_eq!(p.ipc_cap() + file.charged.get(), before);
        assert_eq!(dir.seek(p, &file, 0, 0).ok(), Some(0));
        assert_eq!(p.ipc_cap(), before);
        assert!(dir.list.take().is_none());
    })
}

#[test]
fn the_inherited_socket_table_survives_exit_and_pid_reuse() {
    let host = Shared::new(Default::default());
    let mut parent = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    let path = b"/proc/self/net/unix";
    let node = parent.node_at(path).unwrap();
    let fd = parent.install_node(node, path.to_vec(), OpenFlags::from_bits_truncate(0)).ok().unwrap();
    let mut child = parent.snapshot(false).unwrap();
    child.pid = 200;
    child.th.tid = 200;
    assert!(child.mem.take(GUEST_LO, PAGE));
    drop(parent);
    assert_eq!(child.test_call(63, [fd, GUEST_LO, 3, 0, 0, 0]), 3);
    assert_eq!(child.mem.read_vec(GUEST_LO, 3).unwrap(), b"Num");
    host.places.borrow_mut().reuse_task(node.pid);
    assert_eq!(child.test_call(80, [fd, GUEST_LO, 0, 0, 0, 0]), 0);
    assert_eq!(child.test_call(67, [fd, GUEST_LO, 3, 0, 0, 0]), 3);
    assert_eq!(child.mem.read_vec(GUEST_LO, 3).unwrap(), b"Num");
}

#[test]
fn refreshing_the_socket_table_reuses_its_existing_charge() {
    process(|p| {
        let proc = ProcFile::new(p.node_at(b"/proc/self/net/unix").unwrap());
        let file = File::new(p.h, -1, 0);
        let request = Transfer { buf: Buffer { addr: GUEST_LO, len: 3 }, pos: 0 };
        assert_eq!(proc.at(p, &file, false, request).ok(), Some(3));
        assert!(p.charge(p.ipc_cap()));
        assert_eq!(proc.at(p, &file, false, request).ok(), Some(3));
        assert_eq!(p.ipc_cap(), 0);
    });
}

#[test]
fn the_socket_table_preserves_newlines_in_guest_and_host_names() {
    use crate::host::{ArmuHost, ArmuHostSockDiag, ArmuHostSockEmit, ArmuHostSockRows, HostState};
    use core::ffi::c_void;

    extern "C" fn list(_: *mut c_void, family: u8, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32 {
        let mut socket = ArmuHostSockDiag {
            size: u32::try_from(size_of::<ArmuHostSockDiag>()).unwrap_or_default(),
            family,
            kind: 1,
            state: 7,
            inode: 12345,
            name_len: 5,
            name: [0; 108],
        };
        for name in [b"/a\nb\0", b"\0c\n\0d"] {
            socket.name[..name.len()].copy_from_slice(name);
            let result = emit(rows, Some(&socket));
            if result != 0 {
                return result;
            }
        }
        0
    }
    let table = ArmuHost { sock_diag: Some(list), ..Default::default() };
    let host = Shared::new(HostState { table, ..Default::default() });
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.put(GUEST_LO, b"\x01\0\0x\ny").unwrap();
    assert_eq!(p.test_call(198, [1, 1, 0, 0, 0, 0]), 0);
    assert_eq!(p.test_call(200, [0, GUEST_LO, 6, 0, 0, 0]), 0);
    let path = b"/proc/self/net/unix";
    let fd = p.install_node(p.node_at(path).unwrap(), path.to_vec(), OpenFlags::from_bits_truncate(0)).ok().unwrap();
    let n = p.test_call(63, [fd, GUEST_LO, PAGE, 0, 0, 0]);
    assert!(n > 0, "read returned {n}");
    let text = p.mem.read_vec(GUEST_LO, n.cast_unsigned()).unwrap();
    assert!(text.windows(6).any(|w| w == b" @x\ny\n"));
    assert!(text.windows(6).any(|w| w == b" /a\nb\n"));
    assert!(text.ends_with(b" @c\n@d\n"));
}

#[test]
fn host_rows_stop_at_the_remaining_budget_before_growing_the_table() {
    use crate::host::{ArmuHost, ArmuHostSockDiag, ArmuHostSockEmit, ArmuHostSockRows, HostState};
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicBool, Ordering};

    static STOPPED: AtomicBool = AtomicBool::new(false);
    extern "C" fn list(_: *mut c_void, family: u8, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32 {
        let socket = ArmuHostSockDiag {
            size: u32::try_from(size_of::<ArmuHostSockDiag>()).unwrap_or_default(),
            family,
            kind: 5,
            state: 1,
            inode: 0,
            name_len: 0,
            name: [0; 108],
        };
        let first = emit(rows, Some(&socket));
        let before = rows.bytes.len();
        let second = emit(rows, Some(&socket));
        STOPPED.store(first == 0 && i64::from(second) == Errno::ENOMEM.negated() && rows.bytes.len() == before, Ordering::Relaxed);
        0
    }
    let table = ArmuHost { sock_diag: Some(list), ..Default::default() };
    let host = Shared::new(HostState { table, ..Default::default() });
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    let file = File::new(p.h, -1, 0);
    let proc = ProcFile::new(p.node_at(b"/proc/self/net/unix").unwrap());
    assert!(p.charge(p.ipc_cap() - 128));
    assert!(matches!(proc.read(&mut p, &file, Buffer { addr: GUEST_LO, len: 1 }), Err(Halt::Errno(Errno::ENOMEM))));
    assert!(STOPPED.load(Ordering::Relaxed));
    assert_eq!(p.ipc_cap(), 128);
}

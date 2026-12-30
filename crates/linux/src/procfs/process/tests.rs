use super::*;
use crate::host::Shared;

#[test]
fn stat_uses_the_requested_clock_even_when_the_leader_is_the_reader() {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.pid = 141;
    p.th.tid = 141;
    p.th.comm[..3].copy_from_slice(b"a\xffb");
    p.cpu_ns = 385_000_000;
    p.th.cpu_ns = 123_000_000;
    for (tid, time) in [(0, b"38"), (141, b"12")] {
        let node = Node { pid: p.pid, tid, ..Node::of(super::super::What::Process) };
        let stat = p.process_text(node, Field::PidStat, 0).unwrap();
        assert!(stat.starts_with(b"141 (a\xffb) "));
        assert_eq!(stat.split(|&b| b == b' ').count(), 52);
        assert_eq!(stat.split(|&b| b == b' ').nth(13), Some(time.as_slice()));
    }
}

#[test]
fn status_escapes_comm_and_includes_the_last_signal_and_processor() {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.h.state().processors.set(65);
    p.th.comm[..4].copy_from_slice(b"a\n\\b");
    p.sigactions[64][0] = 1;
    p.sigactions[1][0] = 2;
    let status = String::from_utf8(p.status_text(&p, &p.th)).unwrap();
    assert!(status.starts_with("Name:\ta\\n\\\\b\n"));
    assert!(status.contains("SigIgn:\t8000000000000000\nSigCgt:\t0000000000000001\n"));
    assert!(status.ends_with("Cpus_allowed:\t1,ffffffff,ffffffff\nCpus_allowed_list:\t0-64\n"));
}

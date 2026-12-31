use super::*;
use crate::host::Shared;

#[test]
fn numeric_threads_are_found_but_not_listed_at_the_root() {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.pid = 200;
    p.th.tid = 200;
    for tid in [214, 204, 209] {
        p.rest.push_back(Thread::new(tid, p.machine.new_cpu().unwrap()));
    }
    let root = Node::of(What::Root);
    let thread = p.descend(root, b"209").unwrap();
    assert_eq!((thread.pid, thread.tid), (200, 209));
    assert_eq!(p.descend(root, b"self/task/209"), Ok(thread));
    assert!(p.descend(root, b"self/task/0209").is_err());
    assert!(p.descend(thread, b"task").is_err());
    assert!(!p.children(root).iter().any(|(_, node)| *node == thread));
    let tasks = p.descend(root, b"200/task").unwrap();
    let tids: Vec<_> = p.children(tasks).iter().map(|(_, node)| node.tid).collect();
    assert_eq!(tids, [200, 204, 209, 214]);
}

#[test]
fn children_resolve_to_the_node_in_the_listing() {
    let host = Shared::new(Default::default());
    let p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.h.state().processors.set(33);
    let mut dirs = vec![Node::of(What::Root), Node::of(What::SysFs)];
    while let Some(dir) = dirs.pop() {
        for (name, node) in p.children(dir) {
            assert_eq!(p.child(dir, &name), Some(node));
            if node.kind() == DIR {
                dirs.push(node)
            }
        }
    }
}

#[test]
fn proc_aliases_cover_exactly_the_callers_numeric_tree() {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.pid = 200;
    p.th.tid = 214;
    for (alias, target) in [("self", "200"), ("thread-self", "200/task/214")] {
        for name in ["comm", "task", "fd/99", "net/unix", "net/dev", "missing/file"] {
            let via = format!("/proc/{alias}/{name}");
            let direct = format!("/proc/{target}/{name}");
            assert_eq!(p.own_node(via.as_bytes()), p.own_node(direct.as_bytes()));
            assert_eq!(p.resolve_name(-100, via.as_bytes()), p.resolve_name(-100, direct.as_bytes()));
        }
    }
    assert_eq!(p.own_node(b"/proc/200/net/dev"), None);
    assert_eq!(p.own_node(b"/proc/200/task/214/net/dev"), None);
    assert_eq!(p.own_node(b"/proc/200/net/stat/rt_cache"), None);
    assert_eq!(p.own_node(b"/proc/200/net/unix/missing"), Some(None));
    assert_eq!(p.own_node(b"/proc/200/missing"), Some(None));
    assert_eq!(p.own_node(b"/proc/201/net/unix"), None);
}

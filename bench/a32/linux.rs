// WASI runner for the static and dynamic ARM Linux recording fixtures.
use armuser_core::ffi::{RawJitConfig, RawJitStats};
use armuser_linux::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs};
use armuser_linux::*;
use std::{
    ffi::{c_void, CStr, CString},
    fs,
    ptr::null,
    time::Instant,
};
#[path = "../../crates/linux/tests/support/host.rs"]
mod host;

extern "C" {
    fn armu_linux_jit_enable(p: *mut c_void, c: *const RawJitConfig) -> i32;
    fn armu_linux_jit_stats(p: *mut c_void, out: *mut RawJitStats) -> i32;
}

#[derive(Default)]
struct Files {
    paths: Vec<(String, Vec<u8>)>,
    handles: Vec<(usize, usize)>,
    output: [Vec<u8>; 2],
}

// The run is single-threaded and owns the table for the duration of each call.
unsafe fn files<'a>(p: *mut c_void) -> &'a mut Files {
    &mut *p.cast()
}
unsafe extern "C" fn write(p: *mut c_void, fd: i32, b: *const c_void, n: usize) -> i32 {
    if fd >= 3 {
        let f = files(p);
        let Some((i, pos)) = f.handles.get_mut((fd - 3) as usize) else { return -9 };
        let data = &mut f.paths[*i].1;
        let Some(end) = pos.checked_add(n).filter(|&end| end <= 1 << 20) else { return -27 };
        data.resize(end.max(data.len()), 0);
        data[*pos..end].copy_from_slice(std::slice::from_raw_parts(b.cast(), n));
        *pos = end;
        return n as i32;
    }
    if !(1..=2).contains(&fd) {
        return -9;
    }
    files(p).output[fd as usize - 1].extend_from_slice(std::slice::from_raw_parts(b.cast(), n));
    n as i32
}
unsafe fn lookup(p: *mut c_void, path: *const u8, n: usize) -> Option<usize> {
    let name = std::slice::from_raw_parts(path, n);
    files(p).paths.iter().position(|(s, _)| s.as_bytes() == name)
}
unsafe extern "C" fn open(p: *mut c_void, path: *const u8, n: usize, flags: u32, _: u32) -> i32 {
    let i = match lookup(p, path, n) {
        Some(i) => i,
        None if flags & armuser_linux::host::ARMU_HOST_O_CREAT != 0 => {
            let f = files(p);
            f.paths.push((String::from_utf8_lossy(std::slice::from_raw_parts(path, n)).into_owned(), vec![]));
            f.paths.len() - 1
        }
        None => return -2,
    };
    let f = files(p);
    f.handles.push((i, 0));
    f.handles.len() as i32 + 2
}
unsafe fn describe(p: *mut c_void, i: usize, out: *mut ArmuHostStat) -> i32 {
    *out = ArmuHostStat {
        ino: i as u64 + 1,
        size: files(p).paths[i].1.len() as u64,
        mode: if i < 3 {
            0o40755
        } else if files(p).paths[i].0.starts_with("/lib/") {
            0o100755
        } else {
            0o100644
        },
        nlink: 1,
        ..Default::default()
    };
    0
}
unsafe extern "C" fn stat(p: *mut c_void, path: *const u8, n: usize, _: u32, out: *mut ArmuHostStat) -> i32 {
    let Some(i) = lookup(p, path, n) else { return -2 };
    describe(p, i, out)
}
unsafe extern "C" fn fstat(p: *mut c_void, fd: i32, out: *mut ArmuHostStat) -> i32 {
    let Some(&(i, _)) = files(p).handles.get((fd - 3) as usize) else { return -9 };
    describe(p, i, out)
}
unsafe extern "C" fn read(p: *mut c_void, fd: i32, b: *mut c_void, n: usize) -> i32 {
    let f = files(p);
    let Some((i, pos)) = f.handles.get_mut((fd - 3) as usize) else { return -9 };
    let data = &f.paths[*i].1;
    let len = n.min(data.len().saturating_sub(*pos));
    if len > 0 {
        std::ptr::copy_nonoverlapping(data[*pos..].as_ptr(), b.cast(), len);
        *pos += len;
    }
    len as i32
}
unsafe extern "C" fn seek(p: *mut c_void, fd: i32, off: i64, w: i32) -> i64 {
    let f = files(p);
    let Some((i, pos)) = f.handles.get_mut((fd - 3) as usize) else { return -9 };
    let base = match w {
        0 => 0,
        1 => *pos,
        2 => f.paths[*i].1.len(),
        _ => return -22,
    };
    let Some(next) = base.checked_add_signed(off as isize) else { return -22 };
    *pos = next;
    next as i64
}

fn table(f: &mut Files) -> ArmuHost {
    ArmuHost {
        user: std::ptr::from_mut(f).cast(),
        write: Some(write),
        open: Some(open),
        read: Some(read),
        seek: Some(seek),
        stat: Some(stat),
        fstat: Some(fstat),
        ..host::table()
    }
}

fn run(name: &str, dynamic: bool, threshold: Option<u32>) {
    let test = name.starts_with(|c: char| c.is_ascii_uppercase());
    let dir = if test {
        "tests"
    } else if dynamic {
        "dynamic"
    } else {
        "static"
    };
    let path = format!("{dir}/{name}");
    let file = fs::read(&path).unwrap();
    let mut f = Files::default();
    for d in ["/", "/lib", "/lib/arm-linux-gnueabihf"] {
        f.paths.push((d.into(), vec![]));
    }
    let mut err = String::new();
    let mut status = 0;
    if dynamic {
        err = fs::read_to_string(format!("{path}.objects")).unwrap();
        status = fs::read_to_string(format!("{path}.status")).unwrap().trim().parse().unwrap();
        for s in err.lines() {
            let base = s.rsplit('/').next().unwrap();
            f.paths.push((s.into(), fs::read(format!("{dir}/lib/{base}")).unwrap()));
        }
    }
    let t = table(&mut f);
    let cfg = ArmuLinuxConfig { host: &t, memory_bytes: 64 << 20, ..Default::default() };
    let mut p = std::ptr::null_mut();
    let program = CString::new(format!("./{name}")).unwrap();
    let args = if dynamic { [program.as_ptr(), null(), null(), null()] } else { [c"guest".as_ptr(), c"one".as_ptr(), c"two".as_ptr(), null()] };
    let env = if dynamic {
        [c"LC_ALL=C".as_ptr(), c"LD_LIBRARY_PATH=/lib/arm-linux-gnueabihf".as_ptr(), null()]
    } else {
        [c"A32_TEST=yes".as_ptr(), null(), null()]
    };
    let mut out = ArmuLinuxOutcome::default();
    let mut stats = RawJitStats { size: size_of::<RawJitStats>() as u32, ..Default::default() };
    unsafe {
        assert_eq!(armu_linux_new(&cfg, &mut p), 0);
        if let Some(n) = threshold.filter(|_| !test) {
            let c = RawJitConfig { size: 16, threshold: n, ..Default::default() };
            assert_eq!(armu_linux_jit_enable(p.cast(), &c), 0);
        }
        let rc = armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), env.as_ptr());
        assert_eq!(rc, 0, "{name} {:?}", CStr::from_ptr(armu_linux_message(p)));
        if test {
            let c = RawJitConfig { size: 16, threshold: 0, ..Default::default() };
            assert_eq!(armu_linux_jit_enable(p.cast(), &c), 0);
        }
        let start = Instant::now();
        assert_eq!(armu_linux_step(p, 200000000, &mut out), 0);
        let elapsed = start.elapsed().as_micros();
        assert_eq!(armu_linux_jit_stats(p.cast(), &mut stats), 0);
        println!(
            "{name} {threshold:?} {elapsed} us {} insns {} pages {} refused {} slots",
            stats.insns, stats.pages_compiled, stats.pages_refused, stats.pages_no_slot
        );
        if test {
            assert!(stats.insns > 0);
            if name == "SIGNAL" {
                assert_eq!((out.kind, out.signal), (ARMU_LINUX_SIGNAL, 11));
                armu_linux_free(p);
                return;
            }
        }
        assert_eq!(
            (out.kind, out.code),
            (ARMU_LINUX_EXIT, status),
            "{name} {} {:?} {:?}",
            out.signal,
            CStr::from_ptr(armu_linux_message(p)),
            String::from_utf8_lossy(&f.output[1])
        );
        armu_linux_free(p);
    }
    if test {
        return;
    }
    assert_eq!(f.output[1], err.as_bytes());
    let expected = fs::read(format!("{path}.stdout")).unwrap();
    if name == "auxv" {
        let prefix = expected.strip_suffix(b"AT_HWCAP=01f7b0d6 AT_HWCAP2=0000005f\n").unwrap();
        assert_eq!(f.output[0], [prefix, b"AT_HWCAP=01c7b0d6 AT_HWCAP2=0000001f\n"].concat());
    } else {
        assert_eq!(f.output[0], expected);
    }
}
fn workload(path: &str, args: &[String]) {
    let mut f = Files::default();
    for dir in ["/", "/lib", "/tmp"] {
        f.paths.push((dir.into(), vec![]));
    }
    for input in ["/text", "/bin"] {
        if args.iter().any(|arg| arg == input) {
            f.paths.push((input.into(), fs::read(format!("data{input}")).unwrap()));
        }
    }
    let file = fs::read(if args[0] == "busybox" { path.to_owned() } else { format!("data/{}", args[0]) }).unwrap();
    let strings: Vec<_> = args.iter().map(|arg| CString::new(arg.as_str()).unwrap()).collect();
    let argv: Vec<_> = strings.iter().map(|arg| arg.as_ptr()).chain([null()]).collect();
    let env = [c"LC_ALL=C".as_ptr(), null()];
    let t = table(&mut f);
    let cfg = ArmuLinuxConfig { host: &t, memory_bytes: 256 << 20, ..Default::default() };
    let jit = RawJitConfig { size: 16, threshold: 30000, ..Default::default() };
    let mut stats = RawJitStats { size: size_of::<RawJitStats>() as u32, ..Default::default() };
    let mut out = ArmuLinuxOutcome::default();
    let mut p = std::ptr::null_mut();
    unsafe {
        assert_eq!(armu_linux_new(&cfg, &mut p), 0);
        assert_eq!(armu_linux_jit_enable(p.cast(), &jit), 0);
        assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), argv.as_ptr(), env.as_ptr()), 0);
        let start = Instant::now();
        for _ in 0..32 {
            assert_eq!(armu_linux_step(p, 200_000_000, &mut out), 0);
            if out.kind != ARMU_LINUX_YIELD {
                break;
            }
        }
        let elapsed = start.elapsed().as_micros();
        assert_eq!(
            (out.kind, out.code),
            (ARMU_LINUX_EXIT, 0),
            "{:?} {}",
            CStr::from_ptr(armu_linux_message(p)),
            String::from_utf8_lossy(&f.output[1])
        );
        assert_eq!(armu_linux_jit_stats(p.cast(), &mut stats), 0);
        armu_linux_free(p);
        assert!(stats.insns > 0);
        let hash = f.output[0].iter().fold(0u64, |h, &b| h.wrapping_mul(31).wrapping_add(u64::from(b)));
        print!("{elapsed} compiled={} entries={} stdout={hash:016x}", stats.insns, stats.entries);
        if let Some(n) = armuser_core::__private::a32::helper_calls() {
            print!(" helpers={n}");
        }
        println!();
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() > 1 {
        return workload(&args[1], &args[2..]);
    }
    for name in ["SIGNAL", "KUSER", "RELOCATE", "EXCLUSIVE"] {
        run(name, false, Some(0));
    }
    for (i, name) in
        ["hello-arm", "hello-thumb", "work-arm", "work-thumb", "hello", "unwind", "math", "lookup", "auxv", "thread", "contention"].iter().enumerate()
    {
        for threshold in [None, Some(0), Some(30000)] {
            run(name, i >= 4, threshold);
        }
    }
}

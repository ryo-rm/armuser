use super::ArmuHost;
use core::ffi::c_void;
unsafe extern "C" fn clock(_: *mut c_void, _: i32) -> i64 {
    1_000_000_000
}
unsafe extern "C" fn random(_: *mut c_void, buf: *mut c_void, n: usize) -> i32 {
    core::ptr::write_bytes(buf.cast::<u8>(), 7, n);
    0
}
// The functions this guest never reaches: a table must have them (host.h).
unsafe extern "C" fn write(_: *mut c_void, _: i32, _: *const c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn seek(_: *mut c_void, _: i32, _: i64, _: i32) -> i64 {
    -38
}
unsafe extern "C" fn close(_: *mut c_void, _: i32) -> i32 {
    0
}
unsafe extern "C" fn by_path(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn stat(_: *mut c_void, _: *const u8, _: usize, _: u32, _: *mut super::ArmuHostStat) -> i32 {
    -38
}
unsafe extern "C" fn fstat(_: *mut c_void, _: i32, _: *mut super::ArmuHostStat) -> i32 {
    -38
}
unsafe extern "C" fn readdir(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn mkdir(_: *mut c_void, _: *const u8, _: usize, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn two_paths(_: *mut c_void, _: *const u8, _: usize, _: *const u8, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn utimens(_: *mut c_void, _: *const u8, _: usize, _: u32, _: i64, _: i64) -> i32 {
    -38
}
unsafe extern "C" fn readlink(_: *mut c_void, _: *const u8, _: usize, _: *mut c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn fchmod(_: *mut c_void, _: i32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn chown(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn fchown(_: *mut c_void, _: i32, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn ftruncate(_: *mut c_void, _: i32, _: i64) -> i32 {
    -38
}
unsafe extern "C" fn statfs(_: *mut c_void, _: *const u8, _: usize, _: *mut super::ArmuHostStatfs) -> i32 {
    -38
}

pub fn table() -> ArmuHost {
    ArmuHost {
        read: Some(empty_read),
        write: Some(write),
        seek: Some(seek),
        close: Some(close),
        open: Some(by_path),
        stat: Some(stat),
        fstat: Some(fstat),
        readdir: Some(readdir),
        clock: Some(clock),
        random: Some(random),
        mkdir: Some(mkdir),
        unlink: Some(mkdir),
        rename: Some(two_paths),
        utimens: Some(utimens),
        readlink: Some(readlink),
        chmod: Some(by_path),
        fchmod: Some(fchmod),
        chown: Some(chown),
        fchown: Some(fchown),
        symlink: Some(two_paths),
        ftruncate: Some(ftruncate),
        statfs: Some(statfs),
        ..ArmuHost::EMPTY
    }
}
unsafe extern "C" fn empty_read(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
    0
}

#![allow(unsafe_code)]
use crate::profile::{Profile, Sample, PROFILE_BUILD_ID_MAX, PROFILE_FRAMES_MAX, PROFILE_STRING_MAX, PROFILE_TYPES_MAX};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_NOMEM, ARMU_OK};
use core::ffi::{c_char, c_void};

extern "C" {
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

/// One sample (`armu_profile_sample`).
#[repr(C)]
pub struct ArmuProfileSample {
    /// The program counter, then the return addresses, innermost first.
    pub chain: *const u64,
    /// The addresses of `chain`.
    pub frames: usize,
    /// One value per sample type.
    pub values: *const i64,
    /// The values of `values`: the number of sample types.
    pub value_count: usize,
    /// The thread, the label `tid`.
    pub tid: i64,
    /// NULL, or the name of the thread, the label `thread`.
    pub thread: *const c_char,
    /// NULL, or the key of a label of the caller's.
    pub key: *const c_char,
    /// Its text: NULL exactly when `key` is.
    pub label: *const c_char,
    /// The address space of `chain`, whose mappings name its addresses.
    pub space: u64,
    /// Zero.
    pub reserved: [u64; 1],
}

type SinkFn = unsafe extern "C" fn(user: *mut c_void, bytes: *const c_void, n: usize) -> i32;

// A C string of at most PROFILE_STRING_MAX bytes, NULL as empty. None for a longer one: its end is not looked for past the bound.
unsafe fn text<'a>(s: *const c_char) -> Option<&'a [u8]> {
    if s.is_null() {
        return Some(&[]);
    }
    let p = s as *const u8;
    let mut n = 0;
    while n <= PROFILE_STRING_MAX {
        if *p.add(n) == 0 {
            return Some(core::slice::from_raw_parts(p, n));
        }
        n += 1;
    }
    None
}

unsafe fn slice<'a, T>(p: *const T, n: usize) -> &'a [T] {
    if n == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(p, n)
    }
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_new(limit: usize, out: *mut *mut Profile) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = core::ptr::null_mut();
    const _: () = assert!(core::mem::align_of::<Profile>() <= 8);
    let p = calloc(1, core::mem::size_of::<Profile>()) as *mut Profile;
    if p.is_null() {
        return ARMU_ERR_NOMEM;
    }
    p.write(Profile::new(limit));
    *out = p;
    ARMU_OK
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_free(p: *mut Profile) {
    if p.is_null() {
        return;
    }
    core::ptr::drop_in_place(p);
    free(p as *mut c_void);
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_sample_type(p: *mut Profile, kind: *const c_char, unit: *const c_char) -> i32 {
    let (Some(p), false, false) = (p.as_mut(), kind.is_null(), unit.is_null()) else { return ARMU_ERR_ARG };
    let (Some(kind), Some(unit)) = (text(kind), text(unit)) else { return ARMU_ERR_ARG };
    p.sample_type(kind, unit).err().unwrap_or(ARMU_OK)
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_period(p: *mut Profile, kind: u32, period: i64) -> i32 {
    let Some(p) = p.as_mut() else { return ARMU_ERR_ARG };
    p.set_period(kind as usize, period).err().unwrap_or(ARMU_OK)
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_mapping(
    p: *mut Profile,
    start: u64,
    limit: u64,
    offset: u64,
    file: *const c_char,
    build_id: *const c_void,
    build_id_size: usize,
) -> i32 {
    armu_profile_space_mapping(p, 0, start, limit, offset, file, build_id, build_id_size)
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn armu_profile_space_mapping(
    p: *mut Profile,
    space: u64,
    start: u64,
    limit: u64,
    offset: u64,
    file: *const c_char,
    build_id: *const c_void,
    build_id_size: usize,
) -> i32 {
    let Some(p) = p.as_mut() else { return ARMU_ERR_ARG };
    if (build_id.is_null() && build_id_size != 0) || build_id_size > PROFILE_BUILD_ID_MAX {
        return ARMU_ERR_ARG;
    }
    let Some(file) = text(file) else { return ARMU_ERR_ARG };
    p.mapping(space, start, limit, offset, file, slice(build_id as *const u8, build_id_size)).err().unwrap_or(ARMU_OK)
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_add(p: *mut Profile, s: *const ArmuProfileSample) -> i32 {
    let (Some(p), Some(s)) = (p.as_mut(), s.as_ref()) else { return ARMU_ERR_ARG };
    if (s.chain.is_null() && s.frames != 0)
        || s.frames > PROFILE_FRAMES_MAX
        || (s.values.is_null() && s.value_count != 0)
        || s.value_count > PROFILE_TYPES_MAX
        || s.key.is_null() != s.label.is_null()
        || s.reserved != [0; 1]
    {
        return ARMU_ERR_ARG;
    }
    let (Some(thread), Some(key), Some(label)) = (text(s.thread), text(s.key), text(s.label)) else { return ARMU_ERR_ARG };
    if !s.key.is_null() && (key.is_empty() || label.is_empty()) {
        return ARMU_ERR_ARG;
    }
    let sample = Sample { space: s.space, chain: slice(s.chain, s.frames), values: slice(s.values, s.value_count), tid: s.tid, thread, key, label };
    p.sample(&sample).err().unwrap_or(ARMU_OK)
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_clear(p: *mut Profile) -> i32 {
    let Some(p) = p.as_mut() else { return ARMU_ERR_ARG };
    p.clear().err().unwrap_or(ARMU_OK)
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_dropped(p: *const Profile) -> u64 {
    p.as_ref().map_or(0, |p| p.dropped())
}

#[no_mangle]
pub unsafe extern "C" fn armu_profile_write(p: *mut Profile, sink: Option<SinkFn>, user: *mut c_void, size: *mut u64) -> i32 {
    let (Some(p), Some(sink)) = (p.as_mut(), sink) else { return ARMU_ERR_ARG };
    let mut to = |b: &[u8]| sink(user, b.as_ptr() as *const c_void, b.len());
    match p.write(&mut to) {
        Ok(n) => {
            if !size.is_null() {
                *size = n;
            }
            ARMU_OK
        }
        Err(e) => e,
    }
}

use super::*;

// ---- the features (cpu.h) ----

/// `armu_feature_count`: the number of architecture features the core lists.
#[no_mangle]
pub extern "C" fn armu_feature_count() -> u32 {
    u32::try_from(FEATURES.len()).unwrap_or_default()
}
/// `armu_feature_name`: the NUL-terminated Arm name of feature `k`, or null.
#[no_mangle]
pub extern "C" fn armu_feature_name(k: u32) -> *const u8 {
    FEATURES.get(index(k)).map_or(core::ptr::null(), |f| f.name.as_ptr())
}
/// `armu_feature_bit`: the bit of feature `k` in a feature set, or `u32::MAX`.
#[no_mangle]
pub extern "C" fn armu_feature_bit(k: u32) -> u32 {
    FEATURES.get(index(k)).map_or(u32::MAX, |f| f.bit)
}
// The words of a feature set in this version: the one that holds every feature bit of features.rs.
pub(crate) const SET_WORDS: usize = 1;
/// `armu_feature_words`: the words of a feature set.
#[no_mangle]
pub extern "C" fn armu_feature_words() -> usize {
    SET_WORDS
}
// A supplied buffer is writable for words unaligned u64s. Refuse a short
// buffer before storing any word if a set bit would be omitted.
unsafe fn put_words(out: *mut u64, words: usize, set: &[u64]) -> i32 {
    if out.is_null() || core::alloc::Layout::array::<u64>(words).is_err() {
        return ARMU_ERR_ARG;
    }
    if set.iter().skip(words).any(|&word| word != 0) {
        return ARMU_ERR_SIZE;
    }
    for i in 0..words {
        // SAFETY: The caller owns the checked range, including any zero extension.
        unsafe { out.add(i).write_unaligned(set.get(i).copied().unwrap_or_default()) };
    }
    ARMU_OK
}
/// `armu_feature_mask`: the set of feature `k` alone.
///
/// # Safety
/// A supplied set must be writable for words entries.
#[no_mangle]
pub unsafe extern "C" fn armu_feature_mask(k: u32, set: *mut u64, words: usize) -> i32 {
    let Some(f) = FEATURES.get(index(k)) else { return ARMU_ERR_ARG };
    // SAFETY: The output count is the capacity supplied by the caller.
    unsafe { put_words(set, words, &[1 << f.bit]) }
}
/// `armu_feature_requires`: the features that feature `k` cannot be reported without, as a set.
///
/// # Safety
/// A supplied set must be writable for words entries.
#[no_mangle]
pub unsafe extern "C" fn armu_feature_requires(k: u32, set: *mut u64, words: usize) -> i32 {
    if FEATURES.get(index(k)).is_none() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The output count is the capacity supplied by the caller.
    unsafe { put_words(set, words, &[features::requires(index(k))]) }
}
/// `armu_features_default`: the set of every feature the core reports.
///
/// # Safety
/// A supplied set must be writable for words entries.
#[no_mangle]
pub unsafe extern "C" fn armu_features_default(set: *mut u64, words: usize) -> i32 {
    // SAFETY: The output count is the capacity supplied by the caller.
    unsafe { put_words(set, words, &[features::all()]) }
}
/// `armu_features_base`: the set of the features no engine is without.
///
/// # Safety
/// A supplied set must be writable for words entries.
#[no_mangle]
pub unsafe extern "C" fn armu_features_base(set: *mut u64, words: usize) -> i32 {
    // SAFETY: The output count is the capacity supplied by the caller.
    unsafe { put_words(set, words, &[features::floor()]) }
}
// The level that a NUL-terminated name C string names. Reads no byte after the first one that differs.
unsafe fn level_named(name: *const u8) -> Option<&'static Level> {
    if name.is_null() {
        return None;
    }
    LEVELS.iter().find(|level| {
        // SAFETY: Each stored name includes its NUL. The comparison stops at the first difference.
        level.name.bytes().enumerate().all(|(i, b)| unsafe { name.add(i).read() } == b)
    })
}
/// `armu_level_count`: the number of architecture levels an embedder can name.
#[no_mangle]
pub extern "C" fn armu_level_count() -> u32 {
    u32::try_from(LEVELS.len()).unwrap_or_default()
}
/// `armu_level_name`: the NUL-terminated name of level `k` (`"v8.2"`), or null.
#[no_mangle]
pub extern "C" fn armu_level_name(k: u32) -> *const u8 {
    LEVELS.get(index(k)).map_or(core::ptr::null(), |l| l.name.as_ptr())
}
/// `armu_level_features`: the feature set of a level, and how many of its mandatory features the core lacks.
///
/// # Safety
/// A supplied name must be NUL-terminated. Supply space for words entries and an optional count.
#[no_mangle]
pub unsafe extern "C" fn armu_level_features(name: *const u8, set: *mut u64, words: usize, missing: *mut u32) -> i32 {
    // SAFETY: The name remains readable through its terminator.
    let Some(l) = (unsafe { level_named(name) }) else { return ARMU_ERR_ARG };
    // SAFETY: The caller supplies the output capacity in words.
    let r = unsafe { put_words(set, words, &[features::level_set(l)]) };
    if r != ARMU_OK {
        return r;
    }
    // SAFETY: A non-null count output reserves one word.
    if let Some(missing) = unsafe { Output::new(missing) } {
        let mut n = 0u32;
        while features::level_missing(l, index(n)).is_some() {
            n += 1;
        }
        missing.write(n);
    }
    ARMU_OK
}
/// `armu_level_missing`: the name of the `i`-th mandatory feature of a level that the core lacks, or null.
///
/// # Safety
/// A non-null name must be readable through its NUL terminator.
#[no_mangle]
pub unsafe extern "C" fn armu_level_missing(name: *const u8, i: u32) -> *const u8 {
    // SAFETY: The supplied name remains readable through its terminator.
    let Some(l) = (unsafe { level_named(name) }) else { return core::ptr::null() };
    features::level_missing(l, index(i)).map_or(core::ptr::null(), |s| s.as_ptr())
}
/// `armu_engine_features`: the A64 feature set. Internal A32 handles return an empty set.
///
/// # Safety
/// A non-null engine must remain live for this call. A supplied set must hold words entries.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_features(e: *const RawEngine, set: *mut u64, words: usize) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The supplied output holds words entries.
    unsafe { put_words(set, words, &[e.features()]) }
}

/// `armu_engine_hwcaps`: the `AT_HWCAP` and `AT_HWCAP2` bits of Linux arm64 for the engine's features, as words.
///
/// # Safety
/// A non-null engine must remain live for this call. A supplied buffer must hold n words.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_hwcaps(e: *const RawEngine, words: *mut u64, n: usize) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let caps = e.caps();
    // SAFETY: The supplied output holds n entries.
    unsafe { put_words(words, n, &[caps.hwcap, caps.hwcap2]) }
}

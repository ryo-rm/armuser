use super::{Bound, Input, Refusal};
use alloc::rc::Rc;
use alloc::vec::Vec;

pub const NT_PRPSINFO: u32 = 3;
pub const NT_AUXV: u32 = 6;
pub const NT_SIGINFO: u32 = 0x5349_4749;
pub const NT_FILE: u32 = 0x4649_4c45;

pub enum ProcessState {
    Running,
    Stopped,
}

pub struct ProcessInfo {
    pub ids: [i64; 4],
    pub name: [u8; 16],
    pub args: [u8; 80],
}

impl ProcessInfo {
    pub const SIZE: usize = 136;

    pub fn encode(&self, state: ProcessState, credentials: [u32; 2]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(Self::SIZE);
        let prefix = match state {
            ProcessState::Running => [0, b'R'],
            ProcessState::Stopped => [3, b'T'],
        };
        bytes.extend_from_slice(&prefix);
        bytes.resize(16, 0);
        for v in credentials {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for id in self.ids {
            bytes.extend_from_slice(&i32::try_from(id).unwrap_or_default().to_le_bytes());
        }
        bytes.extend_from_slice(&self.name);
        bytes.extend_from_slice(&self.args);
        bytes
    }

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut r = Input::new(bytes);
        r.take(24)?;
        let mut id = || Some(i64::from(r.u32()?.cast_signed()));
        Some(Self { ids: [id()?, id()?, id()?, id()?], name: r.array()?, args: r.array()? })
    }
}

pub struct AuxVector(pub Vec<u8>);

impl AuxVector {
    pub fn entry(bytes: &[u8], kind: u64) -> Option<u64> {
        bytes.as_chunks::<16>().0.iter().find_map(|entry| {
            let (key, value) = Input::new(entry).pair()?;
            (key == kind).then_some(value)
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct FileMap<N = Rc<[u8]>> {
    pub start: u64,
    pub end: u64,
    pub offset: u64,
    pub name: N,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FileError {
    Short,
    Count,
    Limit(u64),
    Memory,
    Names,
    Offset,
    Empty,
    Overlap,
}

impl FileMap {
    fn parse_one(bytes: &[u8], page: u64, name: &[u8]) -> Result<Self, FileError> {
        let mut r = Input::new(bytes);
        let (start, end) = r.pair().ok_or(FileError::Short)?;
        let offset = r.u64().and_then(|v| v.checked_mul(page)).ok_or(FileError::Offset)?;
        if start >= end {
            return Err(FileError::Empty);
        }
        // Linux writes names longer than PATH_MAX. The bound of the note is the bound of its names together.
        Ok(Self { start, end, offset, name: Rc::from(name) })
    }

    /// NT_FILE has one triple per mapping followed by their NUL-separated names in the same order.
    pub fn parse(bytes: &[u8], limit: Bound) -> Result<Vec<Self>, FileError> {
        let mut r = Input::new(bytes);
        let (raw, page) = r.pair().ok_or(FileError::Short)?;
        let count = usize::try_from(raw).map_err(|_| FileError::Count)?;
        let size = count.checked_mul(24).ok_or(FileError::Count)?;
        let entries = r.take(size).ok_or(FileError::Count)?;
        if !page.is_power_of_two() || page > 1 << 20 {
            return Err(FileError::Count);
        }
        let mut names = bytes.get(r.position()..).ok_or(FileError::Short)?.split(|&c| c == 0);
        let mut maps = limit.list(count).map_err(|e| match e {
            Refusal::Limit => FileError::Limit(raw),
            Refusal::Memory => FileError::Memory,
        })?;
        for entry in entries.as_chunks::<24>().0 {
            let name = names.next().ok_or(FileError::Names)?;
            maps.push(Self::parse_one(entry, page, name)?);
        }
        // A terminating NUL leaves a final slice, even when it is empty.
        names.next().ok_or(FileError::Names)?;
        maps.sort_unstable_by_key(|m| m.start);
        if maps.array_windows().any(|[a, b]| a.end > b.start) {
            return Err(FileError::Overlap);
        }
        Ok(maps)
    }
}

impl FileMap<&[u8]> {
    pub fn encode(files: &[Self]) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&u64::try_from(files.len()).ok()?.to_le_bytes());
        bytes.extend_from_slice(&crate::addr::PAGE.to_le_bytes());
        for f in files {
            for v in [f.start, f.end, f.offset / crate::addr::PAGE] {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        for f in files {
            bytes.extend_from_slice(f.name);
            bytes.push(0);
        }
        Some(bytes)
    }
}

pub fn normalized(path: &[u8]) -> bool {
    path == b"/"
        || path
            .strip_prefix(b"/")
            .is_some_and(|tail| !tail.contains(&0) && tail.split(|&c| c == b'/').all(|c| !c.is_empty() && c != b"." && c != b".."))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notes_use_arm64_field_widths_and_page_offsets() {
        let ps = ProcessInfo { ids: [103, 100, 100, 100], name: [0; 16], args: [0; 80] };
        let bytes = ps.encode(ProcessState::Stopped, [1000, 1001]);
        assert_eq!(bytes.len(), ProcessInfo::SIZE);
        assert_eq!(ProcessInfo::parse(&bytes).unwrap().ids, ps.ids);
        let file = FileMap { start: 4096, end: 8192, offset: 12288, name: b"/path".as_slice() };
        let bytes = FileMap::encode(&[file]).unwrap();
        assert_eq!(&bytes[32..40], &3u64.to_le_bytes());
        let maps = FileMap::parse(&bytes, Bound::new(1)).unwrap();
        assert_eq!(maps[0].offset, 12288);
        assert_eq!(*maps[0].name, *b"/path");
    }

    #[test]
    fn counts_and_offsets_must_fit() {
        let file = |count: u64, offset: u64| [count, 4096, 0, 1, offset].map(u64::to_le_bytes).concat();
        assert_eq!(FileMap::parse(&file(u64::MAX, 0), Bound::new(1)), Err(FileError::Count));
        assert_eq!(FileMap::parse(&file(1, u64::MAX), Bound::new(1)), Err(FileError::Offset));
        assert_eq!(FileMap::parse(&file(1, 0), Bound::new(0)), Err(FileError::Limit(1)));
    }

    #[test]
    fn paths_stay_with_their_ranges_after_sorting() {
        let mut file = [2u64, 4096, 2, 3, 1, 0, 2, 0].map(u64::to_le_bytes).concat();
        file.extend_from_slice(b"/second\0/first\0");
        let maps = FileMap::parse(&file, Bound::new(2)).unwrap();
        assert_eq!(*maps[0].name, *b"/first");
        assert_eq!(maps[1].offset, 4096);
        file[48..56].copy_from_slice(&3u64.to_le_bytes());
        assert_eq!(FileMap::parse(&file, Bound::new(2)), Err(FileError::Overlap));
    }

    #[test]
    fn auxv_uses_the_first_complete_entry() {
        let bytes = [3u64, 5, 3, 6, 7].map(u64::to_le_bytes).concat();
        assert_eq!(AuxVector::entry(&bytes, 3), Some(5));
        assert_eq!(AuxVector::entry(&bytes, 7), None);
    }
}

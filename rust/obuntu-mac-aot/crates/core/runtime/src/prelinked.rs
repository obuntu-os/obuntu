//! Libraries whose inner addresses are filled in already. A program's helpers all load the same
//! large library, and each would fill in hundreds of thousands of addresses, in memory of its own.
//! Instead a library gets one place on this computer, chosen at random, and a file with its data as
//! it is there. All processes show that file in their memory, and have what they do not change in
//! common. Where the place is taken, a library is loaded as it always was.

use obuntu_macho::{MachOImage, RebaseEntry};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const PAGE: usize = 4096;
const MAGIC: &[u8; 8] = b"OMACPRE1";
/// Fewer addresses than this are as quickly filled in.
const WORTH_IT: usize = 4096;

/// The data of a library as it is at its place.
pub(crate) struct Ready {
    base: usize,
    file: File,
    /// By the address a segment asks for: where in the file it is, and how long.
    parts: Vec<(u64, u64, u64)>,
}
impl Ready {
    /// Where a segment's data is, if addresses had to be filled in there.
    pub fn part(&self, vmaddr: u64) -> Option<(&File, usize, usize)> {
        self.parts.iter().find(|p| p.0 == vmaddr).map(|p| (&self.file, p.1 as usize, p.2 as usize))
    }
    /// Sets the place aside, if it is free.
    pub fn reserve(&self, span: usize) -> Option<*mut u8> {
        unsafe extern "C" {
            fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
            fn munmap(addr: *mut u8, len: usize) -> i32;
        }
        /// Private, of no file, and never in the place of something else.
        const HERE_OR_NOWHERE: i32 = 0x02 | 0x20 | 0x10_0000;
        let want = self.base as *mut u8;
        let got = unsafe { mmap(want, span, 0, HERE_OR_NOWHERE, -1, 0) };
        if got != want && got as isize != -1 {
            unsafe { munmap(got, span) };
        }
        (got == want).then_some(got)
    }
}

fn folder() -> Option<PathBuf> {
    Some(crate::arm64_cache::cache_dir()?.with_file_name("linked-v1"))
}
/// What tells one version of a library from another.
fn mark(path: &Path, file: &File, slice_at: usize) -> Option<Vec<u8>> {
    let m = file.metadata().ok()?;
    let mut all = Vec::new();
    for v in [m.dev(), m.ino(), m.size(), m.mtime() as u64, m.mtime_nsec() as u64, slice_at as u64] {
        all.extend(v.to_le_bytes());
    }
    all.extend(path.as_os_str().as_encoded_bytes());
    Some(all)
}
fn name_of(mark: &[u8]) -> String {
    let h = |seed: u64| mark.iter().fold(seed, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{:016x}{:016x}.linked", h(0xcbf2_9ce4_8422_2325), h(0x9e37_79b9_7f4a_7c15))
}
/// A number in the head of a file.
fn number(head: &[u8], i: usize) -> Option<u64> {
    let at = i.checked_mul(8)?.checked_add(8)?;
    Some(u64::from_le_bytes(head.get(at..at.checked_add(8)?)?.try_into().ok()?))
}
/// The mark in the head of a file, after its segments.
fn marked(head: &[u8]) -> Option<&[u8]> {
    let (count, long) = (number(head, 1)? as usize, number(head, 2)? as usize);
    let from = count.checked_mul(3)?.checked_add(4)?.checked_mul(8)?;
    head.get(from..from.checked_add(long)?)
}

/// What was made ready for a library before.
pub(crate) fn find(path: &Path, file: &File, slice_at: usize) -> Option<Ready> {
    let mark = mark(path, file, slice_at)?;
    read(&folder()?.join(name_of(&mark)), &mark)
}
fn read(at: &Path, mark: &[u8]) -> Option<Ready> {
    extern "C" {
        fn getuid() -> u32;
    }
    let mut file = File::open(at).ok()?;
    let m = file.metadata().ok()?;
    // Only what nobody else could have written.
    if m.uid() != unsafe { getuid() } || m.mode() & 0o022 != 0 {
        return None;
    }
    let mut head = [0u8; PAGE];
    file.read_exact(&mut head).ok()?;
    if !head.starts_with(MAGIC) || marked(&head)? != mark {
        return None;
    }
    let base = number(&head, 0)?;
    let parts: Vec<_> = (0..number(&head, 1)? as usize)
        .map(|i| Some((number(&head, 3 + i * 3)?, number(&head, 4 + i * 3)?, number(&head, 5 + i * 3)?)))
        .collect::<Option<_>>()?;
    let whole = parts.iter().all(|p| p.1 % PAGE as u64 == 0 && p.1.checked_add(p.2).is_some_and(|end| end <= m.len()));
    (base != 0 && base % PAGE as u64 == 0 && whole).then_some(Ready { base: base as usize, file, parts })
}

/// Makes a library ready at a place of its own, for this process and those to come. `lowest` is
/// the first address the library asks for.
pub(crate) fn make(path: &Path, file: &File, slice_at: usize, macho: &MachOImage, slice: &[u8], rebases: &[RebaseEntry], lowest: u64) -> Option<Ready> {
    if rebases.len() < WORTH_IT {
        return None;
    }
    let mark = mark(path, file, slice_at)?;
    let folder = folder()?;
    // Below what the system hands out, and far from anything else.
    const FROM: u64 = 0x6000_0000_0000;
    const PLACES: u64 = 0x1000_0000_0000 >> 21;
    let mut random = [0u8; 8];
    File::open("/dev/urandom").ok()?.read_exact(&mut random).ok()?;
    let base = FROM + ((u64::from_le_bytes(random) % PLACES) << 21);
    let slide = base.wrapping_sub(lowest);

    let mut parts = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    let mut done = 0;
    for seg in macho.segments.iter().filter(|s| s.name != "__TEXT") {
        let of = |r: &&RebaseEntry| r.address >= seg.vmaddr && r.address + 8 <= seg.vmaddr + seg.filesize;
        if !rebases.iter().any(|r| of(&r)) {
            continue;
        }
        let mut data = slice.get(seg.fileoff as usize..(seg.fileoff + seg.filesize) as usize)?.to_vec();
        for r in rebases.iter().filter(of) {
            let at = (r.address - seg.vmaddr) as usize;
            data[at..at + 8].copy_from_slice(&moved(r.target_va, slide).to_le_bytes());
            done += 1;
        }
        parts.push((seg.vmaddr, (PAGE + body.len()) as u64, data.len() as u64));
        data.resize(data.len().next_multiple_of(PAGE), 0);
        body.extend(data);
    }
    // Every one has to be in there, as nobody fills them in later.
    if done != rebases.len() {
        return None;
    }
    let mut head = MAGIC.to_vec();
    for v in [base, parts.len() as u64, mark.len() as u64].into_iter().chain(parts.iter().flat_map(|p| [p.0, p.1, p.2])) {
        head.extend(v.to_le_bytes());
    }
    head.extend(&mark);
    if head.len() > PAGE {
        return None;
    }
    head.resize(PAGE, 0);
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).ok()?;
    forget_old(&folder);
    let at = folder.join(name_of(&mark));
    let new = at.with_extension(format!("new{}", std::process::id()));
    let written = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new).and_then(|mut f| {
        f.write_all(&head)?;
        f.write_all(&body)
    });
    if written.is_err() || fs::rename(&new, &at).is_err() {
        let _ = fs::remove_file(&new);
        return None;
    }
    read(&at, &mark)
}
/// An address inside a library that is so much further; its highest letters say other things.
pub(crate) fn moved(to: u64, slide: u64) -> u64 {
    const TAG: u64 = 0xff00_0000_0000_0000;
    (to & TAG) | ((to & !TAG).wrapping_add(slide) & !TAG)
}
/// Takes away what was for libraries that have since changed or gone.
fn forget_old(folder: &Path) {
    use std::os::unix::ffi::OsStrExt;
    /// The numbers before the path in a mark.
    const NUMBERS: usize = 48;
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let mut head = [0u8; PAGE];
        let Ok(f) = File::open(e.path()) else { continue };
        if f.read_exact_at(&mut head, 0).is_err() || !head.starts_with(MAGIC) {
            continue;
        }
        let Some(had) = marked(&head).filter(|m| m.len() > NUMBERS) else { continue };
        let path = Path::new(std::ffi::OsStr::from_bytes(&had[NUMBERS..]));
        let slice_at = u64::from_le_bytes(had[NUMBERS - 8..NUMBERS].try_into().unwrap_or_default()) as usize;
        if File::open(path).ok().and_then(|f| mark(path, &f, slice_at)).is_none_or(|now| now != had) {
            let _ = fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_moves_and_keeps_its_letters() {
        assert_eq!(moved(0x8000_0000_0000_1000, 0x6000_0000_0000), 0x8000_6000_0000_1000);
        assert_eq!(moved(0x1_0000_1000, 0x6000_0000_0000u64.wrapping_sub(0x1_0000_0000)), 0x6000_0000_1000);
    }

    #[test]
    fn what_was_made_ready_is_only_for_that_library() {
        let dir = std::env::temp_dir().join(format!("linked-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let lib = dir.join("lib");
        fs::write(&lib, b"one").unwrap();
        let now = mark(&lib, &File::open(&lib).unwrap(), 0).unwrap();
        let mut head = MAGIC.to_vec();
        for v in [0x6000_0000_0000u64, 1, now.len() as u64, 0x4000, PAGE as u64, 5] {
            head.extend(v.to_le_bytes());
        }
        head.extend(&now);
        head.resize(PAGE, 0);
        head.extend(b"hello");
        let at = dir.join(name_of(&now));
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&at).unwrap().write_all(&head).unwrap();
        let r = read(&at, &now).expect("it is as it was written");
        assert_eq!((r.base, r.part(0x4000).map(|p| (p.1, p.2)), r.part(0).is_none()), (0x6000_0000_0000, Some((PAGE, 5)), true));
        assert!(read(&at, b"another").is_none());
        forget_old(&dir);
        assert!(at.exists());
        fs::write(&lib, b"a new version").unwrap();
        forget_old(&dir);
        assert!(!at.exists(), "it is of no use any more");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_place_that_is_taken_is_left_alone() {
        let r = Ready { base: 0x6fff_0000_0000, file: File::open("/dev/null").unwrap(), parts: Vec::new() };
        assert!(r.reserve(2 * PAGE).is_some());
        assert!(r.reserve(PAGE).is_none());
    }
}

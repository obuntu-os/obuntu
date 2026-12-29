//! What the loaded libraries export. Each has its names in a tree of its own, which is looked
//! through where it is: in the file, that all processes share. Nothing is copied.

use obuntu_macho::exports::{branches, each_export, export_at, find_export, ExportKind};
use obuntu_macho::{Arch, MachOImage};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// One library.
pub(crate) struct Library {
    pub path: PathBuf,
    pub arch: Arch,
    pub image: usize,
    start: usize,
    slide: i64,
    /// Where it wants to be, from which its tree counts.
    base: u64,
    tree: &'static [u8],
    /// Which beginnings the names in it have: most libraries lack a name, and this tells so at once.
    begins: Beginnings,
    /// For one without a tree: what its table of symbols says others may use.
    named: HashMap<String, usize>,
    symbols: &'static [[u8; SYMBOL]],
    names: &'static [u8],
    /// Where in it each export is, with its node; made when somebody asks what is at an address.
    places: OnceLock<Vec<(u32, u32)>>,
}
/// A set of the first letters of names, that may take others for its own but misses none.
struct Beginnings(Box<[u64; 128]>);
impl Beginnings {
    const LETTERS: usize = 10;
    fn of(tree: &[u8]) -> Beginnings {
        let mut all = Beginnings(Box::new([0; 128]));
        fn go(tree: &[u8], node: usize, name: &mut Vec<u8>, deep: usize, all: &mut Beginnings) {
            let ends = export_at(tree, node);
            if name.len() >= Beginnings::LETTERS || ends || deep > Beginnings::LETTERS {
                all.add(name);
            }
            if name.len() >= Beginnings::LETTERS || deep > Beginnings::LETTERS {
                return;
            }
            for (letters, next) in branches(tree, node) {
                let had = name.len();
                name.extend_from_slice(letters);
                go(tree, next, name, deep + 1, all);
                name.truncate(had);
            }
        }
        if !tree.is_empty() {
            go(tree, 0, &mut Vec::new(), 0, &mut all);
        }
        all
    }
    fn place(name: &[u8]) -> (usize, u64) {
        let h = name.iter().take(Self::LETTERS).fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3));
        let bit = (h ^ h >> 29) as usize % (128 * 64);
        (bit / 64, 1 << (bit % 64))
    }
    fn add(&mut self, name: &[u8]) {
        let (at, bit) = Self::place(name);
        self.0[at] |= bit;
    }
    fn may_have(&self, name: &str) -> bool {
        let (at, bit) = Self::place(name.as_bytes());
        self.0[at] & bit != 0
    }
}
const SYMBOL: usize = 16;
const KIND: u8 = 0x0e;
const IN_SECTION: u8 = 0x0e;
const ABSOLUTE: u8 = 0x02;
const EXTERNAL: u8 = 0x01;

impl Library {
    /// `slice` is its file, and `slide` how far from where it wanted it is.
    pub fn new(path: &Path, macho: &MachOImage, slice: &[u8], image: usize, start: usize, slide: i64) -> Library {
        // A part of the file, as it is in memory.
        let live = |at: u32, size: usize| -> &'static [u8] {
            let (from, to) = (at as u64, at as u64 + size as u64);
            if size == 0 || to > slice.len() as u64 {
                return &[];
            }
            match macho.segments.iter().find(|s| s.fileoff <= from && to <= s.fileoff + s.filesize.min(s.vmsize)) {
                // SAFETY: a part of a segment that was put there, and stays.
                Some(s) => unsafe { std::slice::from_raw_parts((s.vmaddr + (from - s.fileoff)).wrapping_add_signed(slide) as *const u8, size) },
                None => slice[from as usize..to as usize].to_vec().leak(),
            }
        };
        let info = macho.dyld_info.filter(|d| d.export_size > 0).map(|d| (d.export_off, d.export_size));
        let tree = macho.exports_trie.or(info).map_or(&[][..], |(at, size)| live(at, size as usize));
        let (at, n, names, names_size) = macho.symtab.unwrap_or_default();
        let symbols = live(at, n as usize * SYMBOL).as_chunks().0;
        let mut l = Library { path: path.to_path_buf(), arch: macho.arch, image, start, slide, base: macho.preferred_base(), tree, begins: Beginnings::of(tree), named: HashMap::new(), symbols, names: live(names, names_size as usize), places: OnceLock::new() };
        if !l.has_tree() {
            l.named = l.symbols.iter().filter(|s| s[4] & EXTERNAL != 0 && matches!(s[4] & KIND, IN_SECTION | ABSOLUTE)).filter_map(|s| Some((String::from_utf8_lossy(l.name(s)).into_owned(), l.place(s)?))).collect();
        }
        l
    }
    /// Whether there is a name in its tree.
    fn has_tree(&self) -> bool {
        let mut any = false;
        each_export(self.tree, 0, &mut |_, _, _, _| {
            any = true;
            false
        });
        any
    }
    fn name(&self, s: &[u8; SYMBOL]) -> &'static [u8] {
        let from = self.names.get(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize..).unwrap_or_default();
        &from[..from.iter().position(|c| *c == 0).unwrap_or(from.len())]
    }
    fn place(&self, s: &[u8; SYMBOL]) -> Option<usize> {
        let v = u64::from_le_bytes(s[8..].try_into().ok()?);
        let name = self.name(s);
        match s[4] & KIND {
            _ if name.is_empty() => None,
            ABSOLUTE => Some(v as usize),
            _ if v == 0 => None,
            _ => Some(v.wrapping_add_signed(self.slide) as usize),
        }
    }
    /// Where an export is.
    pub fn export(&self, name: &str) -> Option<usize> {
        if let Some((kind, at)) = self.begins.may_have(name).then(|| find_export(self.tree, self.base, name)).flatten() {
            return Some(if kind == ExportKind::Absolute { at } else { at.wrapping_add_signed(self.slide) } as usize);
        }
        self.named.get(name).copied()
    }
    /// Where any symbol of its own is, be it for others or not.
    pub fn symbol(&self, name: &str) -> Option<usize> {
        let s = self.symbols.iter().find(|s| s[4] & KIND == IN_SECTION && self.name(s) == name.as_bytes())?;
        self.place(s)
    }
    /// The export nearest to an address, at it or below; its name stays.
    fn nearest(&self, at: usize) -> Option<(usize, &'static CStr)> {
        static KNOWN: Mutex<Option<HashMap<usize, &'static CStr>>> = Mutex::new(None);
        let keep = |place: usize, name: &[u8]| {
            let mut all = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
            *all.get_or_insert_default().entry(place).or_insert_with(|| {
                let name = name.strip_prefix(b"_").unwrap_or(name);
                Box::leak(CString::new(name).unwrap_or_default().into_boxed_c_str())
            })
        };
        if !self.named.is_empty() {
            let (name, place) = self.named.iter().filter(|n| (self.start..=at).contains(n.1)).max_by_key(|n| n.1)?;
            return Some((*place, keep(*place, name.as_bytes())));
        }
        let from = self.base;
        let places = self.places.get_or_init(|| {
            let mut all = Vec::new();
            each_export(self.tree, from, &mut |_, node, kind, at| {
                if let (true, Ok(d)) = (kind != ExportKind::Absolute, u32::try_from(at.wrapping_sub(from))) {
                    all.push((d, node as u32));
                }
                true
            });
            all.sort_unstable();
            all.shrink_to_fit();
            all
        });
        let start = from.wrapping_add_signed(self.slide) as usize;
        let d = u32::try_from(at.checked_sub(start)?).ok()?;
        let (d, node) = *places[..places.partition_point(|p| p.0 <= d)].last()?;
        let place = start + d as usize;
        if let Some(name) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|all| all.get(&place).copied()) {
            return Some((place, name));
        }
        let mut name = None;
        each_export(self.tree, from, &mut |n, i, _, _| {
            if i == node as usize {
                name = Some(keep(place, n));
            }
            name.is_none()
        });
        Some((place, name?))
    }
}

/// Libraries in the order they were loaded: of two that export the same, the first counts.
#[derive(Clone, Default)]
pub(crate) struct Exports(Vec<Arc<Library>>);
impl Exports {
    pub const fn new() -> Exports {
        Exports(Vec::new())
    }
    pub fn add(&mut self, l: Library) {
        self.0.push(Arc::new(l));
    }
    pub fn share(&mut self, l: Arc<Library>) {
        self.0.push(l);
    }
    pub fn add_all(&mut self, more: &Exports) {
        self.0.extend(more.0.iter().cloned());
    }
    pub fn all(&self) -> &[Arc<Library>] {
        &self.0
    }
    pub fn find(&self, name: &str) -> Option<(&Library, usize)> {
        self.0.iter().find_map(|l| Some((&**l, l.export(name)?)))
    }
    pub fn at(&self, path: &Path) -> Option<&Arc<Library>> {
        self.0.iter().find(|l| l.path == path)
    }
    /// The export nearest to an address in the library that starts at `start`.
    pub fn nearest(&self, start: usize, at: usize) -> Option<(usize, &'static CStr)> {
        let l = self.0.iter().find(|l| l.start == start)?.clone();
        l.nearest(at)
    }
}

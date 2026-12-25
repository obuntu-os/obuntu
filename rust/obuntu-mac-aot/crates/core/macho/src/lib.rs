//! Zero-copy Mach-O / Fat binary parser, dyld fixup & export analyzer,
//! XML + binary `bplist00` plist parser, `.nib`/`.storyboardc`/`Assets.car` pre-indexer,
//! and zero-copy `mmap`able `OmaBundleCache` (`OMACACHE` v1).

pub mod assets;
pub mod cache;
pub mod dsc;
pub mod exports;
pub mod fat;
pub mod fixups;
pub mod parser;
pub mod plist;

pub use assets::{AssetCatalogSummary, BundleInspection, NibSummary};
pub use cache::{BundleCacheReader, BundleCacheWriter};
pub use exports::{ExportEntry, ExportKind};
pub use fat::{ArchPreference, FatSlice};
pub use fixups::{BindEntry, BindKind, FixupAnalysis, RebaseEntry, StubMapping};
pub use parser::{
    Arch, DylibDep, EncryptionInfo, MachOImage, ObjcMetadataSections, Section, Segment, SymtabEntry,
};
pub use plist::PlistValue;

use std::fmt;

#[derive(Debug, Clone)]
pub enum MachoError {
    TooShort { need: usize, have: usize },
    InvalidMagic(u32),
    UnsupportedArch(u32),
    FairPlayEncrypted { cryptid: u32, cryptoff: u32, cryptsize: u32 },
    CorruptLoadCommand(String),
    CorruptFixups(String),
    CorruptPlist(String),
    CorruptCache(String),
    Io(String),
}

impl fmt::Display for MachoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { need, have } => write!(f, "truncated input: need {need} bytes, have {have}"),
            Self::InvalidMagic(m) => write!(f, "invalid Mach-O magic: {m:#010x}"),
            Self::UnsupportedArch(c) => write!(f, "unsupported CPU type: {c:#010x}"),
            Self::FairPlayEncrypted { cryptid, cryptoff, cryptsize } => write!(
                f,
                "Apple FairPlay hardware-bound DRM detected (LC_ENCRYPTION_INFO cryptid={cryptid}, range={cryptoff:#x}..{:#x}): \
                 Mac App Store FairPlay binaries cannot be decrypted on Linux; install the direct vendor .dmg/.pkg or Homebrew Cask release instead",
                cryptoff.saturating_add(*cryptsize)
            ),
            Self::CorruptLoadCommand(s) => write!(f, "corrupt load command: {s}"),
            Self::CorruptFixups(s) => write!(f, "corrupt dyld fixups: {s}"),
            Self::CorruptPlist(s) => write!(f, "corrupt plist: {s}"),
            Self::CorruptCache(s) => write!(f, "corrupt bundle cache: {s}"),
            Self::Io(s) => write!(f, "I/O error: {s}"),
        }
    }
}

impl std::error::Error for MachoError {}

impl From<std::io::Error> for MachoError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, MachoError>;

#[inline]
pub(crate) fn read_u16_le(data: &[u8], off: usize) -> Result<u16> {
    let slice = data.get(off..off + 2).ok_or(MachoError::TooShort {
        need: off + 2,
        have: data.len(),
    })?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
pub(crate) fn read_u32_le(data: &[u8], off: usize) -> Result<u32> {
    let slice = data.get(off..off + 4).ok_or(MachoError::TooShort {
        need: off + 4,
        have: data.len(),
    })?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
pub(crate) fn read_u64_le(data: &[u8], off: usize) -> Result<u64> {
    let slice = data.get(off..off + 8).ok_or(MachoError::TooShort {
        need: off + 8,
        have: data.len(),
    })?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[inline]
pub(crate) fn read_u32_be(data: &[u8], off: usize) -> Result<u32> {
    let slice = data.get(off..off + 4).ok_or(MachoError::TooShort {
        need: off + 4,
        have: data.len(),
    })?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
pub(crate) fn read_u64_be(data: &[u8], off: usize) -> Result<u64> {
    let slice = data.get(off..off + 8).ok_or(MachoError::TooShort {
        need: off + 8,
        have: data.len(),
    })?;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

pub(crate) fn read_cstr(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

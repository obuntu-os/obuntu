//! Zero-copy `mmap`able bundle & asset index cache (`OMACACHE` v1).
//!
//! Layout:
//! - 32-byte header: magic (`OMACACHE`), version (1), bucket_count (power of 2),
//!   entry_count, table_offset, strings_offset, total_size.
//! - Open-addressed hash table of `bucket_count` slots (`[hash: u64, key_off: u32, key_len: u32, val_off: u32, val_len: u32]`, 24 bytes each).
//! - Contiguous UTF-8 string pool.
//!
//! Lookups execute in O(1) directly over a read-only `mmap`'d slice with zero heap allocations.

use crate::assets::BundleInspection;
use crate::{read_u32_le, read_u64_le, MachoError, Result};

const CACHE_MAGIC: &[u8; 8] = b"OMACACHE";
const CACHE_VERSION: u32 = 1;
const HEADER_SIZE: usize = 32;
const BUCKET_SIZE: usize = 24;

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    if h == 0 { 1 } else { h } // 0 is reserved for empty bucket
}

pub struct BundleCacheWriter {
    entries: Vec<(String, String)>,
}

impl BundleCacheWriter {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.entries.push((key.into(), value.into()));
    }

    /// Populate a cache writer directly from an install-time `BundleInspection`.
    pub fn from_inspection(insp: &BundleInspection) -> Self {
        let mut w = Self::new();
        w.insert("bundle.id", &insp.bundle_id);
        w.insert("bundle.name", &insp.bundle_name);
        w.insert("bundle.executable", &insp.executable_name);
        w.insert("bundle.version", &insp.short_version);
        w.insert("bundle.min_macos", &insp.min_macos);
        w.insert("bundle.framework_count", insp.frameworks_and_dylibs.len().to_string());
        w.insert("bundle.nib_count", insp.nibs.len().to_string());
        w.insert("bundle.car_count", insp.asset_catalogs.len().to_string());
        for (k, v) in &insp.plist_strings {
            w.insert(format!("plist.{k}"), v);
        }
        for (i, fw) in insp.frameworks_and_dylibs.iter().enumerate() {
            w.insert(format!("framework.{i}"), &fw.relative_path);
        }
        for (i, nib) in insp.nibs.iter().enumerate() {
            w.insert(
                format!("nib.{i}"),
                format!("{}:{}:{}", nib.relative_path, nib.format, nib.object_count),
            );
        }
        for (i, car) in insp.asset_catalogs.iter().enumerate() {
            w.insert(
                format!("car.{i}"),
                format!("{}:v{}:vars={}", car.relative_path, car.version, car.var_count),
            );
        }
        w
    }

    /// Serialize into a flat, page-friendly zero-copy `OMACACHE` v1 image.
    pub fn finish(&self) -> Vec<u8> {
        let bucket_count = (self.entries.len().saturating_mul(2).max(16)).next_power_of_two();
        let table_offset = HEADER_SIZE;
        let strings_offset = table_offset + bucket_count * BUCKET_SIZE;

        let mut string_pool = Vec::with_capacity(self.entries.len() * 32);
        let mut buckets = vec![(0u64, 0u32, 0u32, 0u32, 0u32); bucket_count];
        let mask = bucket_count - 1;

        for (k, v) in &self.entries {
            let kb = k.as_bytes();
            let vb = v.as_bytes();
            let h = fnv1a_64(kb);
            let k_off = string_pool.len() as u32;
            string_pool.extend_from_slice(kb);
            let v_off = string_pool.len() as u32;
            string_pool.extend_from_slice(vb);

            let mut slot = (h as usize) & mask;
            loop {
                if buckets[slot].0 == 0 {
                    buckets[slot] = (h, k_off, kb.len() as u32, v_off, vb.len() as u32);
                    break;
                }
                slot = (slot + 1) & mask;
            }
        }

        let total_size = strings_offset + string_pool.len();
        let mut out = Vec::with_capacity(total_size);
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        out.extend_from_slice(&(bucket_count as u32).to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        out.extend_from_slice(&(table_offset as u32).to_le_bytes());
        out.extend_from_slice(&(strings_offset as u32).to_le_bytes());
        out.extend_from_slice(&(total_size as u32).to_le_bytes());
        debug_assert_eq!(out.len(), HEADER_SIZE);

        for (h, ko, kl, vo, vl) in buckets {
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&ko.to_le_bytes());
            out.extend_from_slice(&kl.to_le_bytes());
            out.extend_from_slice(&vo.to_le_bytes());
            out.extend_from_slice(&vl.to_le_bytes());
        }
        out.extend_from_slice(&string_pool);
        out
    }
}

impl Default for BundleCacheWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// Zero-copy reader directly over an `mmap`'d or buffered `OMACACHE` v1 byte slice.
pub struct BundleCacheReader<'a> {
    data: &'a [u8],
    bucket_count: usize,
    entry_count: usize,
    table_offset: usize,
    strings_offset: usize,
}

impl<'a> BundleCacheReader<'a> {
    pub fn from_bytes(data: &'a [u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(MachoError::CorruptCache("cache header too short".into()));
        }
        if &data[..8] != CACHE_MAGIC {
            return Err(MachoError::CorruptCache("invalid OMACACHE magic".into()));
        }
        let version = read_u32_le(data, 8)?;
        if version != CACHE_VERSION {
            return Err(MachoError::CorruptCache(format!("unsupported cache version {version}")));
        }
        let bucket_count = read_u32_le(data, 12)? as usize;
        let entry_count = read_u32_le(data, 16)? as usize;
        let table_offset = read_u32_le(data, 20)? as usize;
        let strings_offset = read_u32_le(data, 24)? as usize;
        if !bucket_count.is_power_of_two() || strings_offset > data.len() {
            return Err(MachoError::CorruptCache("corrupt cache table geometry".into()));
        }
        Ok(Self {
            data,
            bucket_count,
            entry_count,
            table_offset,
            strings_offset,
        })
    }

    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    /// O(1) zero-allocation lookup.
    pub fn get(&self, key: &str) -> Option<&'a str> {
        let kb = key.as_bytes();
        let h = fnv1a_64(kb);
        let mask = self.bucket_count - 1;
        let mut slot = (h as usize) & mask;
        for _ in 0..self.bucket_count {
            let off = self.table_offset + slot * BUCKET_SIZE;
            let bh = read_u64_le(self.data, off).ok()?;
            if bh == 0 {
                return None;
            }
            if bh == h {
                let ko = read_u32_le(self.data, off + 8).ok()? as usize;
                let kl = read_u32_le(self.data, off + 12).ok()? as usize;
                let k_start = self.strings_offset + ko;
                let k_slice = self.data.get(k_start..k_start + kl)?;
                if k_slice == kb {
                    let vo = read_u32_le(self.data, off + 16).ok()? as usize;
                    let vl = read_u32_le(self.data, off + 20).ok()? as usize;
                    let v_start = self.strings_offset + vo;
                    let v_slice = self.data.get(v_start..v_start + vl)?;
                    return std::str::from_utf8(v_slice).ok();
                }
            }
            slot = (slot + 1) & mask;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plist::parse_plist;

    #[test]
    fn zero_copy_cache_roundtrip() {
        let mut w = BundleCacheWriter::new();
        w.insert("bundle.id", "com.obuntu.test");
        w.insert("bundle.executable", "TestApp");
        w.insert("plist.CFBundleVersion", "42");
        let bytes = w.finish();

        let r = BundleCacheReader::from_bytes(&bytes).expect("valid cache");
        assert_eq!(r.entry_count(), 3);
        assert_eq!(r.get("bundle.id"), Some("com.obuntu.test"));
        assert_eq!(r.get("bundle.executable"), Some("TestApp"));
        assert_eq!(r.get("plist.CFBundleVersion"), Some("42"));
        assert_eq!(r.get("missing"), None);
    }

    #[test]
    fn xml_plist_parses_real_structure() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
            <key>CFBundleIdentifier</key>
            <string>com.apple.Test &amp; Demo</string>
            <key>LSRequiresIPhoneOS</key>
            <false/>
            <key>CFBundleVersion</key>
            <integer>100</integer>
        </dict>
        </plist>"#;
        let p = parse_plist(xml.as_bytes()).expect("valid xml plist");
        assert_eq!(p.get_str("CFBundleIdentifier"), Some("com.apple.Test & Demo"));
    }
}

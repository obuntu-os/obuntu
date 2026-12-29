//! Apple's transparent file compression ("decmpfs"): the file's own data is empty, and its real
//! content sits compressed in the `com.apple.decmpfs` attribute or in the resource fork.

use crate::compress::decompress_zlib;
use crate::lzfse;

/// Every compressed block holds this many bytes of the file, except the last.
const BLOCK: usize = 0x1_0000;

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    Raw,
    Zlib,
    Lzvn,
    Lzfse,
}

fn le32(d: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?) as usize)
}

fn be32(d: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?) as usize)
}

/// Expand one block. A block that did not shrink is stored as it is, behind a marker byte.
fn block(codec: Codec, data: &[u8], size: usize) -> Option<Vec<u8>> {
    let first = *data.first()?;
    let out = match codec {
        Codec::Raw => data.to_vec(),
        Codec::Zlib if first & 0x0f == 0x0f => data[1..].to_vec(),
        Codec::Zlib => decompress_zlib(data).ok()?,
        Codec::Lzvn if first == 0x06 => data[1..].to_vec(),
        Codec::Lzvn => lzfse::decompress_lzvn(data, size)?,
        Codec::Lzfse if first == 0xff => data[1..].to_vec(),
        Codec::Lzfse => lzfse::decompress(data)?,
    };
    (out.len() == size).then_some(out)
}

/// The content of a compressed file, from its `com.apple.decmpfs` attribute. `resource_fork` is
/// only read when the content is there.
pub fn expand(attribute: &[u8], resource_fork: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    let damaged = || "damaged compressed file".to_string();
    if attribute.get(..4) != Some(b"fpmc") {
        return Err(damaged());
    }
    let kind = le32(attribute, 4).ok_or_else(damaged)?;
    let size = attribute.get(8..16).map(|b| u64::from_le_bytes(b.try_into().unwrap())).ok_or_else(damaged)?;
    let size = usize::try_from(size).map_err(|_| damaged())?;
    let inline = &attribute[16..];
    let (codec, in_fork) = match kind {
        1 | 9 => (Codec::Raw, false),
        3 => (Codec::Zlib, false),
        4 => (Codec::Zlib, true),
        7 => (Codec::Lzvn, false),
        8 => (Codec::Lzvn, true),
        10 => (Codec::Raw, true),
        11 => (Codec::Lzfse, false),
        12 => (Codec::Lzfse, true),
        other => return Err(format!("unknown file compression {other}")),
    };
    if size == 0 {
        return Ok(Vec::new());
    }
    if !in_fork {
        // Type 9 keeps a marker byte in front of its data.
        let data = if kind == 9 { inline.get(1..).unwrap_or(&[]) } else { inline };
        return block(codec, data, size).ok_or_else(damaged);
    }
    let fork = resource_fork()?;
    from_fork(codec, &fork, size).ok_or_else(damaged)
}

fn from_fork(codec: Codec, fork: &[u8], size: usize) -> Option<Vec<u8>> {
    let count = size.div_ceil(BLOCK);
    let mut out = Vec::with_capacity(size);
    // zlib keeps a real resource fork around its blocks: a header, then the length of the data,
    // then a table of (offset, length). The others start straight away with a table of offsets.
    let table = if codec == Codec::Zlib {
        fork.get(be32(fork, 0)?.checked_add(4)?..)?
    } else {
        fork
    };
    if codec == Codec::Zlib && le32(table, 0)? < count {
        return None;
    }
    for i in 0..count {
        let (start, end) = if codec == Codec::Zlib {
            let start = le32(table, 4 + i * 8)?;
            (start, start.checked_add(le32(table, 8 + i * 8)?)?)
        } else {
            (le32(table, i * 4)?, le32(table, i * 4 + 4)?)
        };
        let want = BLOCK.min(size - out.len());
        out.extend_from_slice(&block(codec, table.get(start..end)?, want)?);
    }
    (out.len() == size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compress::compress_zlib;

    fn attribute(kind: u32, size: usize, data: &[u8]) -> Vec<u8> {
        [&b"fpmc"[..], &kind.to_le_bytes(), &(size as u64).to_le_bytes(), data].concat()
    }

    fn no_fork() -> Result<Vec<u8>, String> {
        Err("the fork must not be read".into())
    }

    #[test]
    fn content_kept_in_the_attribute() {
        let text = b"hello hello hello hello".to_vec();
        let packed = compress_zlib(&text).unwrap();
        assert_eq!(expand(&attribute(3, text.len(), &packed), no_fork).unwrap(), text);
        assert_eq!(expand(&attribute(3, 2, &[0xff, b'o', b'k']), no_fork).unwrap(), b"ok");
        assert_eq!(expand(&attribute(9, 2, &[0xcc, b'o', b'k']), no_fork).unwrap(), b"ok");
        assert_eq!(expand(&attribute(7, 2, &[0x06, b'o', b'k']), no_fork).unwrap(), b"ok");
        assert!(expand(&attribute(3, text.len() + 1, &packed), no_fork).is_err());
        assert!(expand(&attribute(99, 1, b"x"), no_fork).is_err());
        assert!(expand(b"nothing here at all", no_fork).is_err());
    }

    #[test]
    fn content_kept_in_the_resource_fork() {
        let text: Vec<u8> = (0..BLOCK + 500).map(|i| (i / 7) as u8).collect();
        let blocks = [compress_zlib(&text[..BLOCK]).unwrap(), compress_zlib(&text[BLOCK..]).unwrap()];
        let mut fork = vec![0u8; 256];
        fork[..4].copy_from_slice(&256u32.to_be_bytes());
        fork.extend_from_slice(&0u32.to_be_bytes());
        fork.extend_from_slice(&2u32.to_le_bytes());
        let mut at = 4 + 16;
        for b in &blocks {
            fork.extend_from_slice(&(at as u32).to_le_bytes());
            fork.extend_from_slice(&(b.len() as u32).to_le_bytes());
            at += b.len();
        }
        blocks.iter().for_each(|b| fork.extend_from_slice(b));
        assert_eq!(expand(&attribute(4, text.len(), &[]), || Ok(fork.clone())).unwrap(), text);

        // The other codecs: a plain table of offsets. Stored blocks keep their marker.
        let mut fork = Vec::new();
        for at in [12, 12 + BLOCK + 1, 12 + BLOCK + 1 + 501] {
            fork.extend_from_slice(&(at as u32).to_le_bytes());
        }
        for b in [&text[..BLOCK], &text[BLOCK..]] {
            fork.push(0x06);
            fork.extend_from_slice(b);
        }
        assert_eq!(expand(&attribute(8, text.len(), &[]), || Ok(fork.clone())).unwrap(), text);
        assert!(expand(&attribute(8, text.len(), &[]), || Ok(fork[..100].to_vec())).is_err());
    }
}

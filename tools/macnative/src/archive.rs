//! macOS installer formats: .pkg (xar + pbzx + cpio) and .dmg (UDIF + HFS+).

use crate::{bzip2, inflate, xz};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

fn be16(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([d[o], d[o + 1]])
}
fn be32(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(d[o..o + 4].try_into().unwrap())
}
fn be64(d: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(d[o..o + 8].try_into().unwrap())
}

/// Join an archive path under `out`, refusing anything that climbs out of it.
pub fn safe_join(out: &Path, name: &str) -> Result<PathBuf, String> {
    let mut p = out.to_path_buf();
    for c in Path::new(name).components() {
        match c {
            Component::Normal(s) => p.push(s),
            Component::CurDir | Component::RootDir => {}
            _ => return Err(format!("unsafe path in archive: {name}")),
        }
    }
    Ok(p)
}

pub fn write_entry(out: &Path, name: &str, mode: u32, body: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let p = safe_join(out, name)?;
    let e = |x: std::io::Error| format!("{}: {x}", p.display());
    match mode & 0o170000 {
        0o040000 => fs::create_dir_all(&p).map_err(e)?,
        0o120000 => {
            if let Some(d) = p.parent() {
                fs::create_dir_all(d).map_err(e)?;
            }
            if fs::symlink_metadata(&p).is_err() {
                symlink(String::from_utf8_lossy(body).as_ref(), &p).map_err(e)?;
            }
        }
        _ => {
            if let Some(d) = p.parent() {
                fs::create_dir_all(d).map_err(e)?;
            }
            fs::write(&p, body).map_err(e)?;
            fs::set_permissions(&p, fs::Permissions::from_mode((mode & 0o755) | 0o600)).map_err(e)?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ xar

/// Tiny XML reader for the xar table of contents: enough for <file> trees.
#[derive(Default, Debug)]
pub struct XFile {
    pub name: String,
    pub kind: String,
    pub offset: u64,
    pub length: u64,
    pub encoding: String,
    pub children: Vec<XFile>,
}

fn parse_toc(xml: &str) -> Vec<XFile> {
    let mut stack: Vec<XFile> = vec![XFile::default()];
    let mut path: Vec<String> = Vec::new();
    let mut i = 0;
    let b = xml.as_bytes();
    let mut text = String::new();
    while i < b.len() {
        if b[i] != b'<' {
            text.push(b[i] as char);
            i += 1;
            continue;
        }
        let end = match xml[i..].find('>') {
            Some(e) => i + e,
            None => break,
        };
        let tag = &xml[i + 1..end];
        i = end + 1;
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let self_close = tag.ends_with('/');
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim();
            let parent = path.get(path.len().wrapping_sub(2)).cloned().unwrap_or_default();
            let t = text.trim().to_string();
            let cur = stack.last_mut().unwrap();
            match (name, parent.as_str()) {
                ("name", "file") => cur.name = t,
                ("type", "file") => cur.kind = t,
                ("offset", "data") => cur.offset = t.parse().unwrap_or(0),
                ("length", "data") => cur.length = t.parse().unwrap_or(0),
                _ => {}
            }
            if name == "file" {
                let f = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(f);
            }
            path.pop();
            text.clear();
            continue;
        }
        let tname: String = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("").to_string();
        if tname == "encoding" && path.last().map(|s| s == "data").unwrap_or(false) {
            if let Some(s) = tag.find("style=\"") {
                let r = &tag[s + 7..];
                stack.last_mut().unwrap().encoding = r[..r.find('"').unwrap_or(0)].to_string();
            }
        }
        if !self_close {
            if tname == "file" {
                stack.push(XFile::default());
            }
            path.push(tname);
        }
        text.clear();
    }
    stack.pop().map(|r| r.children).unwrap_or_default()
}

pub fn xar_extract(path: &Path, out: &Path) -> Result<(), String> {
    let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = [0u8; 28];
    f.read_exact(&mut h).map_err(|e| e.to_string())?;
    if &h[..4] != b"xar!" {
        return Err("not a xar archive".into());
    }
    let hsize = be16(&h, 4) as u64;
    let toc_c = be64(&h, 8) as usize;
    f.seek(SeekFrom::Start(hsize)).map_err(|e| e.to_string())?;
    let mut tc = vec![0u8; toc_c];
    f.read_exact(&mut tc).map_err(|e| e.to_string())?;
    let toc = String::from_utf8_lossy(&inflate::zlib(&tc)?).to_string();
    let heap = hsize + toc_c as u64;
    let files = parse_toc(&toc);
    fn walk(f: &mut fs::File, heap: u64, list: &[XFile], dir: &Path) -> Result<(), String> {
        for x in list {
            if x.name.is_empty() || x.name.contains('/') || x.name == ".." {
                continue;
            }
            let dest = dir.join(&x.name);
            if x.kind == "directory" {
                fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                walk(f, heap, &x.children, &dest)?;
                continue;
            }
            f.seek(SeekFrom::Start(heap + x.offset)).map_err(|e| e.to_string())?;
            let mut raw = vec![0u8; x.length as usize];
            f.read_exact(&mut raw).map_err(|e| e.to_string())?;
            let body = if x.encoding.contains("gzip") {
                inflate::zlib(&raw)?
            } else if x.encoding.contains("bzip2") {
                bzip2::decompress(&raw)?
            } else {
                raw
            };
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            fs::write(&dest, body).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    walk(&mut f, heap, &files, out)
}

/// Apple's pbzx: a sequence of xz (or stored) chunks.
pub fn pbzx(d: &[u8]) -> Result<Vec<u8>, String> {
    if d.len() < 12 || &d[..4] != b"pbzx" {
        return Ok(d.to_vec());
    }
    let mut p = 12;
    let mut out = Vec::new();
    while p + 16 <= d.len() {
        let size = be64(d, p + 8) as usize;
        p += 16;
        let c = d.get(p..p + size).ok_or("pbzx: short chunk")?;
        if c.starts_with(b"\xfd7zXZ\x00") {
            out.extend(xz::xz(c)?);
        } else {
            out.extend_from_slice(c);
        }
        p += size;
    }
    Ok(out)
}

pub fn cpio_extract(d: &[u8], out: &Path) -> Result<usize, String> {
    let mut p = 0;
    let mut n = 0;
    let oct = |s: &[u8]| u32::from_str_radix(std::str::from_utf8(s).unwrap_or("0"), 8).unwrap_or(0);
    let hex = |s: &[u8]| u32::from_str_radix(std::str::from_utf8(s).unwrap_or("0"), 16).unwrap_or(0);
    while p + 6 <= d.len() {
        let (name, mode, body);
        if &d[p..p + 6] == b"070707" {
            let h = &d[p..p + 76];
            mode = oct(&h[18..24]);
            let nlen = oct(&h[59..65]) as usize;
            let fsize = oct(&h[65..76]) as usize;
            p += 76;
            name = String::from_utf8_lossy(&d[p..p + nlen - 1]).to_string();
            p += nlen;
            body = &d[p..p + fsize];
            p += fsize;
        } else if &d[p..p + 6] == b"070701" || &d[p..p + 6] == b"070702" {
            let h = &d[p..p + 110];
            mode = hex(&h[14..22]);
            let fsize = hex(&h[54..62]) as usize;
            let nlen = hex(&h[94..102]) as usize;
            p += 110;
            name = String::from_utf8_lossy(&d[p..p + nlen - 1]).to_string();
            p = (p + nlen + 3) & !3;
            body = &d[p..p + fsize];
            p = (p + fsize + 3) & !3;
        } else {
            return Err(format!("cpio: bad header at {p}"));
        }
        if name == "TRAILER!!!" {
            break;
        }
        write_entry(out, &name, mode, body)?;
        n += 1;
    }
    Ok(n)
}

pub fn pkg_extract(path: &Path, out: &Path) -> Result<usize, String> {
    let meta = out.join("_xar");
    xar_extract(path, &meta)?;
    let mut total = 0;
    let mut stack = vec![meta.clone()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let e = e.map_err(|e| e.to_string())?;
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().map(|n| n == "Payload").unwrap_or(false) {
                let comp = dir.strip_prefix(&meta).unwrap();
                let mut data = fs::read(&p).map_err(|e| e.to_string())?;
                if data.starts_with(&[0x1f, 0x8b]) {
                    data = inflate::gzip(&data)?;
                }
                let data = pbzx(&data)?;
                total += cpio_extract(&data, &out.join(comp))?;
            }
        }
    }
    Ok(total)
}

// ------------------------------------------------------------------ dmg

pub fn dmg_to_raw(path: &Path, raw: &Path) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::End(-512)).map_err(|e| e.to_string())?;
    let mut k = [0u8; 512];
    f.read_exact(&mut k).map_err(|e| e.to_string())?;
    if &k[..4] != b"koly" {
        return Err("not a UDIF .dmg".into());
    }
    let data_off = be64(&k, 24);
    let (xo, xl) = (be64(&k, 216), be64(&k, 224) as usize);
    f.seek(SeekFrom::Start(xo)).map_err(|e| e.to_string())?;
    let mut xml = vec![0u8; xl];
    f.read_exact(&mut xml).map_err(|e| e.to_string())?;
    let xml = String::from_utf8_lossy(&xml).to_string();
    // every blkx entry's <data> is base64 of a "mish" block table
    let mut parts = Vec::new();
    let mut rest = xml.as_str();
    while let Some(s) = rest.find("<data>") {
        let e = rest[s..].find("</data>").ok_or("dmg: bad plist")? + s;
        let b = base64(&rest[s + 6..e]);
        if b.starts_with(b"mish") {
            parts.push((be64(&b, 8), b));
        }
        rest = &rest[e..];
    }
    let mut o = fs::File::create(raw).map_err(|e| e.to_string())?;
    for (sector, b) in &parts {
        let n = be32(b, 200) as usize;
        for i in 0..n {
            let e = &b[204 + 40 * i..244 + 40 * i];
            let (typ, s_off, s_cnt, c_off, c_len) = (be32(e, 0), be64(e, 8), be64(e, 16), be64(e, 24), be64(e, 32));
            if typ == 0xffff_ffff {
                break;
            }
            if typ == 0x7fff_fffe || typ == 0 || typ == 2 {
                continue; // comment / zero fill (sparse in output)
            }
            o.seek(SeekFrom::Start((sector + s_off) * 512)).map_err(|e| e.to_string())?;
            f.seek(SeekFrom::Start(data_off + c_off)).map_err(|e| e.to_string())?;
            let mut c = vec![0u8; c_len as usize];
            f.read_exact(&mut c).map_err(|e| e.to_string())?;
            let body = match typ {
                1 => c,
                0x8000_0005 => inflate::zlib(&c)?,
                0x8000_0006 => bzip2::decompress(&c)?,
                0x8000_0008 => xz::xz(&c)?,
                0x8000_0007 => return Err("dmg: LZFSE chunks not supported yet".into()),
                t => return Err(format!("dmg: chunk type {t:#x}")),
            };
            if body.len() as u64 != s_cnt * 512 && typ != 1 {
                return Err(format!("dmg: chunk size mismatch ({} vs {})", body.len(), s_cnt * 512));
            }
            o.write_all(&body).map_err(|e| e.to_string())?;
        }
    }
    Ok(parts)
}

fn base64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut n) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
        }
    }
    out
}

// ------------------------------------------------------------------ HFS+

struct Hfs {
    f: fs::File,
    base: u64,
    bs: u64,
}

type Fork = (u64, Vec<(u64, u64)>);

impl Hfs {
    fn fork(fd: &[u8]) -> Fork {
        let size = be64(fd, 0);
        let ext = (0..8).map(|i| (be32(fd, 16 + 8 * i) as u64, be32(fd, 20 + 8 * i) as u64)).filter(|e| e.1 > 0).collect();
        (size, ext)
    }
    fn read(&mut self, fk: &Fork) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(fk.0 as usize);
        for &(start, count) in &fk.1 {
            self.f.seek(SeekFrom::Start(self.base + start * self.bs)).map_err(|e| e.to_string())?;
            let mut b = vec![0u8; (count * self.bs) as usize];
            self.f.read_exact(&mut b).map_err(|e| e.to_string())?;
            out.extend(b);
        }
        if (out.len() as u64) < fk.0 {
            return Err("hfs: fork needs overflow extents (not supported yet)".into());
        }
        out.truncate(fk.0 as usize);
        Ok(out)
    }
}

fn decmpfs(rsrc: &[u8]) -> Result<Vec<u8>, String> {
    let data_off = be32(rsrc, 0) as usize;
    let blk = &rsrc[data_off + 4..];
    let le = |o: usize| u32::from_le_bytes(blk[o..o + 4].try_into().unwrap()) as usize;
    let n = le(0);
    let mut out = Vec::new();
    for i in 0..n {
        let (off, len) = (le(4 + 8 * i), le(8 + 8 * i));
        let c = &blk[off..off + len];
        if c.first() == Some(&0xff) {
            out.extend_from_slice(&c[1..]);
        } else {
            out.extend(inflate::zlib(c)?);
        }
    }
    Ok(out)
}

pub fn hfs_extract(raw: &Path, base: u64, out: &Path) -> Result<(usize, usize), String> {
    let mut h = Hfs { f: fs::File::open(raw).map_err(|e| e.to_string())?, base, bs: 0 };
    h.f.seek(SeekFrom::Start(base + 1024)).map_err(|e| e.to_string())?;
    let mut vh = [0u8; 512];
    h.f.read_exact(&mut vh).map_err(|e| e.to_string())?;
    h.bs = be32(&vh, 40) as u64;
    let cat = h.read(&Hfs::fork(&vh[272..352]))?;
    let ns = be16(&cat, 14 + 18) as usize;
    let mut node = be32(&cat, 14 + 10) as usize;
    let mut dirs = std::collections::HashMap::new();
    let mut files = Vec::new();
    while node != 0 {
        let nd = &cat[node * ns..(node + 1) * ns];
        let flink = be32(nd, 0) as usize;
        let nrec = be16(nd, 10) as usize;
        for i in 0..nrec {
            let o = be16(nd, ns - 2 * (i + 1)) as usize;
            let klen = be16(nd, o) as usize;
            let parent = be32(nd, o + 2);
            let nlen = be16(nd, o + 6) as usize;
            let name: Vec<u16> = (0..nlen).map(|k| be16(nd, o + 8 + 2 * k)).collect();
            let name = String::from_utf16_lossy(&name);
            let r = &nd[o + 2 + klen..];
            match i16::from_be_bytes([r[0], r[1]]) {
                1 => {
                    dirs.insert(be32(r, 8), (parent, name));
                }
                2 => files.push((parent, name, be16(r, 42) as u32, r[48..52].to_vec(), r[88..168].to_vec(), r[168..248].to_vec())),
                _ => {}
            }
        }
        node = flink;
    }
    let path_of = |mut c: u32| {
        let mut parts = Vec::new();
        while let Some((p, n)) = dirs.get(&c) {
            if c <= 2 {
                break;
            }
            parts.push(n.clone());
            c = *p;
        }
        parts.reverse();
        parts.join("/")
    };
    let (mut ok, mut skipped) = (0, 0);
    for (parent, name, mode, ftype, dfork, rfork) in files {
        let rel = format!("{}/{}", path_of(parent), name);
        if rel.contains('\0') || rel.contains("HFS+ Private") {
            continue;
        }
        let res = (|| -> Result<Vec<u8>, String> {
            let body = h.read(&Hfs::fork(&dfork))?;
            if body.is_empty() && be64(&rfork, 0) > 0 {
                return decmpfs(&h.read(&Hfs::fork(&rfork))?);
            }
            Ok(body)
        })();
        match res {
            Ok(body) => {
                let kind = if ftype == b"slnk" { 0o120000 } else if mode & 0o170000 != 0 { mode & 0o170000 } else { 0o100000 };
                let perm = if mode & 0o777 != 0 { mode & 0o777 } else { 0o644 };
                write_entry(out, &rel, kind | perm, &body)?;
                ok += 1;
            }
            Err(_) => skipped += 1,
        }
    }
    Ok((ok, skipped))
}

pub fn dmg_extract(path: &Path, out: &Path) -> Result<String, String> {
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let raw = out.join("_disk.raw");
    let parts = dmg_to_raw(path, &raw)?;
    let mut f = fs::File::open(&raw).map_err(|e| e.to_string())?;
    for (sector, _) in &parts {
        let mut sig = [0u8; 36];
        f.seek(SeekFrom::Start(sector * 512 + 1024)).map_err(|e| e.to_string())?;
        if f.read_exact(&mut sig[..2]).is_ok() && (&sig[..2] == b"H+" || &sig[..2] == b"HX") {
            let (ok, skipped) = hfs_extract(&raw, sector * 512, out)?;
            fs::remove_file(&raw).ok();
            return Ok(format!("HFS+ volume: {ok} files, {skipped} skipped"));
        }
        f.seek(SeekFrom::Start(sector * 512)).map_err(|e| e.to_string())?;
        if f.read_exact(&mut sig).is_ok() && &sig[32..36] == b"NXSB" {
            return Err("APFS volume: reader not written yet".into());
        }
    }
    Err("no HFS+ or APFS volume found".into())
}

// ------------------------------------------------------------------ .zip

fn le16(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
fn le32z(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn le64z(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}

/// .zip as Mac apps ship them (ditto/Finder archives): stored and deflated entries,
/// zip64, Unix modes and symlinks from the external attributes. `__MACOSX/` resource
/// fork entries are skipped.
pub fn zip_extract(path: &Path, out: &Path) -> Result<usize, String> {
    let d = fs::read(path).map_err(|e| e.to_string())?;
    // end of central directory (search the last 64 KiB + 22 bytes)
    let lo = d.len().saturating_sub(65_557);
    let eocd = (lo..d.len().saturating_sub(21)).rev().find(|&i| &d[i..i + 4] == b"PK\x05\x06").ok_or("zip: no end of central directory")?;
    let mut count = le16(&d, eocd + 10) as u64;
    let mut cd_off = le32z(&d, eocd + 16) as u64;
    if count == 0xffff || cd_off == 0xffff_ffff {
        // zip64 locator sits just before the EOCD
        let loc = eocd.checked_sub(20).ok_or("zip: bad zip64 locator")?;
        if &d[loc..loc + 4] != b"PK\x06\x07" {
            return Err("zip: missing zip64 locator".into());
        }
        let z = le64z(&d, loc + 8) as usize;
        if &d[z..z + 4] != b"PK\x06\x06" {
            return Err("zip: bad zip64 end record".into());
        }
        count = le64z(&d, z + 32);
        cd_off = le64z(&d, z + 48);
    }
    let mut p = cd_off as usize;
    let mut n = 0;
    for _ in 0..count {
        if &d[p..p + 4] != b"PK\x01\x02" {
            return Err(format!("zip: bad central header at {p}"));
        }
        let method = le16(&d, p + 10);
        let mut csize = le32z(&d, p + 20) as u64;
        let mut usize_ = le32z(&d, p + 24) as u64;
        let (nlen, xlen, clen) = (le16(&d, p + 28) as usize, le16(&d, p + 30) as usize, le16(&d, p + 32) as usize);
        let ext_attr = le32z(&d, p + 38);
        let mut loff = le32z(&d, p + 42) as u64;
        let name = String::from_utf8_lossy(&d[p + 46..p + 46 + nlen]).to_string();
        // zip64 extra field: sizes/offset that were 0xffffffff
        let mut x = p + 46 + nlen;
        let xend = x + xlen;
        while x + 4 <= xend {
            let (id, sz) = (le16(&d, x), le16(&d, x + 2) as usize);
            if id == 1 {
                let mut q = x + 4;
                if usize_ == 0xffff_ffff { usize_ = le64z(&d, q); q += 8; }
                if csize == 0xffff_ffff { csize = le64z(&d, q); q += 8; }
                if loff == 0xffff_ffff { loff = le64z(&d, q); }
            }
            x += 4 + sz;
        }
        p += 46 + nlen + xlen + clen;
        if name.starts_with("__MACOSX/") || name.contains("/__MACOSX/") {
            continue;
        }
        let mode = ext_attr >> 16;
        let lh = loff as usize;
        if &d[lh..lh + 4] != b"PK\x03\x04" {
            return Err(format!("zip: bad local header for {name}"));
        }
        let data_at = lh + 30 + le16(&d, lh + 26) as usize + le16(&d, lh + 28) as usize;
        let raw = d.get(data_at..data_at + csize as usize).ok_or("zip: entry past end")?;
        let body = match method {
            0 => raw.to_vec(),
            8 => inflate::inflate_raw(raw)?.0,
            m => return Err(format!("zip: compression method {m} not supported ({name})")),
        };
        if body.len() as u64 != usize_ {
            return Err(format!("zip: size mismatch for {name}"));
        }
        let kind = if name.ends_with('/') { 0o040000 } else if mode & 0o170000 != 0 { mode & 0o170000 } else { 0o100000 };
        let perm = if mode & 0o777 != 0 { mode & 0o777 } else if kind == 0o040000 { 0o755 } else { 0o644 };
        write_entry(out, name.trim_end_matches('/'), kind | perm, &body)?;
        n += 1;
    }
    Ok(n)
}

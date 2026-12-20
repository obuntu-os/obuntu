//! Apple Metallib (`MTLB`) container header and function directory parser.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderStage {
    Vertex,
    Fragment,
    Compute,
}

#[derive(Clone, Debug)]
pub struct MetallibFunctionInfo {
    pub name: String,
    pub stage: ShaderStage,
    pub bitcode_offset: usize,
    pub bitcode_size: usize,
}

/// Parse an Apple 88-byte `MTLB` container, a synthetic 80-byte `MTLB` container,
/// or a raw LLVM bitcode (`BC\xc0\xde`) stream into its function directory.
pub fn parse_metallib(bytes: &[u8]) -> Vec<MetallibFunctionInfo> {
    if bytes.len() >= 88 && &bytes[0..4] == b"MTLB" {
        if let Some(funcs) = parse_apple_mtlb(bytes) {
            if !funcs.is_empty() {
                return funcs;
            }
        }
    }
    if bytes.len() >= 80 && &bytes[0..4] == b"MTLB" {
        if let Some(funcs) = parse_synthetic_mtlb(bytes) {
            if !funcs.is_empty() {
                return funcs;
            }
        }
    }
    // Raw BC\xc0\xde fallback
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i..i + 4] == [b'B', b'C', 0xC0, 0xDE] {
            let end = bytes[i + 4..]
                .windows(4)
                .position(|w| w == [b'B', b'C', 0xC0, 0xDE])
                .map(|p| i + 4 + p)
                .unwrap_or(bytes.len());
            out.push(MetallibFunctionInfo {
                name: format!("kernel_{}", out.len()),
                stage: ShaderStage::Compute,
                bitcode_offset: i,
                bitcode_size: end - i,
            });
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn kind_to_stage(kind: u8) -> ShaderStage {
    match kind {
        0 => ShaderStage::Vertex,
        1 => ShaderStage::Fragment,
        _ => ShaderStage::Compute,
    }
}

/// Real Apple 88-byte `MTLB` header with `NAME`/`TYPE`/`OFFT`/`MDSZ`/`ENDT` tag records.
fn parse_apple_mtlb(bytes: &[u8]) -> Option<Vec<MetallibFunctionInfo>> {
    let fl_off = u64::from_le_bytes(bytes[0x18..0x20].try_into().ok()?) as usize;
    let fl_sz = u64::from_le_bytes(bytes[0x20..0x28].try_into().ok()?) as usize;
    let bc_off = u64::from_le_bytes(bytes[0x48..0x50].try_into().ok()?) as usize;
    let bc_sz = u64::from_le_bytes(bytes[0x50..0x58].try_into().ok()?) as usize;
    if fl_off < 0x58 || fl_off + 4 > bytes.len() || fl_sz == 0 || bc_off + bc_sz > bytes.len() {
        return None;
    }
    let count = u32::from_le_bytes(bytes[fl_off..fl_off + 4].try_into().ok()?) as usize;
    if count == 0 || count > 65536 {
        return None;
    }
    let mut pos = fl_off + 4;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 4 > bytes.len() {
            break;
        }
        let entry_sz = u32::from_le_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        if entry_sz < 4 || pos + entry_sz > bytes.len() {
            break;
        }
        let end = pos + entry_sz;
        let mut p = pos + 4;
        let mut name = String::new();
        let mut kind = 2u8;
        let mut bc_rel = 0usize;
        let mut md_sz = 0usize;
        while p + 4 <= end {
            let tag = &bytes[p..p + 4];
            p += 4;
            if tag == b"ENDT" {
                break;
            }
            if p + 2 > end {
                break;
            }
            let tlen = u16::from_le_bytes([bytes[p], bytes[p + 1]]) as usize;
            p += 2;
            if p + tlen > end {
                break;
            }
            let val = &bytes[p..p + tlen];
            p += tlen;
            match tag {
                b"NAME" => {
                    let s = val.split(|&b| b == 0).next().unwrap_or(val);
                    name = String::from_utf8_lossy(s).into_owned();
                }
                b"TYPE" if !val.is_empty() => kind = val[0],
                b"OFFT" if val.len() >= 24 => {
                    bc_rel = u64::from_le_bytes(val[16..24].try_into().unwrap()) as usize;
                }
                b"MDSZ" if val.len() >= 8 => {
                    md_sz = u64::from_le_bytes(val[0..8].try_into().unwrap()) as usize;
                }
                _ => {}
            }
        }
        if !name.is_empty() {
            out.push(MetallibFunctionInfo {
                name,
                stage: kind_to_stage(kind),
                bitcode_offset: bc_off.saturating_add(bc_rel),
                bitcode_size: md_sz,
            });
        }
        pos = end;
    }
    Some(out)
}

fn parse_synthetic_mtlb(bytes: &[u8]) -> Option<Vec<MetallibFunctionInfo>> {
    let n = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
    let dir = u64::from_le_bytes(bytes[16..24].try_into().ok()?) as usize;
    let size = u64::from_le_bytes(bytes[24..32].try_into().ok()?) as usize;
    if n == 0 || dir.saturating_add(size) > bytes.len() || size < n * 32 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let r = &bytes[dir + i * 32..dir + i * 32 + 32];
        let no = u32::from_le_bytes(r[0..4].try_into().ok()?) as usize;
        let nl = u32::from_le_bytes(r[4..8].try_into().ok()?) as usize;
        let co = u32::from_le_bytes(r[8..12].try_into().ok()?) as usize;
        let cl = u32::from_le_bytes(r[12..16].try_into().ok()?) as usize;
        if no + nl > bytes.len() || co + cl > bytes.len() {
            continue;
        }
        out.push(MetallibFunctionInfo {
            name: String::from_utf8_lossy(&bytes[no..no + nl]).into_owned(),
            stage: kind_to_stage(r[16]),
            bitcode_offset: co,
            bitcode_size: cl,
        });
    }
    Some(out)
}

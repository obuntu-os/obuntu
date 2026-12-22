//! Mach-O reader: architectures, segments, linked libraries, imports, entry point.

pub fn le32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
pub fn le64(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}

pub const MH_MAGIC_64: u32 = 0xfeed_facf;
pub const CPU_X86_64: u32 = 0x0100_0007;
pub const CPU_ARM64: u32 = 0x0100_000c;
pub const CPU_SUBTYPE_ARM64_ALL: u32 = 0;
pub const CPU_SUBTYPE_ARM64E: u32 = 2;

#[derive(Debug, Clone)]
pub struct Segment {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub prot: u32,
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub sectname: String,
    pub addr: u64,
    pub size: u64,
    pub flags: u32,
    pub reserved1: u32,
}

#[derive(Debug, Default, Clone)]
pub struct MachO {
    pub cpu: u32,
    pub cpusubtype: u32,
    pub filetype: u32,
    pub segments: Vec<Segment>,
    pub dylibs: Vec<String>,
    pub entryoff: Option<u64>,
    pub min_macos: Option<String>,
    pub dyld_info: Option<[u32; 10]>,
    pub chained_fixups: Option<(u32, u32)>,
    pub symtab: Option<(u32, u32, u32, u32)>,
    pub dysymtab: Option<(u32, u32)>, // indirectsymoff, nindirectsyms
    pub reexport: Vec<bool>,          // per dylib: LC_REEXPORT_DYLIB
    pub rpaths: Vec<String>,
    pub exports_trie: Option<(u32, u32)>,
    pub install_name: Option<String>,
}

fn cstr(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).to_string()
}

pub fn cpu_name(c: u32) -> &'static str {
    match c {
        CPU_X86_64 => "x86_64",
        CPU_ARM64 => "arm64",
        7 => "i386",
        12 => "arm",
        _ => "unknown",
    }
}

/// Split a (possibly universal) file into its slices: (cpu, cpusubtype, offset, size).
pub fn slices_with_subtype(d: &[u8]) -> Vec<(u32, u32, usize, usize)> {
    if d.len() < 32 {
        return vec![];
    }
    let m = u32::from_be_bytes(d[..4].try_into().unwrap());
    if m == 0xcafe_babe || m == 0xcafe_babf {
        let n = u32::from_be_bytes(d[4..8].try_into().unwrap()) as usize;
        if n == 0 || n > 30 {
            return vec![]; // Java class files share this magic
        }
        let be = |o: usize| u32::from_be_bytes(d[o..o + 4].try_into().unwrap());
        let be64 = |o: usize| u64::from_be_bytes(d[o..o + 8].try_into().unwrap());
        return (0..n)
            .filter_map(|i| {
                if m == 0xcafe_babf {
                    let o = 8 + 32 * i;
                    Some((be(o), be(o + 4), be64(o + 8) as usize, be64(o + 16) as usize))
                } else {
                    let o = 8 + 20 * i;
                    Some((be(o), be(o + 4), be(o + 8) as usize, be(o + 12) as usize))
                }
            })
            .filter(|&(_, _, off, sz)| off + sz <= d.len())
            .collect();
    }
    if le32(d, 0) == MH_MAGIC_64 || le32(d, 0) == 0xfeed_face {
        return vec![(le32(d, 4), le32(d, 8), 0, d.len())];
    }
    vec![]
}

/// Split a (possibly universal) file into its slices: (cpu, offset, size).
pub fn slices(d: &[u8]) -> Vec<(u32, usize, usize)> {
    slices_with_subtype(d).into_iter().map(|(c, _, off, sz)| (c, off, sz)).collect()
}

pub fn parse(s: &[u8]) -> Result<MachO, String> {
    if s.len() < 32 || le32(s, 0) != MH_MAGIC_64 {
        return Err("not a 64-bit Mach-O".into());
    }
    let mut m = MachO { cpu: le32(s, 4), cpusubtype: le32(s, 8), filetype: le32(s, 12), ..Default::default() };
    let ncmds = le32(s, 16);
    let mut p = 32;
    for _ in 0..ncmds {
        if p + 8 > s.len() {
            return Err("truncated load commands".into());
        }
        let (cmd, size) = (le32(s, p), le32(s, p + 4) as usize);
        let c = &s[p..p + size];
        match cmd {
            0x19 => {
                let nsect = le32(c, 64) as usize;
                let sections = (0..nsect)
                    .map(|i| {
                        let o = 72 + 80 * i;
                        Section {
                            sectname: cstr(&c[o..o + 16]),
                            addr: le64(c, o + 32),
                            size: le64(c, o + 40),
                            flags: le32(c, o + 64),
                            reserved1: le32(c, o + 68),
                        }
                    })
                    .collect();
                m.segments.push(Segment {
                    name: cstr(&c[8..24]),
                    vmaddr: le64(c, 24),
                    vmsize: le64(c, 32),
                    fileoff: le64(c, 40),
                    filesize: le64(c, 48),
                    prot: le32(c, 60),
                    sections,
                });
            }
            0xc | 0x8000_0018 | 0x8000_001f | 0x8000_0023 | 0x23 => {
                m.dylibs.push(cstr(&c[le32(c, 8) as usize..]));
                m.reexport.push(cmd == 0x8000_001f);
            }
            0xd => m.install_name = Some(cstr(&c[le32(c, 8) as usize..])),
            0x8000_001c => m.rpaths.push(cstr(&c[le32(c, 8) as usize..])),
            0x8000_0033 => m.exports_trie = Some((le32(c, 8), le32(c, 12))),
            0x8000_0028 => m.entryoff = Some(le64(c, 8)),
            0x32 => {
                let v = le32(c, 12);
                m.min_macos = Some(format!("{}.{}", v >> 16, (v >> 8) & 0xff));
            }
            0x24 if m.min_macos.is_none() => {
                let v = le32(c, 8);
                m.min_macos = Some(format!("{}.{}", v >> 16, (v >> 8) & 0xff));
            }
            0x22 | 0x8000_0022 => {
                let mut a = [0u32; 10];
                for (i, x) in a.iter_mut().enumerate() {
                    *x = le32(c, 8 + 4 * i);
                }
                m.dyld_info = Some(a);
            }
            0x8000_0034 => m.chained_fixups = Some((le32(c, 8), le32(c, 12))),
            0x2 => m.symtab = Some((le32(c, 8), le32(c, 12), le32(c, 16), le32(c, 20))),
            0xb => m.dysymtab = Some((le32(c, 56), le32(c, 60))),
            _ => {}
        }
        p += size;
    }
    Ok(m)
}

/// Imported symbol names (from the symbol table's undefined entries).
pub fn imports(s: &[u8], m: &MachO) -> Vec<String> {
    let Some((symoff, nsyms, stroff, _)) = m.symtab else { return vec![] };
    let mut out = Vec::new();
    for i in 0..nsyms as usize {
        let o = symoff as usize + 16 * i;
        if o + 16 > s.len() {
            break;
        }
        let ntype = s[o + 4];
        if ntype & 0x0e == 0 && ntype & 0x01 != 0 && ntype & 0xe0 == 0 {
            out.push(cstr(&s[stroff as usize + le32(s, o) as usize..]));
        }
    }
    out
}

/// Exported/defined external symbol names (from the symbol table and dyld exports trie).
pub fn defined_symbols(s: &[u8], m: &MachO) -> Vec<String> {
    let mut out = Vec::new();
    if let Some((symoff, nsyms, stroff, _)) = m.symtab {
        for i in 0..nsyms as usize {
            let o = symoff as usize + 16 * i;
            if o + 16 > s.len() {
                break;
            }
            let ntype = s[o + 4];
            if (ntype & 0x0e) != 0 && (ntype & 0x01) != 0 && (ntype & 0xe0) == 0 {
                out.push(cstr(&s[stroff as usize + le32(s, o) as usize..]));
            }
        }
    }
    if let Some((off, size)) = m.exports_trie.or(m.dyld_info.map(|d| (d[8], d[9]))) {
        let off = off as usize;
        let size = size as usize;
        if size > 0 && off.saturating_add(size) <= s.len() {
            let trie = &s[off..off + size];
            let mut prefix = Vec::new();
            walk_export_trie(trie, 0, &mut prefix, &mut out, 0);
        }
    }
    out
}

fn read_uleb_trie(d: &[u8], p: &mut usize) -> u64 {
    let (mut v, mut sh) = (0u64, 0u32);
    while *p < d.len() {
        let b = d[*p];
        *p += 1;
        v |= ((b & 0x7f) as u64) << sh;
        if b & 0x80 == 0 {
            break;
        }
        sh = sh.saturating_add(7);
        if sh >= 64 {
            break;
        }
    }
    v
}

fn walk_export_trie(d: &[u8], node: usize, prefix: &mut Vec<u8>, out: &mut Vec<String>, depth: usize) {
    if node >= d.len() || depth > 128 {
        return;
    }
    let mut p = node;
    let term = read_uleb_trie(d, &mut p) as usize;
    if term > 0 && !prefix.is_empty() {
        if let Ok(s) = std::str::from_utf8(prefix) {
            out.push(s.to_string());
        }
    }
    p = p.saturating_add(term);
    if p >= d.len() {
        return;
    }
    let nchild = d[p];
    p += 1;
    for _ in 0..nchild {
        if p >= d.len() {
            break;
        }
        let Some(nul) = d[p..].iter().position(|&c| c == 0) else { break };
        let edge = &d[p..p + nul];
        p += nul + 1;
        let child = read_uleb_trie(d, &mut p) as usize;
        let saved = prefix.len();
        prefix.extend_from_slice(edge);
        walk_export_trie(d, child, prefix, out, depth + 1);
        prefix.truncate(saved);
    }
}

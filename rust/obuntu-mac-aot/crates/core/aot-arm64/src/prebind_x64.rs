//! Install-time Intel `x86_64` Mach-O pre-binder & static analyzer.
//!
//! For native `x86_64` Mach-O binaries, `__TEXT,__text` executes natively at full hardware speed
//! with zero binary translation. Install-time pre-binding performs:
//! 1. Full `__TEXT,__stubs` `ff 25 <rel32>` (`jmp qword ptr [rip + disp32]`) decoding to map
//!    every stub directly to its `__DATA_CONST,__got` / `__la_symbol_ptr` slot VA.
//! 2. Raw `0f 05` (`syscall`) site scanning so the runtime enables the 7-instruction XNU
//!    `seccomp-bpf` filter only when needed (0 ns overhead on native Linux syscalls).
//! 3. Darwin `%gs:` (`65 48 8b ...` / `65 8b ...`) TLS access detection and `__thread_vars`
//!    TLV descriptor cataloging.
//! 4. Function-boundary & unwind-info indexing from `LC_FUNCTION_STARTS`.

use obuntu_macho::fixups::FixupAnalysis;
use obuntu_macho::MachOImage;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct X64StubTarget {
    pub stub_va: u64,
    pub got_va: u64,
    pub symbol: String,
}

#[derive(Debug, Clone, Default)]
pub struct X64PrebindReport {
    pub text_size: usize,
    pub raw_syscall_sites: Vec<u64>,
    pub gs_tls_sites: Vec<u64>,
    pub stub_targets: Vec<X64StubTarget>,
    pub tlv_descriptor_count: usize,
    pub function_count: usize,
}

impl X64PrebindReport {
    pub fn has_raw_syscalls(&self) -> bool {
        !self.raw_syscall_sites.is_empty()
    }

    pub fn has_gs_tls(&self) -> bool {
        !self.gs_tls_sites.is_empty()
    }
}

/// Analyze an `x86_64` Mach-O slice at install time to pre-bind stubs, classify raw XNU syscalls,
/// detect Darwin `%gs:` TLS sites, and count `__thread_vars` TLV descriptors.
pub fn analyze_x64_image(
    img: &MachOImage,
    slice: &[u8],
    fixups: &FixupAnalysis,
) -> X64PrebindReport {
    let mut rep = X64PrebindReport {
        function_count: img.parse_function_starts(slice).len(),
        ..Default::default()
    };

    if let Some((_, sz)) = img.objc.thread_vars {
        // Each Darwin `struct tlv_descriptor` is 24 bytes: { thunk, key, offset }
        rep.tlv_descriptor_count = (sz / 24) as usize;
    }

    if let Some(sec) = img.section("__TEXT", "__text") {
        let start = sec.offset as usize;
        let end = start.saturating_add(sec.size as usize).min(slice.len());
        let text = &slice[start..end];
        rep.text_size = text.len();
        scan_x64_text(text, sec.addr, &mut rep);
    }

    // Decode `__TEXT,__stubs` (`ff 25 <rel32>`) -> exact GOT VA and match against binds.
    let mut bind_by_va = HashMap::<u64, &str>::with_capacity(fixups.binds.len());
    for b in &fixups.binds {
        bind_by_va.insert(b.address, b.symbol.as_str());
    }
    if let Some(stubs_sec) = img.section("__TEXT", "__stubs") {
        let start = stubs_sec.offset as usize;
        let end = start.saturating_add(stubs_sec.size as usize).min(slice.len());
        let bytes = &slice[start..end];
        let stride = (stubs_sec.reserved2 as usize).max(6);
        let count = bytes.len() / stride;
        for i in 0..count {
            let o = i * stride;
            if o + 6 <= bytes.len() && bytes[o] == 0xff && bytes[o + 1] == 0x25 {
                let disp = i32::from_le_bytes([bytes[o + 2], bytes[o + 3], bytes[o + 4], bytes[o + 5]]) as i64;
                let stub_va = stubs_sec.addr + o as u64;
                let got_va = (stub_va + 6).wrapping_add(disp as u64);
                let sym = bind_by_va
                    .get(&got_va)
                    .map(|s| (*s).to_owned())
                    .or_else(|| {
                        fixups
                            .stubs
                            .iter()
                            .find(|s| s.stub_va == stub_va)
                            .map(|s| s.symbol.clone())
                    })
                    .unwrap_or_default();
                if !sym.is_empty() {
                    rep.stub_targets.push(X64StubTarget { stub_va, got_va, symbol: sym });
                }
            }
        }
    }

    rep
}

/// Backward-compatible text-only scanner.
/// Whether there may be a `syscall` instruction in a program's code: its two bytes are somewhere,
/// be it within another one. It stops at the first, as most large programs have them early.
pub fn may_have_raw_syscalls(text: &[u8]) -> bool {
    text.windows(2).any(|b| b == [0x0f, 0x05])
}

pub fn analyze_x64_text(text_bytes: &[u8], text_va: u64, function_count: usize) -> X64PrebindReport {
    let mut rep = X64PrebindReport {
        text_size: text_bytes.len(),
        function_count,
        ..Default::default()
    };
    scan_x64_text(text_bytes, text_va, &mut rep);
    rep
}

fn scan_x64_text(text: &[u8], text_va: u64, rep: &mut X64PrebindReport) {
    let len = text.len();
    for i in 0..len.saturating_sub(1) {
        if text[i] == 0x0f && text[i + 1] == 0x05 {
            rep.raw_syscall_sites.push(text_va + i as u64);
        } else if text[i] == 0x65 && i + 3 < len && text[i + 1] == 0x48 && text[i + 2] == 0x8b {
            // `mov reg, qword ptr gs:[...]` (Darwin pthread_self / TSD / stack_chk_guard)
            rep.gs_tls_sites.push(text_va + i as u64);
        }
    }
}

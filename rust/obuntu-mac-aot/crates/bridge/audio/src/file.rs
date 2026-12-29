//! AudioFile and ExtAudioFile: WAV / AIFF / CAF linear PCM read and write natively; other formats
//! (MP3, AAC/ADTS, M4A, FLAC, Ogg, Opus, ...) are demuxed and decoded through libavformat/libavcodec.

use super::converter::Conv;
use super::ff::{self, Demux, MediaKind};
use super::types::*;
use crate::cf::{self, CFTypeRef};
use crate::guest;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub const FT_AIFF: u32 = fourcc(b"AIFF");
pub const FT_AIFC: u32 = fourcc(b"AIFC");
pub const FT_WAVE: u32 = fourcc(b"WAVE");
pub const FT_CAF: u32 = fourcc(b"caff");
pub const FT_MP3: u32 = fourcc(b"MPG3");
pub const FT_AAC_ADTS: u32 = fourcc(b"adts");
pub const FT_M4A: u32 = fourcc(b"m4af");
pub const FT_MP4: u32 = fourcc(b"mp4f");
pub const FT_FLAC: u32 = fourcc(b"flac");
pub const FT_OGG: u32 = fourcc(b"ogg ");

enum Store {
    File(std::fs::File),
    Cb { client: u64, read: u64, write: u64, size: u64, set_size: u64 },
    Mem(Vec<u8>),
}

impl Store {
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize {
        match self {
            Store::File(f) => {
                if f.seek(SeekFrom::Start(off)).is_err() {
                    return 0;
                }
                let mut got = 0;
                while got < buf.len() {
                    match f.read(&mut buf[got..]) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got += n,
                    }
                }
                got
            }
            Store::Cb { client, read, .. } => {
                if *read == 0 {
                    return 0;
                }
                let mut actual = 0u32;
                guest::call(*read, &[*client, off, buf.len() as u64, buf.as_mut_ptr() as u64, &mut actual as *mut u32 as u64]);
                (actual as usize).min(buf.len())
            }
            Store::Mem(v) => {
                let o = off as usize;
                if o >= v.len() {
                    return 0;
                }
                let n = buf.len().min(v.len() - o);
                buf[..n].copy_from_slice(&v[o..o + n]);
                n
            }
        }
    }
    fn write_at(&mut self, off: u64, data: &[u8]) -> bool {
        match self {
            Store::File(f) => f.seek(SeekFrom::Start(off)).is_ok() && f.write_all(data).is_ok(),
            Store::Cb { client, write, .. } => {
                if *write == 0 {
                    return false;
                }
                let mut actual = 0u32;
                let r = guest::call(*write, &[*client, off, data.len() as u64, data.as_ptr() as u64, &mut actual as *mut u32 as u64]);
                r as i32 == 0 && actual as usize == data.len()
            }
            Store::Mem(v) => {
                let o = off as usize;
                if v.len() < o + data.len() {
                    v.resize(o + data.len(), 0);
                }
                v[o..o + data.len()].copy_from_slice(data);
                true
            }
        }
    }
    fn size(&mut self) -> u64 {
        match self {
            Store::File(f) => f.metadata().map(|m| m.len()).unwrap_or(0),
            Store::Cb { client, size, .. } => {
                if *size == 0 {
                    return 0;
                }
                (guest::call(*size, &[*client]) as i64).max(0) as u64
            }
            Store::Mem(v) => v.len() as u64,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cont {
    Wav,
    Aiff,
    Caf,
    Av,
}

pub struct AFile {
    store: Store,
    ty: u32,
    cont: Cont,
    fmt: Asbd,
    data_off: u64,
    data_len: u64,
    writing: bool,
    cookie: Vec<u8>,
    // compressed (libav) files
    packets: Vec<Vec<u8>>,
    info: Vec<(String, String)>,
}

static FILES: Mutex<Option<HashMap<u64, Arc<Mutex<AFile>>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0x4100_0000);

fn get(h: u64) -> Option<Arc<Mutex<AFile>>> {
    lock(&FILES).as_ref().and_then(|m| m.get(&h).cloned())
}
fn add(f: AFile) -> u64 {
    let h = NEXT.fetch_add(0x10, Ordering::SeqCst);
    lock(&FILES).get_or_insert_with(HashMap::new).insert(h, Arc::new(Mutex::new(f)));
    h
}

// ---------------------------------------------------------------- header parsing

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}
fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn be64(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(b[o..o + 8].try_into().unwrap_or([0; 8]))
}

fn pcm_asbd(rate: f64, ch: u32, bits: u32, float: bool, be: bool, signed: bool) -> Asbd {
    let bytes = bits.div_ceil(8);
    let mut flags = FF_PACKED;
    if float {
        flags |= FF_FLOAT;
    } else if signed {
        flags |= FF_SIGNED_INT;
    }
    if be {
        flags |= FF_BIG_ENDIAN;
    }
    Asbd { rate, format_id: F_LPCM, flags, bytes_per_packet: bytes * ch, frames_per_packet: 1, bytes_per_frame: bytes * ch, channels: ch, bits, reserved: 0 }
}

fn f80_to_f64(b: &[u8]) -> f64 {
    let exp = (((b[0] & 0x7f) as i32) << 8) | b[1] as i32;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap_or([0; 8]));
    if exp == 0 && mant == 0 {
        return 0.0;
    }
    let v = mant as f64 * 2f64.powi(exp - 16383 - 63);
    if b[0] & 0x80 != 0 { -v } else { v }
}
fn f64_to_f80(v: f64) -> [u8; 10] {
    let mut out = [0u8; 10];
    if v == 0.0 {
        return out;
    }
    let sign = if v < 0.0 { 0x80u8 } else { 0 };
    let a = v.abs();
    let exp = a.log2().floor() as i32;
    let mant = (a / 2f64.powi(exp) * 2f64.powi(63)) as u64;
    let e = (exp + 16383) as u16;
    out[0] = sign | (e >> 8) as u8;
    out[1] = (e & 0xff) as u8;
    out[2..10].copy_from_slice(&mant.to_be_bytes());
    out
}

fn parse_wav(s: &mut Store) -> Option<(Asbd, u64, u64)> {
    let mut hdr = [0u8; 12];
    if s.read_at(0, &mut hdr) < 12 || &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
        return None;
    }
    let size = s.size();
    let mut pos = 12u64;
    let mut fmt: Option<Asbd> = None;
    while pos + 8 <= size {
        let mut ch = [0u8; 8];
        s.read_at(pos, &mut ch);
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let len = le32(&ch, 4) as u64;
        if &id == b"fmt " {
            let mut b = vec![0u8; len.min(64) as usize];
            s.read_at(pos + 8, &mut b);
            if b.len() < 16 {
                return None;
            }
            let mut tag = le16(&b, 0);
            let channels = le16(&b, 2) as u32;
            let rate = le32(&b, 4) as f64;
            let bits = le16(&b, 14) as u32;
            if tag == 0xFFFE && b.len() >= 26 {
                tag = le16(&b, 24);
            }
            fmt = Some(match tag {
                1 => pcm_asbd(rate, channels, bits, false, false, bits > 8),
                3 => pcm_asbd(rate, channels, bits, true, false, false),
                6 => Asbd { rate, format_id: F_ALAW, channels, bytes_per_packet: channels, frames_per_packet: 1, bytes_per_frame: channels, bits: 8, ..Default::default() },
                7 => Asbd { rate, format_id: F_ULAW, channels, bytes_per_packet: channels, frames_per_packet: 1, bytes_per_frame: channels, bits: 8, ..Default::default() },
                _ => return None,
            });
        } else if &id == b"data" {
            let f = fmt?;
            let avail = size.saturating_sub(pos + 8);
            let len = if len == 0xFFFF_FFFF || len > avail { avail } else { len };
            return Some((f, pos + 8, len));
        }
        pos += 8 + len + (len & 1);
    }
    None
}

/// RIFF LIST/INFO tags (INAM title, IART artist, IPRD album, ICMT comment, ICRD year, IGNR genre).
fn wav_info(s: &mut Store) -> Vec<(String, String)> {
    let size = s.size();
    let mut out = Vec::new();
    let mut pos = 12u64;
    while pos + 8 <= size {
        let mut ch = [0u8; 8];
        s.read_at(pos, &mut ch);
        let len = le32(&ch, 4) as u64;
        if &ch[0..4] == b"LIST" && len >= 4 && len < (1 << 20) {
            let mut b = vec![0u8; len as usize];
            s.read_at(pos + 8, &mut b);
            if &b[0..4] == b"INFO" {
                let mut p = 4;
                while p + 8 <= b.len() {
                    let id = [b[p], b[p + 1], b[p + 2], b[p + 3]];
                    let l = le32(&b, p + 4) as usize;
                    if p + 8 + l > b.len() {
                        break;
                    }
                    let text = String::from_utf8_lossy(&b[p + 8..p + 8 + l]).trim_end_matches('\0').to_string();
                    let key = match &id {
                        b"INAM" => "title",
                        b"IART" => "artist",
                        b"IPRD" => "album",
                        b"ICMT" => "comment",
                        b"ICRD" => "date",
                        b"IGNR" => "genre",
                        b"ISFT" => "software",
                        _ => "",
                    };
                    if !key.is_empty() && !text.is_empty() {
                        out.push((key.to_string(), text));
                    }
                    p += 8 + l + (l & 1);
                }
            }
        }
        pos += 8 + len + (len & 1);
    }
    out
}

fn parse_aiff(s: &mut Store) -> Option<(Asbd, u64, u64)> {
    let mut hdr = [0u8; 12];
    if s.read_at(0, &mut hdr) < 12 || &hdr[0..4] != b"FORM" || !(&hdr[8..12] == b"AIFF" || &hdr[8..12] == b"AIFC") {
        return None;
    }
    let aifc = &hdr[8..12] == b"AIFC";
    let size = s.size();
    let mut pos = 12u64;
    let mut fmt: Option<Asbd> = None;
    while pos + 8 <= size {
        let mut ch = [0u8; 8];
        s.read_at(pos, &mut ch);
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let len = be32(&ch, 4) as u64;
        if &id == b"COMM" {
            let mut b = vec![0u8; len.min(64) as usize];
            s.read_at(pos + 8, &mut b);
            if b.len() < 18 {
                return None;
            }
            let channels = be16(&b, 0) as u32;
            let bits = be16(&b, 6) as u32;
            let rate = f80_to_f64(&b[8..18]);
            let comp = if aifc && b.len() >= 22 { [b[18], b[19], b[20], b[21]] } else { *b"NONE" };
            fmt = Some(match &comp {
                b"NONE" | b"twos" => pcm_asbd(rate, channels, bits, false, true, true),
                b"sowt" => pcm_asbd(rate, channels, bits, false, false, true),
                b"fl32" | b"FL32" => pcm_asbd(rate, channels, 32, true, true, false),
                b"fl64" | b"FL64" => pcm_asbd(rate, channels, 64, true, true, false),
                b"in24" => pcm_asbd(rate, channels, 24, false, true, true),
                b"in32" => pcm_asbd(rate, channels, 32, false, true, true),
                _ => return None,
            });
        } else if &id == b"SSND" {
            let f = fmt?;
            let mut b = [0u8; 8];
            s.read_at(pos + 8, &mut b);
            let off = be32(&b, 0) as u64;
            let avail = size.saturating_sub(pos + 16 + off);
            return Some((f, pos + 16 + off, (len.saturating_sub(8 + off)).min(avail)));
        }
        pos += 8 + len + (len & 1);
    }
    None
}

fn parse_caf(s: &mut Store) -> Option<(Asbd, u64, u64)> {
    let mut hdr = [0u8; 8];
    if s.read_at(0, &mut hdr) < 8 || &hdr[0..4] != b"caff" {
        return None;
    }
    let size = s.size();
    let mut pos = 8u64;
    let mut fmt: Option<Asbd> = None;
    while pos + 12 <= size {
        let mut ch = [0u8; 12];
        s.read_at(pos, &mut ch);
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let len = be64(&ch, 4);
        if &id == b"desc" {
            let mut b = [0u8; 32];
            s.read_at(pos + 12, &mut b);
            let rate = f64::from_bits(be64(&b, 0));
            let fid = [b[8], b[9], b[10], b[11]];
            let fl = be32(&b, 12);
            let bpp = be32(&b, 16);
            let fpp = be32(&b, 20);
            let chn = be32(&b, 24);
            let bits = be32(&b, 28);
            let format_id = u32::from_be_bytes(fid);
            if format_id == F_LPCM {
                let le = fl & 2 != 0;
                let float = fl & 1 != 0;
                let mut a = pcm_asbd(rate, chn, bits, float, !le, !float);
                a.bytes_per_packet = bpp;
                a.bytes_per_frame = bpp;
                a.frames_per_packet = fpp.max(1);
                fmt = Some(a);
            } else {
                fmt = Some(Asbd { rate, format_id, flags: 0, bytes_per_packet: bpp, frames_per_packet: fpp, bytes_per_frame: 0, channels: chn, bits, reserved: 0 });
            }
        } else if &id == b"data" {
            let f = fmt?;
            let avail = size.saturating_sub(pos + 12 + 4);
            let l = if len == u64::MAX || len > avail + 4 { avail } else { len.saturating_sub(4) };
            return Some((f, pos + 16, l));
        }
        if len == u64::MAX {
            break;
        }
        pos += 12 + len;
    }
    None
}

fn av_asbd(st: &ff::StreamInfo) -> Option<(Asbd, u32)> {
    use ff::codec::*;
    let (id, fpp, ft) = match st.codec_id {
        AAC => (F_AAC, 1024, FT_AAC_ADTS),
        MP3 => (F_MP3, if st.sample_rate < 32000 { 576 } else { 1152 }, FT_MP3),
        MP2 => (F_MP2, 1152, FT_MP3),
        OPUS => (F_OPUS, 960, FT_OGG),
        FLAC => (F_FLAC, 4096, FT_FLAC),
        ALAC => (F_ALAC, 4096, FT_M4A),
        AC3 => (F_AC3, 1536, FT_M4A),
        EAC3 => (F_EAC3, 1536, FT_M4A),
        _ => return None,
    };
    Some((Asbd { rate: st.sample_rate as f64, format_id: id, flags: 0, bytes_per_packet: 0, frames_per_packet: fpp, bytes_per_frame: 0, channels: st.channels.max(1), bits: 0, reserved: 0 }, ft))
}

fn open_av(path: &str) -> Option<AFile> {
    let mut d = Demux::open(path)?;
    let st = d.streams.iter().find(|s| s.kind == MediaKind::Audio)?.clone();
    let (fmt, ty) = av_asbd(&st)?;
    let mut packets = Vec::new();
    while let Some(p) = d.read() {
        if p.stream == st.index {
            packets.push(p.data);
        }
    }
    let ty = if path.ends_with(".m4a") || path.ends_with(".mp4") { FT_M4A } else { ty };
    Some(AFile { store: Store::Mem(Vec::new()), ty, cont: Cont::Av, fmt, data_off: 0, data_len: packets.iter().map(|p| p.len() as u64).sum(), writing: false, cookie: st.extradata, packets, info: d.metadata.clone() })
}

fn path_of(url: CFTypeRef) -> Option<String> {
    cf::url_fs_path(url)
}

fn sniff(s: &mut Store) -> Option<AFile> {
    if let Some((f, o, l)) = parse_wav(s) {
        let info = wav_info(s);
        return Some(AFile { store: std::mem::replace(s, Store::Mem(Vec::new())), ty: FT_WAVE, cont: Cont::Wav, fmt: f, data_off: o, data_len: l, writing: false, cookie: Vec::new(), packets: Vec::new(), info });
    }
    if let Some((f, o, l)) = parse_aiff(s) {
        return Some(AFile { store: std::mem::replace(s, Store::Mem(Vec::new())), ty: FT_AIFF, cont: Cont::Aiff, fmt: f, data_off: o, data_len: l, writing: false, cookie: Vec::new(), packets: Vec::new(), info: Vec::new() });
    }
    if let Some((f, o, l)) = parse_caf(s) {
        return Some(AFile { store: std::mem::replace(s, Store::Mem(Vec::new())), ty: FT_CAF, cont: Cont::Caf, fmt: f, data_off: o, data_len: l, writing: false, cookie: Vec::new(), packets: Vec::new(), info: Vec::new() });
    }
    None
}

// ---------------------------------------------------------------- writing

impl AFile {
    fn write_header(&mut self) -> bool {
        let a = self.fmt;
        let len = self.data_len;
        match self.cont {
            Cont::Wav => {
                let float = a.flags & FF_FLOAT != 0;
                let mut h = Vec::new();
                h.extend_from_slice(b"RIFF");
                h.extend_from_slice(&((36 + len) as u32).to_le_bytes());
                h.extend_from_slice(b"WAVEfmt ");
                h.extend_from_slice(&16u32.to_le_bytes());
                h.extend_from_slice(&(if float { 3u16 } else { 1 }).to_le_bytes());
                h.extend_from_slice(&(a.channels as u16).to_le_bytes());
                h.extend_from_slice(&(a.rate as u32).to_le_bytes());
                h.extend_from_slice(&((a.rate as u32) * a.bytes_per_frame).to_le_bytes());
                h.extend_from_slice(&(a.bytes_per_frame as u16).to_le_bytes());
                h.extend_from_slice(&(a.bits as u16).to_le_bytes());
                h.extend_from_slice(b"data");
                h.extend_from_slice(&(len as u32).to_le_bytes());
                self.data_off = h.len() as u64;
                self.store.write_at(0, &h)
            }
            Cont::Aiff => {
                let mut h = Vec::new();
                h.extend_from_slice(b"FORM");
                h.extend_from_slice(&((46 + len + (len & 1)) as u32).to_be_bytes());
                h.extend_from_slice(b"AIFFCOMM");
                h.extend_from_slice(&18u32.to_be_bytes());
                h.extend_from_slice(&(a.channels as u16).to_be_bytes());
                let frames = if a.bytes_per_frame > 0 { len / a.bytes_per_frame as u64 } else { 0 };
                h.extend_from_slice(&(frames as u32).to_be_bytes());
                h.extend_from_slice(&(a.bits as u16).to_be_bytes());
                h.extend_from_slice(&f64_to_f80(a.rate));
                h.extend_from_slice(b"SSND");
                h.extend_from_slice(&((8 + len) as u32).to_be_bytes());
                h.extend_from_slice(&[0u8; 8]);
                self.data_off = h.len() as u64;
                self.store.write_at(0, &h)
            }
            Cont::Caf => {
                let mut h = Vec::new();
                h.extend_from_slice(b"caff");
                h.extend_from_slice(&1u16.to_be_bytes());
                h.extend_from_slice(&0u16.to_be_bytes());
                h.extend_from_slice(b"desc");
                h.extend_from_slice(&32u64.to_be_bytes());
                h.extend_from_slice(&a.rate.to_bits().to_be_bytes());
                h.extend_from_slice(&a.format_id.to_be_bytes());
                let fl = if a.flags & FF_FLOAT != 0 { 1 } else { 0 } | if a.flags & FF_BIG_ENDIAN == 0 { 2 } else { 0 };
                h.extend_from_slice(&(fl as u32).to_be_bytes());
                h.extend_from_slice(&a.bytes_per_packet.to_be_bytes());
                h.extend_from_slice(&a.frames_per_packet.max(1).to_be_bytes());
                h.extend_from_slice(&a.channels.to_be_bytes());
                h.extend_from_slice(&a.bits.to_be_bytes());
                h.extend_from_slice(b"data");
                h.extend_from_slice(&(len + 4).to_be_bytes());
                h.extend_from_slice(&0u32.to_be_bytes());
                self.data_off = h.len() as u64;
                self.store.write_at(0, &h)
            }
            Cont::Av => false,
        }
    }
}

fn open_for_write(url: CFTypeRef, ty: u32, fmt: &Asbd, store: Option<Store>) -> Result<u64, OSStatus> {
    let cont = match ty {
        FT_WAVE => Cont::Wav,
        FT_AIFF => Cont::Aiff,
        FT_CAF => Cont::Caf,
        _ => return Err(AFILE_UNSUPPORTED_FILE_TYPE),
    };
    if fmt.format_id != F_LPCM {
        return Err(AFILE_UNSUPPORTED_DATA_FORMAT);
    }
    let mut a = *fmt;
    if cont == Cont::Wav {
        a.flags &= !FF_BIG_ENDIAN;
    }
    if cont == Cont::Aiff {
        a.flags |= FF_BIG_ENDIAN;
    }
    if a.flags & FF_NON_INTERLEAVED != 0 {
        return Err(AFILE_UNSUPPORTED_DATA_FORMAT);
    }
    let store = match store {
        Some(s) => {
            // The app's storage may hold an older file: start from nothing.
            if let Store::Cb { client, set_size, .. } = &s {
                if *set_size != 0 && guest::call(*set_size, &[*client, 0]) as i32 != 0 {
                    return Err(AFILE_PERMISSIONS);
                }
            }
            s
        }
        None => {
            let p = path_of(url).ok_or(AFILE_FILE_NOT_FOUND)?;
            let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).map_err(|_| AFILE_PERMISSIONS)?;
            Store::File(f)
        }
    };
    let mut af = AFile { store, ty, cont, fmt: a, data_off: 0, data_len: 0, writing: true, cookie: Vec::new(), packets: Vec::new(), info: Vec::new() };
    if !af.write_header() {
        return Err(AFILE_PERMISSIONS);
    }
    Ok(add(af))
}

// ---------------------------------------------------------------- C API

pub unsafe extern "C" fn AudioFileOpenURL(url: CFTypeRef, perm: i8, _hint: u32, out: *mut u64) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let Some(path) = path_of(url) else { return AFILE_FILE_NOT_FOUND };
    let write = perm & 2 != 0;
    let f = match std::fs::OpenOptions::new().read(true).write(write).open(&path) {
        Ok(f) => f,
        Err(e) => return if e.kind() == std::io::ErrorKind::NotFound { AFILE_FILE_NOT_FOUND } else { AFILE_PERMISSIONS },
    };
    let mut store = Store::File(f);
    if let Some(af) = sniff(&mut store) {
        *out = add(af);
        return NO_ERR;
    }
    match open_av(&path) {
        Some(af) => {
            *out = add(af);
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_FILE_TYPE,
    }
}

pub unsafe extern "C" fn AudioFileOpenWithCallbacks(client: u64, read: u64, write: u64, size: u64, set_size: u64, _hint: u32, out: *mut u64) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let mut store = Store::Cb { client, read, write, size, set_size };
    match sniff(&mut store) {
        Some(af) => {
            *out = add(af);
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_FILE_TYPE,
    }
}

pub unsafe extern "C" fn AudioFileCreateWithURL(url: CFTypeRef, ty: u32, fmt: *const Asbd, _flags: u32, out: *mut u64) -> OSStatus {
    if fmt.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    match open_for_write(url, ty, &*fmt, None) {
        Ok(h) => {
            *out = h;
            NO_ERR
        }
        Err(e) => e,
    }
}

pub unsafe extern "C" fn AudioFileInitializeWithCallbacks(client: u64, read: u64, write: u64, size: u64, set_size: u64, ty: u32, fmt: *const Asbd, _flags: u32, out: *mut u64) -> OSStatus {
    if fmt.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    match open_for_write(std::ptr::null(), ty, &*fmt, Some(Store::Cb { client, read, write, size, set_size })) {
        Ok(h) => {
            *out = h;
            NO_ERR
        }
        Err(e) => e,
    }
}

pub unsafe extern "C" fn AudioFileClose(h: u64) -> OSStatus {
    let f = lock(&FILES).as_mut().and_then(|m| m.remove(&h));
    match f {
        Some(f) => {
            let mut g = lock(&f);
            if g.writing {
                g.write_header();
            }
            NO_ERR
        }
        None => PARAM_ERR,
    }
}
/// Files are always written with their audio data in one contiguous chunk after the header,
/// which is the layout this call asks for.
pub unsafe extern "C" fn AudioFileOptimize(h: u64) -> OSStatus {
    if get(h).is_some() { NO_ERR } else { AFILE_NOT_OPEN }
}

impl AFile {
    fn packet_count(&self) -> u64 {
        match self.cont {
            Cont::Av => self.packets.len() as u64,
            _ => {
                if self.fmt.bytes_per_packet > 0 {
                    self.data_len / self.fmt.bytes_per_packet as u64
                } else {
                    0
                }
            }
        }
    }
    fn frame_count(&self) -> u64 {
        self.packet_count() * self.fmt.frames_per_packet.max(1) as u64
    }
    /// Read whole packets; returns (bytes, descriptions).
    fn read_packets(&mut self, start: u64, max_packets: u32, max_bytes: usize) -> (Vec<u8>, Vec<PacketDesc>) {
        let mut out = Vec::new();
        let mut descs = Vec::new();
        match self.cont {
            Cont::Av => {
                let mut i = start as usize;
                while i < self.packets.len() && descs.len() < max_packets as usize {
                    let p = &self.packets[i];
                    if out.len() + p.len() > max_bytes {
                        break;
                    }
                    descs.push(PacketDesc { start_offset: out.len() as i64, variable_frames: 0, data_byte_size: p.len() as u32 });
                    out.extend_from_slice(p);
                    i += 1;
                }
            }
            _ => {
                let bpp = self.fmt.bytes_per_packet.max(1) as u64;
                let total = self.data_len / bpp;
                if start >= total {
                    return (out, descs);
                }
                let n = ((total - start) as u32).min(max_packets).min((max_bytes as u64 / bpp) as u32) as u64;
                out.resize((n * bpp) as usize, 0);
                let got = self.store.read_at(self.data_off + start * bpp, &mut out);
                out.truncate(got - got % bpp as usize);
                for i in 0..(out.len() as u64 / bpp) {
                    descs.push(PacketDesc { start_offset: (i * bpp) as i64, variable_frames: 0, data_byte_size: bpp as u32 });
                }
            }
        }
        (out, descs)
    }
}

pub unsafe extern "C" fn AudioFileReadPacketData(h: u64, _cache: u8, io_bytes: *mut u32, descs: *mut PacketDesc, start: i64, io_packets: *mut u32, data: *mut u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    if io_bytes.is_null() || io_packets.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&f);
    let (bytes, ds) = g.read_packets(start.max(0) as u64, *io_packets, *io_bytes as usize);
    if ds.is_empty() && start as u64 >= g.packet_count() {
        *io_packets = 0;
        *io_bytes = 0;
        return AFILE_END_OF_FILE;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    *io_bytes = bytes.len() as u32;
    *io_packets = ds.len() as u32;
    if !descs.is_null() {
        for (i, d) in ds.iter().enumerate() {
            *descs.add(i) = *d;
        }
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioFileReadPackets(h: u64, cache: u8, out_bytes: *mut u32, descs: *mut PacketDesc, start: i64, io_packets: *mut u32, data: *mut u8) -> OSStatus {
    if out_bytes.is_null() {
        return PARAM_ERR;
    }
    // older call: the caller sized `data` generously; bound by packets x max packet size
    if *out_bytes == 0 {
        *out_bytes = u32::MAX / 4;
    }
    AudioFileReadPacketData(h, cache, out_bytes, descs, start, io_packets, data)
}
pub unsafe extern "C" fn AudioFileReadBytes(h: u64, _cache: u8, start: i64, io_n: *mut u32, data: *mut u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    if io_n.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&f);
    if g.cont == Cont::Av {
        return AFILE_OPERATION_NOT_SUPPORTED;
    }
    let start = start.max(0) as u64;
    let n = (*io_n as u64).min(g.data_len.saturating_sub(start)) as usize;
    let buf = std::slice::from_raw_parts_mut(data, n);
    let off = g.data_off + start;
    let got = g.store.read_at(off, buf);
    *io_n = got as u32;
    if got < n { AFILE_END_OF_FILE } else { NO_ERR }
}

fn write_bytes(g: &mut AFile, at: u64, data: &[u8]) -> bool {
    if !g.writing || g.cont == Cont::Av {
        return false;
    }
    if !g.store.write_at(g.data_off + at, data) {
        return false;
    }
    let end = at + data.len() as u64;
    if end > g.data_len {
        g.data_len = end;
    }
    // keep sizes current so a crash leaves a readable file
    g.write_header();
    true
}
pub unsafe extern "C" fn AudioFileWriteBytes(h: u64, _cache: u8, start: i64, io_n: *mut u32, data: *const u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    if io_n.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&f);
    let d = std::slice::from_raw_parts(data, *io_n as usize);
    if write_bytes(&mut g, start.max(0) as u64, d) { NO_ERR } else { AFILE_PERMISSIONS }
}
pub unsafe extern "C" fn AudioFileWritePackets(h: u64, _cache: u8, n_bytes: u32, _descs: *const PacketDesc, start: i64, io_packets: *mut u32, data: *const u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    if io_packets.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&f);
    let bpp = g.fmt.bytes_per_packet.max(1) as u64;
    let d = std::slice::from_raw_parts(data, n_bytes as usize);
    if write_bytes(&mut g, start.max(0) as u64 * bpp, d) {
        *io_packets = (n_bytes as u64 / bpp) as u32;
        NO_ERR
    } else {
        AFILE_PERMISSIONS
    }
}

const P_FILE_FORMAT: u32 = fourcc(b"ffmt");
const P_DATA_FORMAT: u32 = fourcc(b"dfmt");
const P_FORMAT_LIST: u32 = fourcc(b"flst");
const P_MAGIC_COOKIE: u32 = fourcc(b"mgic");
const P_DATA_BYTES: u32 = fourcc(b"bcnt");
const P_PACKET_COUNT: u32 = fourcc(b"pcnt");
const P_MAX_PACKET: u32 = fourcc(b"psze");
const P_PACKET_UPPER: u32 = fourcc(b"pkub");
const P_DATA_OFFSET: u32 = fourcc(b"doff");
const P_BITRATE: u32 = fourcc(b"brat");
const P_EST_DURATION: u32 = fourcc(b"edur");
const P_READY: u32 = fourcc(b"redy");
const P_OPTIMIZED: u32 = fourcc(b"optm");
const P_PACKET_TABLE: u32 = fourcc(b"pnfo");
const P_INFO_DICT: u32 = fourcc(b"info");
const P_DEFER: u32 = fourcc(b"dszu");
const P_DATA_FORMAT_NAME: u32 = fourcc(b"fnme");

fn file_prop(g: &mut AFile, id: u32) -> Option<(Vec<u8>, bool)> {
    Some(match id {
        P_FILE_FORMAT => (u32_bytes(g.ty), false),
        P_DATA_FORMAT => (bytes_of(&g.fmt), g.writing),
        P_FORMAT_LIST => {
            let mut v = bytes_of(&g.fmt);
            v.extend_from_slice(&0u32.to_ne_bytes());
            v.extend_from_slice(&[0u8; 4]);
            (v, false)
        }
        P_MAGIC_COOKIE => {
            if g.cookie.is_empty() {
                return None;
            }
            (g.cookie.clone(), true)
        }
        P_DATA_BYTES => (g.data_len.to_ne_bytes().to_vec(), false),
        P_PACKET_COUNT => (g.packet_count().to_ne_bytes().to_vec(), false),
        P_MAX_PACKET | P_PACKET_UPPER => (u32_bytes(if g.cont == Cont::Av { g.packets.iter().map(|p| p.len() as u32).max().unwrap_or(0) } else { g.fmt.bytes_per_packet }), false),
        P_DATA_OFFSET => ((g.data_off as i64).to_ne_bytes().to_vec(), false),
        P_BITRATE => {
            let secs = g.frame_count() as f64 / g.fmt.rate.max(1.0);
            (u32_bytes(if secs > 0.0 { (g.data_len as f64 * 8.0 / secs) as u32 } else { 0 }), false)
        }
        P_EST_DURATION => (f64_bytes(g.frame_count() as f64 / g.fmt.rate.max(1.0)), false),
        P_READY => (u32_bytes(1), false),
        P_OPTIMIZED => (u32_bytes(1), false),
        P_DEFER => (u32_bytes(0), true),
        // The demuxer does not report encoder priming, so only PCM files have a table.
        P_PACKET_TABLE if g.cont == Cont::Av => return None,
        P_PACKET_TABLE => {
            let mut v = Vec::new();
            v.extend_from_slice(&(g.frame_count() as i64).to_ne_bytes());
            v.extend_from_slice(&0i32.to_ne_bytes());
            v.extend_from_slice(&0i32.to_ne_bytes());
            (v, false)
        }
        P_INFO_DICT => {
            let d = cf::dict_new();
            let set = |k: &str, v: &str| {
                let (kk, vv) = (cf::str_new(k), cf::str_new(v));
                cf::dict_set(d, kk, vv);
                cf::release(kk);
                cf::release(vv);
            };
            for (k, v) in &g.info {
                let key = match k.as_str() {
                    "title" => "title",
                    "artist" => "artist",
                    "album" => "album",
                    "genre" => "genre",
                    "date" | "year" => "year",
                    "track" => "track number",
                    "comment" => "comments",
                    "composer" => "composer",
                    "copyright" => "copyright",
                    _ => continue,
                };
                set(key, v);
            }
            let secs = g.frame_count() as f64 / g.fmt.rate.max(1.0);
            set("approximate duration in seconds", &format!("{secs:.3}"));
            (((d) as u64).to_ne_bytes().to_vec(), false)
        }
        P_DATA_FORMAT_NAME => (((cf::str_new(super::converter::format_name(g.fmt.format_id))) as u64).to_ne_bytes().to_vec(), false),
        _ => return None,
    })
}

pub unsafe extern "C" fn AudioFileGetPropertyInfo(h: u64, id: u32, size: *mut u32, writable: *mut u32) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    let mut g = lock(&f);
    match file_prop(&mut g, id) {
        Some((v, w)) => {
            if id == P_INFO_DICT || id == P_DATA_FORMAT_NAME {
                cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
            }
            if !size.is_null() {
                *size = v.len() as u32;
            }
            if !writable.is_null() {
                *writable = w as u32;
            }
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}
pub unsafe extern "C" fn AudioFileGetProperty(h: u64, id: u32, size: *mut u32, data: *mut u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    if size.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&f);
    match file_prop(&mut g, id) {
        Some((v, _)) => {
            if (*size as usize) < v.len() {
                if id == P_INFO_DICT || id == P_DATA_FORMAT_NAME {
                    cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
                }
                return AFILE_BAD_PROPERTY_SIZE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}
pub unsafe extern "C" fn AudioFileSetProperty(h: u64, id: u32, size: u32, data: *const u8) -> OSStatus {
    let Some(f) = get(h) else { return AFILE_NOT_OPEN };
    let mut g = lock(&f);
    match id {
        P_MAGIC_COOKIE => {
            if !data.is_null() {
                g.cookie = std::slice::from_raw_parts(data, size as usize).to_vec();
            }
            NO_ERR
        }
        // Sizes are written with every update, so deferring them has nothing left to change.
        P_DEFER => NO_ERR,
        _ => AFILE_UNSUPPORTED_PROPERTY,
    }
}

const G_READABLE: u32 = fourcc(b"afrf");
const G_WRITABLE: u32 = fourcc(b"afwf");
const G_TYPE_NAME: u32 = fourcc(b"ftnm");
const G_EXT_FOR_TYPE: u32 = fourcc(b"fext");
const G_ALL_EXT: u32 = fourcc(b"alxt");
const G_ALL_UTIS: u32 = fourcc(b"alut");
const G_ALL_MIME: u32 = fourcc(b"amim");
const G_AVAIL_FORMATS: u32 = fourcc(b"fmid");

fn ext_for(ty: u32) -> &'static [&'static str] {
    match ty {
        FT_WAVE => &["wav", "wave"],
        FT_AIFF => &["aif", "aiff"],
        FT_AIFC => &["aifc"],
        FT_CAF => &["caf"],
        FT_MP3 => &["mp3"],
        FT_AAC_ADTS => &["aac", "adts"],
        FT_M4A => &["m4a"],
        FT_MP4 => &["mp4"],
        FT_FLAC => &["flac"],
        FT_OGG => &["ogg", "opus"],
        _ => &[],
    }
}

fn readable_types() -> Vec<u32> {
    let mut v = vec![FT_WAVE, FT_AIFF, FT_CAF];
    if ff::fmt().is_some() {
        v.extend([FT_MP3, FT_AAC_ADTS, FT_M4A, FT_MP4, FT_FLAC, FT_OGG]);
    }
    v
}

fn global_prop(id: u32, spec: &[u8]) -> Option<Vec<u8>> {
    let sp_u32 = || spec.get(..4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
    let strs = |v: Vec<String>| -> Vec<u8> {
        let objs: Vec<CFTypeRef> = v.iter().map(|s| cf::str_new(s)).collect();
        let arr = cf::arr_new(&objs);
        for o in objs {
            cf::release(o);
        }
        (arr as u64).to_ne_bytes().to_vec()
    };
    Some(match id {
        G_READABLE => readable_types().iter().flat_map(|t| t.to_ne_bytes()).collect(),
        G_WRITABLE => [FT_WAVE, FT_AIFF, FT_CAF].iter().flat_map(|t| t.to_ne_bytes()).collect(),
        G_TYPE_NAME => {
            let t = sp_u32()?;
            let n = match t {
                FT_WAVE => "Waveform Audio",
                FT_AIFF => "AIFF",
                FT_AIFC => "AIFC",
                FT_CAF => "Core Audio Format",
                FT_MP3 => "MPEG Audio Layer 3",
                FT_AAC_ADTS => "AAC ADTS",
                FT_M4A => "MPEG-4 Audio",
                FT_MP4 => "MPEG-4",
                FT_FLAC => "FLAC",
                _ => return None,
            };
            (cf::str_new(n) as u64).to_ne_bytes().to_vec()
        }
        G_EXT_FOR_TYPE => strs(ext_for(sp_u32()?).iter().map(|s| s.to_string()).collect()),
        G_ALL_EXT => strs(readable_types().iter().flat_map(|t| ext_for(*t).iter().map(|s| s.to_string())).collect()),
        G_ALL_UTIS => strs(vec!["com.microsoft.waveform-audio".into(), "public.aiff-audio".into(), "com.apple.coreaudio-format".into(), "public.mp3".into(), "public.aac-audio".into(), "com.apple.m4a-audio".into()]),
        G_ALL_MIME => strs(vec!["audio/wav".into(), "audio/x-wav".into(), "audio/aiff".into(), "audio/x-caf".into(), "audio/mpeg".into(), "audio/aac".into(), "audio/mp4".into(), "audio/flac".into(), "audio/ogg".into()]),
        G_AVAIL_FORMATS => [F_LPCM].iter().flat_map(|t| t.to_ne_bytes()).collect(),
        _ => return None,
    })
}

pub unsafe extern "C" fn AudioFileGetGlobalInfoSize(id: u32, spec_size: u32, spec: *const u8, out: *mut u32) -> OSStatus {
    let s: &[u8] = if spec.is_null() { &[] } else { std::slice::from_raw_parts(spec, spec_size as usize) };
    match global_prop(id, s) {
        Some(v) => {
            if matches!(id, G_TYPE_NAME | G_EXT_FOR_TYPE | G_ALL_EXT | G_ALL_UTIS | G_ALL_MIME) {
                cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
            }
            if !out.is_null() {
                *out = v.len() as u32;
            }
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}
pub unsafe extern "C" fn AudioFileGetGlobalInfo(id: u32, spec_size: u32, spec: *const u8, size: *mut u32, data: *mut u8) -> OSStatus {
    if size.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let s: &[u8] = if spec.is_null() { &[] } else { std::slice::from_raw_parts(spec, spec_size as usize) };
    match global_prop(id, s) {
        Some(v) => {
            if (*size as usize) < v.len() {
                if matches!(id, G_TYPE_NAME | G_EXT_FOR_TYPE | G_ALL_EXT | G_ALL_UTIS | G_ALL_MIME) {
                    cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
                }
                return AFILE_BAD_PROPERTY_SIZE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}

// ---------------------------------------------------------------- ExtAudioFile

struct Ext {
    file: u64,
    own: bool,
    client: Option<Asbd>,
    conv: Option<Conv>,
    next_packet: u64,
    frames_read: i64,
    writing: bool,
    write_pos_packets: u64,
    eof: bool,
}

static EXTS: Mutex<Option<HashMap<u64, Arc<Mutex<Ext>>>>> = Mutex::new(None);
static NEXT_EXT: AtomicU64 = AtomicU64::new(0x4200_0000);

fn get_ext(h: u64) -> Option<Arc<Mutex<Ext>>> {
    lock(&EXTS).as_ref().and_then(|m| m.get(&h).cloned())
}
fn add_ext(e: Ext) -> u64 {
    let h = NEXT_EXT.fetch_add(0x10, Ordering::SeqCst);
    lock(&EXTS).get_or_insert_with(HashMap::new).insert(h, Arc::new(Mutex::new(e)));
    h
}

pub unsafe extern "C" fn ExtAudioFileOpenURL(url: CFTypeRef, out: *mut u64) -> OSStatus {
    let mut af = 0u64;
    let r = AudioFileOpenURL(url, 1, 0, &mut af);
    if r != 0 {
        return r;
    }
    *out = add_ext(Ext { file: af, own: true, client: None, conv: None, next_packet: 0, frames_read: 0, writing: false, write_pos_packets: 0, eof: false });
    NO_ERR
}
pub unsafe extern "C" fn ExtAudioFileWrapAudioFileID(af: u64, for_writing: u8, out: *mut u64) -> OSStatus {
    if get(af).is_none() || out.is_null() {
        return PARAM_ERR;
    }
    *out = add_ext(Ext { file: af, own: false, client: None, conv: None, next_packet: 0, frames_read: 0, writing: for_writing != 0, write_pos_packets: 0, eof: false });
    NO_ERR
}
pub unsafe extern "C" fn ExtAudioFileCreateWithURL(url: CFTypeRef, ty: u32, fmt: *const Asbd, _layout: *const u8, _flags: u32, out: *mut u64) -> OSStatus {
    let mut af = 0u64;
    let r = AudioFileCreateWithURL(url, ty, fmt, 0, &mut af);
    if r != 0 {
        return r;
    }
    *out = add_ext(Ext { file: af, own: true, client: None, conv: None, next_packet: 0, frames_read: 0, writing: true, write_pos_packets: 0, eof: false });
    NO_ERR
}
pub unsafe extern "C" fn ExtAudioFileDispose(h: u64) -> OSStatus {
    let e = lock(&EXTS).as_mut().and_then(|m| m.remove(&h));
    match e {
        Some(e) => {
            let g = lock(&e);
            if g.own {
                AudioFileClose(g.file);
            } else if let Some(f) = get(g.file) {
                let mut f = lock(&f);
                if f.writing {
                    f.write_header();
                }
            }
            NO_ERR
        }
        None => PARAM_ERR,
    }
}

const E_FILE_DATA_FORMAT: u32 = fourcc(b"ffmt");
const E_CLIENT_DATA_FORMAT: u32 = fourcc(b"cfmt");
const E_FILE_LENGTH_FRAMES: u32 = fourcc(b"#frm");
const E_AUDIO_FILE: u32 = fourcc(b"afil");
const E_FILE_MAX_PACKET: u32 = fourcc(b"fmxp");
const E_CLIENT_MAX_PACKET: u32 = fourcc(b"cmxp");
const E_FILE_LAYOUT: u32 = fourcc(b"fclo");
const E_CLIENT_LAYOUT: u32 = fourcc(b"cclo");

pub unsafe extern "C" fn ExtAudioFileSetProperty(h: u64, id: u32, size: u32, data: *const u8) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    let mut g = lock(&e);
    match id {
        E_CLIENT_DATA_FORMAT => {
            let Some(c) = read_struct::<Asbd>(data, size as usize) else { return PARAM_ERR };
            let Some(f) = get(g.file) else { return AFILE_NOT_OPEN };
            let fl = lock(&f);
            let conv = if g.writing { Conv::new(c, fl.fmt) } else { Conv::new(fl.fmt, c) };
            match conv {
                Ok(mut cv) => {
                    if !g.writing {
                        cv.cookie = fl.cookie.clone();
                    }
                    g.conv = Some(cv);
                    g.client = Some(c);
                    NO_ERR
                }
                Err(e) => e,
            }
        }
        // Channels are mapped by position: a layout is honoured when it describes as many
        // channels as the format it applies to.
        E_FILE_LAYOUT | E_CLIENT_LAYOUT => {
            if data.is_null() {
                return PARAM_ERR;
            }
            let Some(f) = get(g.file) else { return AFILE_NOT_OPEN };
            let file_fmt = lock(&f).fmt;
            let fmt = if id == E_CLIENT_LAYOUT { g.client.unwrap_or(file_fmt) } else { file_fmt };
            let layout = std::slice::from_raw_parts(data, size as usize);
            if super::converter::layout_channels(layout) == Some(fmt.channels) { NO_ERR } else { CONV_FORMAT_NOT_SUPPORTED }
        }
        _ => AFILE_UNSUPPORTED_PROPERTY,
    }
}

fn ext_prop(g: &Ext, id: u32) -> Option<(Vec<u8>, bool)> {
    let f = get(g.file)?;
    let fl = lock(&f);
    Some(match id {
        E_FILE_DATA_FORMAT => (bytes_of(&fl.fmt), false),
        E_CLIENT_DATA_FORMAT => (bytes_of(&g.client.unwrap_or(fl.fmt)), true),
        E_FILE_LENGTH_FRAMES => ((fl.frame_count() as i64).to_ne_bytes().to_vec(), false),
        E_AUDIO_FILE => (g.file.to_ne_bytes().to_vec(), false),
        E_FILE_MAX_PACKET | E_CLIENT_MAX_PACKET => (u32_bytes(fl.fmt.bytes_per_packet.max(8192)), false),
        _ => return None,
    })
}

pub unsafe extern "C" fn ExtAudioFileGetPropertyInfo(h: u64, id: u32, size: *mut u32, writable: *mut u32) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    let g = lock(&e);
    match ext_prop(&g, id) {
        Some((v, w)) => {
            if !size.is_null() {
                *size = v.len() as u32;
            }
            if !writable.is_null() {
                *writable = w as u32;
            }
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}
pub unsafe extern "C" fn ExtAudioFileGetProperty(h: u64, id: u32, size: *mut u32, data: *mut u8) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    if size.is_null() || data.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&e);
    match ext_prop(&g, id) {
        Some((v, _)) => {
            if (*size as usize) < v.len() {
                return AFILE_BAD_PROPERTY_SIZE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        None => AFILE_UNSUPPORTED_PROPERTY,
    }
}

pub unsafe extern "C" fn ExtAudioFileRead(h: u64, io_frames: *mut u32, abl: *mut AudioBufferList) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    if io_frames.is_null() || abl.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&e);
    let Some(f) = get(g.file) else { return AFILE_NOT_OPEN };
    if g.conv.is_none() {
        // no client format: hand back the file's own PCM format
        let fmt = lock(&f).fmt;
        match Conv::new(fmt, fmt) {
            Ok(c) => {
                g.conv = Some(c);
                g.client = Some(fmt);
            }
            Err(e) => return e,
        }
    }
    let want = *io_frames as usize;
    let g = &mut *g;
    while g.conv.as_ref().map(|c| c.available_frames()).unwrap_or(0) < want && !g.eof {
        let (bytes, descs, pcm) = {
            let mut fl = lock(&f);
            let pcm = fl.fmt.format_id == F_LPCM;
            let (b, d) = fl.read_packets(g.next_packet, if pcm { 4096 } else { 8 }, 1 << 20);
            (b, d, pcm)
        };
        if descs.is_empty() {
            g.eof = true;
            break;
        }
        g.next_packet += descs.len() as u64;
        let buf = AudioBuffer { channels: 1, size: bytes.len() as u32, data: bytes.as_ptr() as *mut u8 };
        let pk: Vec<(usize, usize)> = if pcm { Vec::new() } else { descs.iter().map(|d| (d.start_offset as usize, d.data_byte_size as usize)).collect() };
        let frames = if pcm { descs.len() } else { 0 };
        if let Some(c) = g.conv.as_mut() {
            c.feed(&[buf], frames, &pk);
        }
    }
    let bufs = AudioBufferList::buffers(abl);
    let n = g.conv.as_mut().map(|c| c.emit(want, bufs)).unwrap_or(0);
    g.frames_read += n as i64;
    *io_frames = n as u32;
    NO_ERR
}

pub unsafe extern "C" fn ExtAudioFileSeek(h: u64, frame: i64) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    let mut g = lock(&e);
    let Some(f) = get(g.file) else { return AFILE_NOT_OPEN };
    let fpp = lock(&f).fmt.frames_per_packet.max(1) as i64;
    g.next_packet = (frame.max(0) / fpp) as u64;
    g.frames_read = frame.max(0);
    g.eof = false;
    if let Some(c) = g.conv.as_mut() {
        c.reset();
    }
    NO_ERR
}
pub unsafe extern "C" fn ExtAudioFileTell(h: u64, out: *mut i64) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    if out.is_null() {
        return PARAM_ERR;
    }
    *out = lock(&e).frames_read;
    NO_ERR
}

pub unsafe extern "C" fn ExtAudioFileWrite(h: u64, frames: u32, abl: *const AudioBufferList) -> OSStatus {
    let Some(e) = get_ext(h) else { return PARAM_ERR };
    if abl.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&e);
    let Some(f) = get(g.file) else { return AFILE_NOT_OPEN };
    if !g.writing {
        return AFILE_PERMISSIONS;
    }
    if g.conv.is_none() {
        let fmt = lock(&f).fmt;
        match Conv::new(fmt, fmt) {
            Ok(c) => g.conv = Some(c),
            Err(e) => return e,
        }
    }
    let bufs = AudioBufferList::buffers(abl);
    let g = &mut *g;
    let (out, fmt) = {
        let c = g.conv.as_mut().unwrap();
        c.feed(bufs, frames as usize, &[]);
        let n = c.available_frames();
        let fb = c.dst.bytes_per_frame.max(1) as usize;
        let mut data = vec![0u8; n * fb];
        let mut ob = [AudioBuffer { channels: c.dst.channels, size: data.len() as u32, data: data.as_mut_ptr() }];
        let got = c.emit(n, &mut ob);
        data.truncate(got * fb);
        (data, c.dst)
    };
    let mut fl = lock(&f);
    let bpp = fmt.bytes_per_packet.max(1) as u64;
    let ok = write_bytes(&mut fl, g.write_pos_packets * bpp, &out);
    g.write_pos_packets += out.len() as u64 / bpp;
    g.frames_read = g.write_pos_packets as i64;
    if ok { NO_ERR } else { AFILE_PERMISSIONS }
}
pub unsafe extern "C" fn ExtAudioFileWriteAsync(h: u64, frames: u32, abl: *const AudioBufferList) -> OSStatus {
    if abl.is_null() && frames == 0 {
        return NO_ERR;
    }
    ExtAudioFileWrite(h, frames, abl)
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioFileOpenURL", AudioFileOpenURL as *const ()),
        ("_AudioFileOpenWithCallbacks", AudioFileOpenWithCallbacks as *const ()),
        ("_AudioFileCreateWithURL", AudioFileCreateWithURL as *const ()),
        ("_AudioFileInitializeWithCallbacks", AudioFileInitializeWithCallbacks as *const ()),
        ("_AudioFileClose", AudioFileClose as *const ()),
        ("_AudioFileOptimize", AudioFileOptimize as *const ()),
        ("_AudioFileReadPacketData", AudioFileReadPacketData as *const ()),
        ("_AudioFileReadPackets", AudioFileReadPackets as *const ()),
        ("_AudioFileReadBytes", AudioFileReadBytes as *const ()),
        ("_AudioFileWriteBytes", AudioFileWriteBytes as *const ()),
        ("_AudioFileWritePackets", AudioFileWritePackets as *const ()),
        ("_AudioFileGetPropertyInfo", AudioFileGetPropertyInfo as *const ()),
        ("_AudioFileGetProperty", AudioFileGetProperty as *const ()),
        ("_AudioFileSetProperty", AudioFileSetProperty as *const ()),
        ("_AudioFileGetGlobalInfoSize", AudioFileGetGlobalInfoSize as *const ()),
        ("_AudioFileGetGlobalInfo", AudioFileGetGlobalInfo as *const ()),
        ("_ExtAudioFileOpenURL", ExtAudioFileOpenURL as *const ()),
        ("_ExtAudioFileWrapAudioFileID", ExtAudioFileWrapAudioFileID as *const ()),
        ("_ExtAudioFileCreateWithURL", ExtAudioFileCreateWithURL as *const ()),
        ("_ExtAudioFileDispose", ExtAudioFileDispose as *const ()),
        ("_ExtAudioFileSetProperty", ExtAudioFileSetProperty as *const ()),
        ("_ExtAudioFileGetPropertyInfo", ExtAudioFileGetPropertyInfo as *const ()),
        ("_ExtAudioFileGetProperty", ExtAudioFileGetProperty as *const ()),
        ("_ExtAudioFileRead", ExtAudioFileRead as *const ()),
        ("_ExtAudioFileSeek", ExtAudioFileSeek as *const ()),
        ("_ExtAudioFileTell", ExtAudioFileTell as *const ()),
        ("_ExtAudioFileWrite", ExtAudioFileWrite as *const ()),
        ("_ExtAudioFileWriteAsync", ExtAudioFileWriteAsync as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> String {
        let d = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        format!("{d}/obuntu-av-{}-{name}", std::process::id())
    }

    #[test]
    fn wav_write_read_round_trip() {
        let path = tmp("rt.wav");
        let url = cf::url_from_path(&path);
        // 1 s of 440 Hz, int16 stereo, written through ExtAudioFile with a float client format
        let file_fmt = Asbd::pcm_s16(44100.0, 2, true);
        let client = Asbd::pcm_f32(44100.0, 2, true);
        let mut ext = 0u64;
        unsafe {
            assert_eq!(ExtAudioFileCreateWithURL(url, FT_WAVE, &file_fmt, std::ptr::null(), 0, &mut ext), 0);
            assert_eq!(ExtAudioFileSetProperty(ext, E_CLIENT_DATA_FORMAT, 40, &client as *const Asbd as *const u8), 0);
            let n = 44100usize;
            let samples: Vec<f32> = (0..n).flat_map(|i| {
                let v = (i as f64 * 440.0 * 2.0 * std::f64::consts::PI / 44100.0).sin() as f32 * 0.5;
                [v, -v]
            }).collect();
            let mut abl = OwnedAbl::new(1, 2, n * 8);
            let b = AudioBufferList::buffers(abl.as_ptr());
            std::ptr::copy_nonoverlapping(samples.as_ptr(), b[0].data as *mut f32, n * 2);
            b[0].size = (n * 8) as u32;
            assert_eq!(ExtAudioFileWrite(ext, n as u32, abl.as_ptr()), 0);
            assert_eq!(ExtAudioFileDispose(ext), 0);
        }
        // the file is a plain WAV
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(bytes.len(), 44 + 44100 * 4);
        // read back through ExtAudioFile as float
        let mut ext = 0u64;
        unsafe {
            assert_eq!(ExtAudioFileOpenURL(url, &mut ext), 0);
            let mut ff = Asbd::default();
            let mut sz = 40u32;
            assert_eq!(ExtAudioFileGetProperty(ext, E_FILE_DATA_FORMAT, &mut sz, &mut ff as *mut Asbd as *mut u8), 0);
            assert_eq!((ff.rate, ff.channels, ff.bits, ff.format_id), (44100.0, 2, 16, F_LPCM));
            let mut len = 0i64;
            let mut sz = 8u32;
            assert_eq!(ExtAudioFileGetProperty(ext, E_FILE_LENGTH_FRAMES, &mut sz, &mut len as *mut i64 as *mut u8), 0);
            assert_eq!(len, 44100);
            assert_eq!(ExtAudioFileSetProperty(ext, E_CLIENT_DATA_FORMAT, 40, &client as *const Asbd as *const u8), 0);
            let mut got = Vec::new();
            loop {
                let mut abl = OwnedAbl::new(1, 2, 4096 * 8);
                let mut n = 4096u32;
                assert_eq!(ExtAudioFileRead(ext, &mut n, abl.as_ptr()), 0);
                if n == 0 {
                    break;
                }
                let b = AudioBufferList::buffers(abl.as_ptr());
                got.extend_from_slice(std::slice::from_raw_parts(b[0].data as *const f32, n as usize * 2));
            }
            assert_eq!(got.len(), 44100 * 2);
            for i in (0..44100).step_by(997) {
                let want = (i as f64 * 440.0 * 2.0 * std::f64::consts::PI / 44100.0).sin() as f32 * 0.5;
                assert!((got[i * 2] - want).abs() < 2e-4, "sample {i}: {} vs {}", got[i * 2], want);
                assert!((got[i * 2 + 1] + want).abs() < 2e-4);
            }
            // seek and re-read
            assert_eq!(ExtAudioFileSeek(ext, 22050), 0);
            let mut abl = OwnedAbl::new(1, 2, 100 * 8);
            let mut n = 100u32;
            assert_eq!(ExtAudioFileRead(ext, &mut n, abl.as_ptr()), 0);
            let b = AudioBufferList::buffers(abl.as_ptr());
            let first = *(b[0].data as *const f32);
            assert!((first - got[22050 * 2]).abs() < 1e-6);
            ExtAudioFileDispose(ext);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn caf_and_aiff_round_trip_with_audiofile_api() {
        for (ty, name) in [(FT_CAF, "rt.caf"), (FT_AIFF, "rt.aiff")] {
            let path = tmp(name);
            let url = cf::url_from_path(&path);
            let fmt = Asbd::pcm_s16(22050.0, 1, true);
            let mut af = 0u64;
            unsafe {
                assert_eq!(AudioFileCreateWithURL(url, ty, &fmt, 0, &mut af), 0, "{name}");
                let data: Vec<i16> = (0..1000).map(|i| (i * 7) as i16).collect();
                let mut np = 1000u32;
                assert_eq!(AudioFileWritePackets(af, 0, 2000, std::ptr::null(), 0, &mut np, data.as_ptr() as *const u8), 0);
                assert_eq!(np, 1000);
                assert_eq!(AudioFileClose(af), 0);
                let mut af = 0u64;
                assert_eq!(AudioFileOpenURL(url, 1, 0, &mut af), 0, "{name}");
                let mut got = Asbd::default();
                let mut sz = 40u32;
                assert_eq!(AudioFileGetProperty(af, P_DATA_FORMAT, &mut sz, &mut got as *mut Asbd as *mut u8), 0);
                assert_eq!((got.rate, got.channels, got.bits), (22050.0, 1, 16), "{name}");
                let mut pc = 0u64;
                let mut sz = 8u32;
                assert_eq!(AudioFileGetProperty(af, P_PACKET_COUNT, &mut sz, &mut pc as *mut u64 as *mut u8), 0);
                assert_eq!(pc, 1000, "{name}");
                let mut out = vec![0i16; 1000];
                let mut nb = 2000u32;
                let mut np = 1000u32;
                assert_eq!(AudioFileReadPacketData(af, 0, &mut nb, std::ptr::null_mut(), 0, &mut np, out.as_mut_ptr() as *mut u8), 0);
                assert_eq!(np, 1000);
                assert_eq!(out, data, "{name}");
                AudioFileClose(af);
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn f80_round_trip() {
        for r in [8000.0, 22050.0, 44100.0, 48000.0, 96000.0] {
            assert_eq!(f80_to_f64(&f64_to_f80(r)), r);
        }
    }
}

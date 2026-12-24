//! Just enough of SPA pods (PipeWire's parameter format): a builder for fixed formats and a
//! reader for objects, written from the public pod layout (u32 size, u32 type, body, pad to 8).

pub const T_BOOL: u32 = 2;
pub const T_ID: u32 = 3;
pub const T_INT: u32 = 4;
pub const T_LONG: u32 = 5;
pub const T_FLOAT: u32 = 6;
pub const T_DOUBLE: u32 = 7;
pub const T_RECT: u32 = 10;
pub const T_FRACTION: u32 = 11;
pub const T_ARRAY: u32 = 13;
pub const T_OBJECT: u32 = 15;
pub const T_CHOICE: u32 = 19;

pub const OBJ_PROPS: u32 = 0x40002;
pub const OBJ_FORMAT: u32 = 0x40003;
pub const OBJ_PARAM_BUFFERS: u32 = 0x40004;
pub const PARAM_ENUM_FORMAT: u32 = 3;
pub const PARAM_FORMAT: u32 = 4;
pub const PARAM_BUFFERS: u32 = 5;
pub const PARAM_PROPS: u32 = 2;

pub const CHOICE_NONE: u32 = 0;
pub const CHOICE_RANGE: u32 = 1;
pub const CHOICE_ENUM: u32 = 3;

pub const FORMAT_MEDIA_TYPE: u32 = 1;
pub const FORMAT_MEDIA_SUBTYPE: u32 = 2;
pub const MEDIA_AUDIO: u32 = 1;
pub const MEDIA_VIDEO: u32 = 2;
pub const SUBTYPE_RAW: u32 = 1;
pub const AUDIO_FORMAT: u32 = 0x10001;
pub const AUDIO_RATE: u32 = 0x10003;
pub const AUDIO_CHANNELS: u32 = 0x10004;
pub const AUDIO_POSITION: u32 = 0x10005;
pub const VIDEO_FORMAT: u32 = 0x20001;
pub const VIDEO_SIZE: u32 = 0x20003;
pub const VIDEO_FRAMERATE: u32 = 0x20004;
pub const VIDEO_MAX_FRAMERATE: u32 = 0x20005;

pub const PROP_VOLUME: u32 = 0x10003;
pub const PROP_MUTE: u32 = 0x10004;
pub const PROP_CHANNEL_VOLUMES: u32 = 0x10008;

pub const AF_S16: u32 = 259;
pub const AF_S32: u32 = 267;
pub const AF_F32: u32 = 283;
pub const AF_F64: u32 = 285;
pub const AF_S24_32: u32 = 263;
pub const AF_S24: u32 = 271;

pub const VF_BGRA: u32 = 12;
pub const VF_BGRX: u32 = 8;
pub const VF_RGBA: u32 = 11;
pub const VF_RGBX: u32 = 7;
pub const VF_NV12: u32 = 23;
pub const VF_I420: u32 = 2;
pub const VF_YUY2: u32 = 4;

fn pad(n: usize) -> usize {
    (8 - (n & 7)) & 7
}

#[derive(Default)]
pub struct Pod {
    pub buf: Vec<u8>,
}

impl Pod {
    pub fn new() -> Pod {
        Pod { buf: Vec::new() }
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_ne_bytes());
    }
    fn align(&mut self) {
        let p = pad(self.buf.len());
        self.buf.extend(std::iter::repeat(0u8).take(p));
    }
    /// A scalar pod: size, type, value, padding.
    fn scalar(&mut self, ty: u32, body: &[u8]) {
        self.u32(body.len() as u32);
        self.u32(ty);
        self.buf.extend_from_slice(body);
        self.align();
    }
    pub fn int(&mut self, v: i32) {
        self.scalar(T_INT, &v.to_ne_bytes());
    }
    pub fn id(&mut self, v: u32) {
        self.scalar(T_ID, &v.to_ne_bytes());
    }
    pub fn float(&mut self, v: f32) {
        self.scalar(T_FLOAT, &v.to_ne_bytes());
    }
    pub fn boolean(&mut self, v: bool) {
        self.scalar(T_BOOL, &(v as u32).to_ne_bytes());
    }
    pub fn rect(&mut self, w: u32, h: u32) {
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&w.to_ne_bytes());
        b[4..].copy_from_slice(&h.to_ne_bytes());
        self.scalar(T_RECT, &b);
    }
    pub fn fraction(&mut self, num: u32, denom: u32) {
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&num.to_ne_bytes());
        b[4..].copy_from_slice(&denom.to_ne_bytes());
        self.scalar(T_FRACTION, &b);
    }
    /// Array of fixed-size children (all of `child_ty`, each `child_size` bytes).
    pub fn array(&mut self, child_ty: u32, child_size: u32, elems: &[Vec<u8>]) {
        let body = 8 + elems.len() * child_size as usize;
        self.u32(body as u32);
        self.u32(T_ARRAY);
        self.u32(child_size);
        self.u32(child_ty);
        for e in elems {
            self.buf.extend_from_slice(e);
        }
        self.align();
    }
    pub fn id_array(&mut self, ids: &[u32]) {
        let v: Vec<Vec<u8>> = ids.iter().map(|i| i.to_ne_bytes().to_vec()).collect();
        self.array(T_ID, 4, &v);
    }
    pub fn float_array(&mut self, vals: &[f32]) {
        let v: Vec<Vec<u8>> = vals.iter().map(|i| i.to_ne_bytes().to_vec()).collect();
        self.array(T_FLOAT, 4, &v);
    }
    /// Choice: `kind`, then `values` (the first is the default), each of `child_ty`/`child_size`.
    pub fn choice(&mut self, kind: u32, child_ty: u32, child_size: u32, values: &[Vec<u8>]) {
        let body = 8 + 8 + values.len() * child_size as usize;
        self.u32(body as u32);
        self.u32(T_CHOICE);
        self.u32(kind);
        self.u32(0);
        self.u32(child_size);
        self.u32(child_ty);
        for v in values {
            self.buf.extend_from_slice(v);
        }
        self.align();
    }
    /// An object pod: build its properties inside `f`.
    pub fn object(&mut self, ty: u32, id: u32, f: impl FnOnce(&mut Pod)) {
        let mut inner = Pod::new();
        f(&mut inner);
        self.u32((8 + inner.buf.len()) as u32);
        self.u32(T_OBJECT);
        self.u32(ty);
        self.u32(id);
        self.buf.extend_from_slice(&inner.buf);
        self.align();
    }
    /// Property key + flags; the caller writes the value pod next.
    pub fn key(&mut self, key: u32) {
        self.u32(key);
        self.u32(0);
    }
}

/// Raw-audio format object, fixed values (EnumFormat when `id` is PARAM_ENUM_FORMAT).
pub fn audio_format(id: u32, afmt: u32, rate: u32, channels: u32, positions: &[u32]) -> Vec<u8> {
    let mut p = Pod::new();
    p.object(OBJ_FORMAT, id, |o| {
        o.key(FORMAT_MEDIA_TYPE);
        o.id(MEDIA_AUDIO);
        o.key(FORMAT_MEDIA_SUBTYPE);
        o.id(SUBTYPE_RAW);
        o.key(AUDIO_FORMAT);
        o.id(afmt);
        o.key(AUDIO_RATE);
        o.int(rate as i32);
        o.key(AUDIO_CHANNELS);
        o.int(channels as i32);
        if !positions.is_empty() {
            o.key(AUDIO_POSITION);
            o.id_array(positions);
        }
    });
    p.buf
}

/// Raw-video EnumFormat offering several pixel formats and a size/framerate range.
pub fn video_enum_format(formats: &[u32], def_w: u32, def_h: u32, fps: u32, max_w: u32, max_h: u32) -> Vec<u8> {
    let mut p = Pod::new();
    p.object(OBJ_FORMAT, PARAM_ENUM_FORMAT, |o| {
        o.key(FORMAT_MEDIA_TYPE);
        o.id(MEDIA_VIDEO);
        o.key(FORMAT_MEDIA_SUBTYPE);
        o.id(SUBTYPE_RAW);
        o.key(VIDEO_FORMAT);
        // The first is only the one liked best; what can be had comes after it, so it is there twice.
        let vals: Vec<Vec<u8>> = formats.first().into_iter().chain(formats).map(|f| f.to_ne_bytes().to_vec()).collect();
        o.choice(CHOICE_ENUM, T_ID, 4, &vals);
        o.key(VIDEO_SIZE);
        let rect = |w: u32, h: u32| {
            let mut b = Vec::new();
            b.extend_from_slice(&w.to_ne_bytes());
            b.extend_from_slice(&h.to_ne_bytes());
            b
        };
        o.choice(CHOICE_RANGE, T_RECT, 8, &[rect(def_w, def_h), rect(1, 1), rect(max_w, max_h)]);
        o.key(VIDEO_FRAMERATE);
        let fr = |n: u32, d: u32| {
            let mut b = Vec::new();
            b.extend_from_slice(&n.to_ne_bytes());
            b.extend_from_slice(&d.to_ne_bytes());
            b
        };
        o.choice(CHOICE_RANGE, T_FRACTION, 8, &[fr(fps.max(1), 1), fr(0, 1), fr(240, 1)]);
    });
    p.buf
}

/// The one kind of picture a screen has.
#[cfg(any(test, feature = "testing"))]
pub fn screen_format(format: u32, w: u32, h: u32) -> Vec<u8> {
    let mut p = Pod::new();
    p.object(OBJ_FORMAT, PARAM_ENUM_FORMAT, |o| {
        for (key, v) in [(FORMAT_MEDIA_TYPE, MEDIA_VIDEO), (FORMAT_MEDIA_SUBTYPE, SUBTYPE_RAW), (VIDEO_FORMAT, format)] {
            o.key(key);
            o.id(v);
        }
        o.key(VIDEO_SIZE);
        o.rect(w, h);
        o.key(VIDEO_FRAMERATE);
        o.fraction(0, 1);
    });
    p.buf
}

/// How a stream's buffers are to be: one block of memory each.
#[cfg(any(test, feature = "testing"))]
pub fn buffers(size: u32, row: u32) -> Vec<u8> {
    let mut p = Pod::new();
    p.object(OBJ_PARAM_BUFFERS, PARAM_BUFFERS, |o| {
        for (key, v) in [(1, 4), (2, 1), (3, size), (4, row)] {
            o.key(key);
            o.int(v as i32);
        }
    });
    p.buf
}

/// Props object carrying `channelVolumes` (and `mute` when given).
pub fn props_volume(volumes: &[f32], mute: Option<bool>) -> Vec<u8> {
    let mut p = Pod::new();
    p.object(OBJ_PROPS, PARAM_PROPS, |o| {
        if !volumes.is_empty() {
            o.key(PROP_CHANNEL_VOLUMES);
            o.float_array(volumes);
        }
        if let Some(m) = mute {
            o.key(PROP_MUTE);
            o.boolean(m);
        }
    });
    p.buf
}

/// A value read out of a pod.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Bool(bool),
    Id(u32),
    Int(i32),
    Long(i64),
    Float(f32),
    Rect(u32, u32),
    Fraction(u32, u32),
    Array(Vec<Val>),
    Other(u32),
}

fn rd32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4).map(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]))
}

/// Decode one pod at `off`; returns the value and the offset after it (padded).
pub fn read_val(b: &[u8], off: usize) -> Option<(Val, usize)> {
    let size = rd32(b, off)? as usize;
    let ty = rd32(b, off + 4)?;
    let body = off + 8;
    if body + size > b.len() {
        return None;
    }
    let next = body + size + pad(size);
    let v = match ty {
        T_BOOL => Val::Bool(rd32(b, body)? != 0),
        T_ID => Val::Id(rd32(b, body)?),
        T_INT => Val::Int(rd32(b, body)? as i32),
        T_LONG => Val::Long(i64::from_ne_bytes(b.get(body..body + 8)?.try_into().ok()?)),
        T_FLOAT => Val::Float(f32::from_bits(rd32(b, body)?)),
        T_RECT => Val::Rect(rd32(b, body)?, rd32(b, body + 4)?),
        T_FRACTION => Val::Fraction(rd32(b, body)?, rd32(b, body + 4)?),
        T_ARRAY => {
            let csize = rd32(b, body)? as usize;
            let cty = rd32(b, body + 4)?;
            let mut out = Vec::new();
            let mut p = body + 8;
            while csize > 0 && p + csize <= body + size {
                let mut tmp = Vec::new();
                tmp.extend_from_slice(&(csize as u32).to_ne_bytes());
                tmp.extend_from_slice(&cty.to_ne_bytes());
                tmp.extend_from_slice(&b[p..p + csize]);
                tmp.extend(std::iter::repeat(0u8).take(pad(csize)));
                if let Some((v, _)) = read_val(&tmp, 0) {
                    out.push(v);
                }
                p += csize;
            }
            Val::Array(out)
        }
        // Choice: report the default (first) value.
        T_CHOICE => {
            let csize = rd32(b, body + 8)? as usize;
            let cty = rd32(b, body + 12)?;
            let p = body + 16;
            if csize == 0 || p + csize > body + size {
                Val::Other(ty)
            } else {
                let mut tmp = Vec::new();
                tmp.extend_from_slice(&(csize as u32).to_ne_bytes());
                tmp.extend_from_slice(&cty.to_ne_bytes());
                tmp.extend_from_slice(&b[p..p + csize]);
                tmp.extend(std::iter::repeat(0u8).take(pad(csize)));
                read_val(&tmp, 0).map(|(v, _)| v).unwrap_or(Val::Other(ty))
            }
        }
        other => Val::Other(other),
    };
    Some((v, next))
}

/// Properties of an object pod: (key, value).
pub fn read_object(b: &[u8]) -> Option<(u32, u32, Vec<(u32, Val)>)> {
    let size = rd32(b, 0)? as usize;
    if rd32(b, 4)? != T_OBJECT || 8 + size > b.len() {
        return None;
    }
    let oty = rd32(b, 8)?;
    let oid = rd32(b, 12)?;
    let mut props = Vec::new();
    let mut p = 16;
    let end = 8 + size;
    while p + 8 <= end {
        let key = rd32(b, p)?;
        let Some((v, n)) = read_val(b, p + 8) else { break };
        props.push((key, v));
        p = n;
    }
    Some((oty, oid, props))
}

/// Read a pod from a raw pointer (header gives the length).
///
/// # Safety
/// `p` must point at a valid pod.
pub unsafe fn bytes_at<'a>(p: *const u8) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    let size = (p as *const u32).read_unaligned() as usize;
    std::slice::from_raw_parts(p, 8 + size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_format_round_trips() {
        let b = audio_format(PARAM_FORMAT, AF_F32, 48000, 2, &[3, 4]);
        assert_eq!(b.len() % 8, 0);
        let (ty, id, props) = read_object(&b).unwrap();
        assert_eq!((ty, id), (OBJ_FORMAT, PARAM_FORMAT));
        let get = |k| props.iter().find(|(kk, _)| *kk == k).map(|(_, v)| v.clone());
        assert_eq!(get(AUDIO_FORMAT), Some(Val::Id(AF_F32)));
        assert_eq!(get(AUDIO_RATE), Some(Val::Int(48000)));
        assert_eq!(get(AUDIO_CHANNELS), Some(Val::Int(2)));
        assert_eq!(get(AUDIO_POSITION), Some(Val::Array(vec![Val::Id(3), Val::Id(4)])));
    }

    #[test]
    fn video_choice_default() {
        let b = video_enum_format(&[VF_BGRA, VF_BGRX], 1280, 720, 30, 3840, 2160);
        let (_, _, props) = read_object(&b).unwrap();
        let get = |k| props.iter().find(|(kk, _)| *kk == k).map(|(_, v)| v.clone());
        assert_eq!(get(VIDEO_FORMAT), Some(Val::Id(VF_BGRA)));
        assert_eq!(get(VIDEO_SIZE), Some(Val::Rect(1280, 720)));
        let (_, _, places) = object_value_offsets(&b).unwrap();
        let offered = alternatives(&b, places.iter().find(|p| p.0 == VIDEO_FORMAT).unwrap().1);
        assert_eq!(offered[1..], [Val::Id(VF_BGRA), Val::Id(VF_BGRX)]);
    }

    #[test]
    fn volume_props() {
        let b = props_volume(&[0.5, 0.5], Some(true));
        let (_, _, props) = read_object(&b).unwrap();
        assert!(props.contains(&(PROP_MUTE, Val::Bool(true))));
        assert!(props.contains(&(PROP_CHANNEL_VOLUMES, Val::Array(vec![Val::Float(0.5), Val::Float(0.5)]))));
    }
}

/// Offsets of each property's value pod inside an object pod.
pub fn object_value_offsets(b: &[u8]) -> Option<(u32, u32, Vec<(u32, usize)>)> {
    let size = rd32(b, 0)? as usize;
    if rd32(b, 4)? != T_OBJECT || 8 + size > b.len() {
        return None;
    }
    let (oty, oid) = (rd32(b, 8)?, rd32(b, 12)?);
    let mut props = Vec::new();
    let mut p = 16;
    let end = 8 + size;
    while p + 8 <= end {
        let key = rd32(b, p)?;
        let Some((_, n)) = read_val(b, p + 8) else { break };
        props.push((key, p + 8));
        p = n;
    }
    Some((oty, oid, props))
}

/// Every alternative a property offers: a plain value gives one, an enum/range/step choice
/// gives its default first and then the remaining values (range: default, min, max).
pub fn alternatives(b: &[u8], off: usize) -> Vec<Val> {
    let (Some(size), Some(ty)) = (rd32(b, off), rd32(b, off + 4)) else { return Vec::new() };
    let body = off + 8;
    if ty != T_CHOICE {
        return read_val(b, off).map(|(v, _)| vec![v]).unwrap_or_default();
    }
    let size = size as usize;
    let (Some(csize), Some(cty)) = (rd32(b, body + 8), rd32(b, body + 12)) else { return Vec::new() };
    let csize = csize as usize;
    let mut out = Vec::new();
    if csize == 0 {
        return out;
    }
    let mut p = body + 16;
    while p + csize <= body + size {
        let mut tmp = Vec::new();
        tmp.extend_from_slice(&(csize as u32).to_ne_bytes());
        tmp.extend_from_slice(&cty.to_ne_bytes());
        tmp.extend_from_slice(&b[p..p + csize]);
        tmp.extend(std::iter::repeat(0u8).take(pad(csize)));
        if let Some((v, _)) = read_val(&tmp, 0) {
            out.push(v);
        }
        p += csize;
    }
    out
}

/// Kind of the choice at `off` (CHOICE_NONE for a plain value).
pub fn choice_kind(b: &[u8], off: usize) -> u32 {
    if rd32(b, off + 4) == Some(T_CHOICE) { rd32(b, off + 8).unwrap_or(0) } else { CHOICE_NONE }
}

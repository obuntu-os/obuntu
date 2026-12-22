//! Minimal session-bus client: AUTH EXTERNAL, little-endian messages, SCM_RIGHTS.
//! Used for Secret Service (keychain) and logind inhibitors (keep awake).

use std::io::Error;
use std::os::unix::io::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

const AF_UNIX: i32 = 1;
const SOL_SOCKET: i32 = 1;
const SO_RCVTIMEO: i32 = 20;
const SO_SNDTIMEO: i32 = 21;
const SCM_RIGHTS: i32 = 1;
const MSG_NOSIGNAL: i32 = 0x4000;
const MSG_CMSG_CLOEXEC: i32 = 0x40000000;

extern "C" {
    fn send(fd: i32, buf: *const u8, len: usize, flags: i32) -> isize;
    fn recv(fd: i32, buf: *mut u8, len: usize, flags: i32) -> isize;
    fn recvmsg(fd: i32, msg: *mut MsgHdr, flags: i32) -> isize;
    fn close(fd: i32) -> i32;
    fn setsockopt(fd: i32, level: i32, name: i32, val: *const u8, len: u32) -> i32;
    fn getuid() -> u32;
    fn __errno_location() -> *mut i32;
}

#[repr(C)]
struct IoVec {
    base: *mut u8,
    len: usize,
}
#[repr(C)]
struct MsgHdr {
    name: *mut u8,
    namelen: u32,
    iov: *mut IoVec,
    iovlen: usize,
    control: *mut u8,
    controllen: usize,
    flags: i32,
}
#[repr(C)]
struct TimeVal {
    sec: i64,
    usec: i64,
}

fn errno() -> i32 {
    unsafe { *__errno_location() }
}

#[derive(Debug)]
pub enum Val {
    Str(String),
    Path(String),
    Bytes(Vec<u8>),
    Bool(bool),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    Variant(Box<Val>),
    Array(Vec<Val>),
    Struct(Vec<Val>),
    Fd(i32),
}

impl Val {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) | Val::Path(s) => Some(s),
            Val::Variant(v) => v.as_str(),
            _ => None,
        }
    }
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Val::Bytes(b) => Some(b),
            Val::Variant(v) => v.as_bytes(),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Val]> {
        match self {
            Val::Array(a) => Some(a),
            Val::Variant(v) => v.as_array(),
            _ => None,
        }
    }
    pub fn as_struct(&self) -> Option<&[Val]> {
        match self {
            Val::Struct(s) => Some(s),
            Val::Variant(v) => v.as_struct(),
            _ => None,
        }
    }
    pub fn dict_ss(&self) -> Vec<(String, String)> {
        let Some(arr) = self.as_array() else { return Vec::new() };
        arr.iter()
            .filter_map(|e| {
                let s = e.as_struct()?;
                Some((s.first()?.as_str()?.to_string(), s.get(1)?.as_str()?.to_string()))
            })
            .collect()
    }
}

impl Drop for Val {
    fn drop(&mut self) {
        if let Val::Fd(fd) = self {
            if *fd >= 0 {
                unsafe { close(*fd) };
                *fd = -1;
            }
        }
    }
}

/// Take a file descriptor out of a value so dropping the reply will not close it.
pub fn take_fd(v: &mut Val) -> Option<i32> {
    match v {
        Val::Fd(fd) if *fd >= 0 => {
            let f = *fd;
            *fd = -1;
            Some(f)
        }
        Val::Variant(inner) => take_fd(inner),
        Val::Array(a) | Val::Struct(a) => a.iter_mut().find_map(take_fd),
        _ => None,
    }
}

pub struct Body {
    buf: Vec<u8>,
}
impl Body {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }
    pub fn pad(&mut self, align: usize) {
        while self.buf.len() % align != 0 {
            self.buf.push(0);
        }
    }
    pub fn str(&mut self, s: &str) {
        self.pad(4);
        self.buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    pub fn path(&mut self, s: &str) {
        self.str(s);
    }
    pub fn u32(&mut self, v: u32) {
        self.pad(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bool(&mut self, v: bool) {
        self.u32(u32::from(v));
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    /// `elem_align` is the alignment of one element (8 for a dict entry).
    pub fn array(&mut self, elem_align: usize, fill: impl FnOnce(&mut Body)) {
        self.pad(4);
        let at = self.buf.len();
        self.buf.extend_from_slice(&0u32.to_le_bytes());
        self.pad(elem_align);
        let start = self.buf.len();
        fill(self);
        let n = (self.buf.len() - start) as u32;
        self.buf[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    pub fn dict_ss(&mut self, pairs: &[(String, String)]) {
        self.array(8, |w| {
            for (k, v) in pairs {
                w.pad(8);
                w.str(k);
                w.str(v);
            }
        });
    }
    pub fn variant_sig(&mut self, sig: &str) {
        self.buf.push(sig.len() as u8);
        self.buf.extend_from_slice(sig.as_bytes());
        self.buf.push(0);
    }
    /// Struct or dict-entry contents are written by `fill` after an 8-byte pad.
    pub fn structure(&mut self, fill: impl FnOnce(&mut Body)) {
        self.pad(8);
        fill(self);
    }
}

pub struct Reply {
    pub values: Vec<Val>,
}

struct Conn {
    fd: i32,
    serial: u32,
    named: bool,
}
impl Drop for Conn {
    fn drop(&mut self) {
        unsafe { close(self.fd) };
    }
}

static SESSION: Mutex<Option<Conn>> = Mutex::new(None);
static SYSTEM: Mutex<Option<Conn>> = Mutex::new(None);

fn unix_path(addr: &str) -> Option<String> {
    for part in addr.split(',') {
        if let Some(rest) = part.strip_prefix("unix:path=") {
            let path = rest.split(';').next().unwrap_or(rest);
            return Some(percent_decode(path));
        }
    }
    None
}

fn bus_path(system: bool) -> Result<String, String> {
    if system {
        if let Ok(addr) = std::env::var("DBUS_SYSTEM_BUS_ADDRESS") {
            if let Some(p) = unix_path(&addr) {
                return Ok(p);
            }
        }
        for p in ["/run/dbus/system_bus_socket", "/var/run/dbus/system_bus_socket"] {
            if std::path::Path::new(p).exists() {
                return Ok(p.into());
            }
        }
        return Err("no system bus".into());
    }
    if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if let Some(p) = unix_path(&addr) {
            return Ok(p);
        }
    }
    let p = format!("/run/user/{}/bus", unsafe { getuid() });
    if std::path::Path::new(&p).exists() {
        return Ok(p);
    }
    Err("no session bus".into())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|s| u8::from_str_radix(s, 16).ok());
            if let Some(v) = h {
                o.push(v);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

fn send_all(fd: i32, mut buf: &[u8]) -> Result<(), String> {
    while !buf.is_empty() {
        let n = unsafe { send(fd, buf.as_ptr(), buf.len(), MSG_NOSIGNAL) };
        if n < 0 {
            let e = errno();
            if e == 4 {
                continue;
            }
            return Err(format!("send: {}", Error::from_raw_os_error(e)));
        }
        if n == 0 {
            return Err("send eof".into());
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

fn set_timeout(fd: i32) {
    let tv = TimeVal { sec: 5, usec: 0 };
    unsafe {
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv as *const TimeVal as *const u8, std::mem::size_of::<TimeVal>() as u32);
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv as *const TimeVal as *const u8, std::mem::size_of::<TimeVal>() as u32);
    }
}

fn handshake(fd: i32) -> Result<(), String> {
    let uid = unsafe { getuid() };
    let hex: String = format!("{uid}").bytes().map(|b| format!("{b:02x}")).collect();
    send_all(fd, format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
    let mut acc = Vec::new();
    loop {
        let mut buf = [0u8; 512];
        let n = unsafe { recv(fd, buf.as_mut_ptr(), buf.len(), 0) };
        if n < 0 {
            return Err(format!("auth: {}", Error::from_raw_os_error(errno())));
        }
        if n == 0 {
            return Err("auth eof".into());
        }
        acc.extend_from_slice(&buf[..n as usize]);
        let text = String::from_utf8_lossy(&acc);
        if text.contains("REJECTED") || text.contains("ERROR") {
            return Err(text.trim().to_string());
        }
        if text.contains("OK ") {
            // Replies such as logind Inhibit carry a file descriptor.
            send_all(fd, b"NEGOTIATE_UNIX_FD\r\n")?;
            acc.clear();
            loop {
                let n = unsafe { recv(fd, buf.as_mut_ptr(), buf.len(), 0) };
                if n < 0 {
                    return Err(format!("auth fd: {}", Error::from_raw_os_error(errno())));
                }
                if n == 0 {
                    return Err("auth fd eof".into());
                }
                acc.extend_from_slice(&buf[..n as usize]);
                let more = String::from_utf8_lossy(&acc);
                if more.contains("AGREE_UNIX_FD") || more.contains("ERROR") {
                    break;
                }
            }
            send_all(fd, b"BEGIN\r\n")?;
            return Ok(());
        }
    }
}

fn connect(system: bool) -> Result<Conn, String> {
    let path = bus_path(system)?;
    let stream = UnixStream::connect(&path).map_err(|e| e.to_string())?;
    let fd = stream.into_raw_fd();
    set_timeout(fd);
    handshake(fd)?;
    Ok(Conn { fd, serial: 1, named: false })
}

struct Cur<'a> {
    buf: &'a [u8],
    pos: usize,
}
impl<'a> Cur<'a> {
    fn align(&mut self, a: usize) {
        while self.pos % a != 0 {
            self.pos += 1;
        }
    }
    fn u8(&mut self) -> Result<u8, String> {
        let b = *self.buf.get(self.pos).ok_or("trunc")?;
        self.pos += 1;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, String> {
        self.align(4);
        let b = self.buf.get(self.pos..self.pos + 4).ok_or("trunc")?;
        self.pos += 4;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        self.align(8);
        let b = self.buf.get(self.pos..self.pos + 8).ok_or("trunc")?;
        self.pos += 8;
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    }
    fn raw(&mut self, n: usize) -> Result<&'a [u8], String> {
        let b = self.buf.get(self.pos..self.pos + n).ok_or("trunc")?;
        self.pos += n;
        Ok(b)
    }
}

fn align_of(sig: &str) -> usize {
    match sig.as_bytes().first().copied().unwrap_or(0) {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        _ => 8,
    }
}

fn split_one(sig: &str) -> Result<(&str, &str), String> {
    let b = sig.as_bytes();
    if b.is_empty() {
        return Err("empty signature".into());
    }
    match b[0] {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b'h' | b's' | b'o' | b'g' | b'v' => Ok((&sig[..1], &sig[1..])),
        b'a' => {
            let (_, rest) = split_one(&sig[1..])?;
            let n = sig.len() - rest.len();
            Ok((&sig[..n], rest))
        }
        b'(' | b'{' => {
            let end = if b[0] == b'(' { b')' } else { b'}' };
            let mut depth = 0i32;
            for (i, c) in b.iter().enumerate() {
                if *c == b[0] {
                    depth += 1;
                } else if *c == end {
                    depth -= 1;
                    if depth == 0 {
                        return Ok((&sig[..=i], &sig[i + 1..]));
                    }
                }
            }
            Err("unclosed signature".into())
        }
        _ => Err(format!("bad signature {sig}")),
    }
}

fn read_sig(c: &mut Cur) -> Result<String, String> {
    let n = c.u8()? as usize;
    let bytes = c.raw(n)?;
    let _nul = c.u8()?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn read_string(c: &mut Cur) -> Result<String, String> {
    c.align(4);
    let n = c.u32()? as usize;
    let bytes = c.raw(n)?;
    let _nul = c.u8()?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn read_one(c: &mut Cur, sig: &str, fds: &mut [i32]) -> Result<Val, String> {
    match sig.as_bytes().first().copied().unwrap_or(0) {
        b'y' => Ok(Val::U32(c.u8()? as u32)),
        b'b' => Ok(Val::Bool(c.u32()? != 0)),
        b'i' | b'u' | b'h' => {
            let n = c.u32()?;
            if sig.as_bytes()[0] == b'h' {
                let fd = fds.get(n as usize).copied().unwrap_or(-1);
                if (n as usize) < fds.len() {
                    fds[n as usize] = -1;
                }
                Ok(Val::Fd(fd))
            } else if sig.as_bytes()[0] == b'i' {
                Ok(Val::I32(n as i32))
            } else {
                Ok(Val::U32(n))
            }
        }
        b'x' => Ok(Val::I64(c.u64()? as i64)),
        b't' => Ok(Val::U64(c.u64()?)),
        b's' | b'o' => {
            let s = read_string(c)?;
            if sig.as_bytes()[0] == b'o' { Ok(Val::Path(s)) } else { Ok(Val::Str(s)) }
        }
        b'g' => Ok(Val::Str(read_sig(c)?)),
        b'v' => {
            let s = read_sig(c)?;
            let (one, rest) = split_one(&s)?;
            if !rest.is_empty() {
                return Err(format!("variant signature {s}"));
            }
            Ok(Val::Variant(Box::new(read_one(c, one, fds)?)))
        }
        b'a' => {
            let elem = &sig[1..];
            let n = c.u32()? as usize;
            c.align(align_of(elem));
            let end = c.pos + n;
            if end > c.buf.len() {
                return Err("array overruns message".into());
            }
            if elem == "y" {
                let bytes = c.raw(n)?.to_vec();
                c.pos = end;
                return Ok(Val::Bytes(bytes));
            }
            let mut items = Vec::new();
            while c.pos < end {
                items.push(read_one(c, elem, fds)?);
            }
            c.pos = end;
            Ok(Val::Array(items))
        }
        b'(' | b'{' => {
            c.align(8);
            let inner = &sig[1..sig.len() - 1];
            let mut fields = Vec::new();
            let mut rest = inner;
            while !rest.is_empty() {
                let (one, r) = split_one(rest)?;
                fields.push(read_one(c, one, fds)?);
                rest = r;
            }
            Ok(Val::Struct(fields))
        }
        _ => Err(format!("unsupported signature {sig}")),
    }
}

fn read_body(buf: &[u8], pos: usize, sig: &str, fds: &mut [i32]) -> Result<Vec<Val>, String> {
    let mut c = Cur { buf, pos };
    let mut rest = sig;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (one, r) = split_one(rest)?;
        out.push(read_one(&mut c, one, fds)?);
        rest = r;
    }
    Ok(out)
}

fn cmsg_fds(control: &[u8], controllen: usize) -> Vec<i32> {
    let mut fds = Vec::new();
    let mut off = 0;
    let hdr = std::mem::size_of::<usize>() + 8;
    let align = std::mem::size_of::<usize>();
    while off + hdr <= controllen && off + hdr <= control.len() {
        let len = usize::from_le_bytes(control[off..off + align].try_into().unwrap());
        if len < hdr {
            break;
        }
        let level = i32::from_le_bytes(control[off + align..off + align + 4].try_into().unwrap());
        let typ = i32::from_le_bytes(control[off + align + 4..off + align + 8].try_into().unwrap());
        if level == SOL_SOCKET && typ == SCM_RIGHTS {
            let data_off = off + ((hdr + align - 1) & !(align - 1));
            let data_end = off + len;
            let mut p = data_off;
            while p + 4 <= data_end && p + 4 <= control.len() {
                fds.push(i32::from_le_bytes(control[p..p + 4].try_into().unwrap()));
                p += 4;
            }
        }
        let step = (len + align - 1) & !(align - 1);
        if step == 0 {
            break;
        }
        off += step;
    }
    fds
}

fn recv_exact(fd: i32, n: usize, fds: &mut Vec<i32>) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let mut cbuf = [0u8; 512];
        let mut iov = IoVec { base: unsafe { out.as_mut_ptr().add(got) }, len: n - got };
        let mut msg = MsgHdr {
            name: std::ptr::null_mut(),
            namelen: 0,
            iov: &mut iov,
            iovlen: 1,
            control: cbuf.as_mut_ptr(),
            controllen: cbuf.len(),
            flags: 0,
        };
        let r = unsafe { recvmsg(fd, &mut msg, MSG_CMSG_CLOEXEC) };
        if r < 0 {
            let e = errno();
            if e == 4 {
                continue;
            }
            return Err(format!("recv: {}", Error::from_raw_os_error(e)));
        }
        if r == 0 {
            return Err("dbus eof".into());
        }
        let clen = msg.controllen.min(cbuf.len());
        fds.extend(cmsg_fds(&cbuf, clen));
        got += r as usize;
    }
    Ok(out)
}

fn read_message(fd: i32) -> Result<(Vec<u8>, Vec<i32>), String> {
    let mut fds = Vec::new();
    let head = recv_exact(fd, 16, &mut fds)?;
    if head[0] != b'l' {
        return Err("dbus message is not little-endian".into());
    }
    let body_len = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
    let array_len = u32::from_le_bytes(head[12..16].try_into().unwrap()) as usize;
    let header_end = 16 + array_len;
    let body_start = (header_end + 7) & !7;
    let total = body_start + body_len;
    if total < 16 || total > 16 * 1024 * 1024 {
        return Err(format!("dbus message size {total}"));
    }
    let rest = if total > 16 { recv_exact(fd, total - 16, &mut fds)? } else { Vec::new() };
    let mut msg = head;
    msg.extend(rest);
    Ok((msg, fds))
}

fn as_u32(v: &Val) -> Option<u32> {
    match v {
        Val::U32(n) => Some(*n),
        Val::Variant(inner) => as_u32(inner),
        _ => None,
    }
}

fn header_fields(msg: &[u8], fds: &mut [i32]) -> Result<(u8, u32, String, String), String> {
    let array_len = u32::from_le_bytes(msg[12..16].try_into().unwrap()) as usize;
    let mut c = Cur { buf: msg, pos: 16 };
    let end = 16 + array_len;
    let mut err_name = String::new();
    let mut signature = String::new();
    let mut reply_serial = 0u32;
    while c.pos < end {
        c.align(8);
        if c.pos >= end {
            break;
        }
        let code = c.u8()?;
        let val = read_one(&mut c, "v", fds)?;
        match code {
            4 => err_name = val.as_str().unwrap_or("").to_string(),
            5 => reply_serial = as_u32(&val).unwrap_or(0),
            8 => signature = val.as_str().unwrap_or("").to_string(),
            _ => {}
        }
    }
    Ok((msg[1], reply_serial, err_name, signature))
}

fn encode_call(serial: u32, dest: &str, path: &str, iface: &str, member: &str, signature: &str, body: &[u8]) -> Vec<u8> {
    let mut fields = Body::new();
    let mut field = |code: u8, sig: &str, value: &str| {
        fields.pad(8);
        fields.buf.push(code);
        fields.variant_sig(sig);
        if sig == "g" {
            fields.variant_sig(value);
        } else {
            fields.str(value);
        }
    };
    field(1, "o", path);
    field(6, "s", dest);
    field(2, "s", iface);
    field(3, "s", member);
    if !signature.is_empty() {
        field(8, "g", signature);
    }
    let mut msg = Vec::new();
    msg.extend_from_slice(&[b'l', 1, 0, 1]);
    msg.extend_from_slice(&(body.len() as u32).to_le_bytes());
    msg.extend_from_slice(&serial.to_le_bytes());
    msg.extend_from_slice(&(fields.buf.len() as u32).to_le_bytes());
    msg.extend_from_slice(&fields.buf);
    while msg.len() % 8 != 0 {
        msg.push(0);
    }
    msg.extend_from_slice(body);
    msg
}

fn raw_call(c: &mut Conn, dest: &str, path: &str, iface: &str, member: &str, signature: &str, body: &[u8]) -> Result<Reply, String> {
    let serial = c.serial;
    c.serial = c.serial.wrapping_add(1).max(1);
    let msg = encode_call(serial, dest, path, iface, member, signature, body);
    if std::env::var_os("DBUS_DEBUG").is_some() {
        eprintln!("dbus send {member} serial {serial} sig {signature:?} len {}", msg.len());
    }
    send_all(c.fd, &msg)?;
    // NameAcquired and other signals can sit ahead of the method reply.
    let (buf, mut fds, typ, err_name, sig) = loop {
        let (buf, mut fds) = read_message(c.fd)?;
        let (typ, reply_serial, err_name, sig) = header_fields(&buf, &mut fds)?;
        if std::env::var_os("DBUS_DEBUG").is_some() {
            eprintln!("dbus msg typ {typ} reply_serial {reply_serial} want {serial} err {err_name} sig {sig} bytes {}", buf.len());
        }
        if typ == 4 || (reply_serial != 0 && reply_serial != serial) {
            for fd in fds {
                if fd >= 0 {
                    unsafe { close(fd) };
                }
            }
            continue;
        }
        break (buf, fds, typ, err_name, sig);
    };
    let body_len = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    let array_len = u32::from_le_bytes(buf[12..16].try_into().unwrap()) as usize;
    let body_start = ((16 + array_len + 7) & !7).min(buf.len());
    if typ == 3 {
        let detail = if body_len > 0 && sig.starts_with('s') {
            read_body(&buf, body_start, "s", &mut fds).ok().and_then(|v| v.first().and_then(|x| x.as_str().map(|s| s.to_string()))).unwrap_or_default()
        } else {
            String::new()
        };
        return Err(if detail.is_empty() { err_name } else { format!("{err_name}: {detail}") });
    }
    if typ != 2 {
        return Err(format!("dbus reply type {typ}"));
    }
    let values = if sig.is_empty() { Vec::new() } else { read_body(&buf, body_start, &sig, &mut fds)? };
    for fd in fds {
        if fd >= 0 {
            unsafe { close(fd) };
        }
    }
    Ok(Reply { values })
}

/// Call a method on the session bus. The connection is shared and authenticated once.
pub fn call(dest: &str, path: &str, iface: &str, member: &str, signature: &str, body: &[u8]) -> Result<Reply, String> {
    call_on(false, dest, path, iface, member, signature, body)
}

/// Call a method on the system bus (logind inhibitors live here, not on the session bus).
pub fn call_system(dest: &str, path: &str, iface: &str, member: &str, signature: &str, body: &[u8]) -> Result<Reply, String> {
    call_on(true, dest, path, iface, member, signature, body)
}

fn call_on(system: bool, dest: &str, path: &str, iface: &str, member: &str, signature: &str, body: &[u8]) -> Result<Reply, String> {
    let mut guard = if system { SYSTEM.lock().unwrap_or_else(|e| e.into_inner()) } else { SESSION.lock().unwrap_or_else(|e| e.into_inner()) };
    if guard.is_none() {
        *guard = Some(connect(system)?);
    }
    let conn = guard.as_mut().unwrap();
    if !conn.named {
        let hello = raw_call(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", "", &[])?;
        let name = hello.values.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !name.starts_with(':') {
            *guard = None;
            return Err(format!("Hello returned {name:?}"));
        }
        conn.named = true;
    }
    match raw_call(conn, dest, path, iface, member, signature, body) {
        Ok(r) => Ok(r),
        Err(e) => {
            if e.contains("eof") || e.contains("recv") || e.contains("send") {
                *guard = None;
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_on_session_bus() {
        let reply = call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetId", "", &[]).expect("session bus");
        let id = reply.values.first().and_then(|v| v.as_str()).unwrap_or("");
        assert_eq!(id.len(), 32, "machine uuid from the bus: {id}");
    }
}

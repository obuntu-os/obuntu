//! WebSocket client (RFC 6455), std only, plain `ws://` only.
//!
//! `connect()` returns a `(WsReader, WsWriter)` pair: the reader is owned by one
//! thread, the writer is cloneable and internally locked.

use super::base64;
use super::sha1::sha1;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const OP_CONT: u8 = 0;
pub const OP_TEXT: u8 = 1;
pub const OP_BIN: u8 = 2;
pub const OP_CLOSE: u8 = 8;
pub const OP_PING: u8 = 9;
pub const OP_PONG: u8 = 10;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Largest message we accept (guards against bogus 64-bit lengths).
pub const MAX_MESSAGE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<u16>, String),
}

/// Raw frame as read from the wire (unmasked payload).
#[derive(Debug, Clone)]
pub struct Frame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

static SEED: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

/// Small non-cryptographic PRNG; WebSocket masks only need to be unpredictable-ish.
pub fn rand_u64() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut x = SEED.fetch_add(0xA076_1D64_78BD_642F, Ordering::Relaxed) ^ t.rotate_left(17) ^ (&t as *const u64 as u64);
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

pub fn write_frame<W: Write>(w: &mut W, opcode: u8, payload: &[u8], mask: bool, fin: bool) -> std::io::Result<()> {
    let mut head: Vec<u8> = Vec::with_capacity(14);
    head.push(if fin { 0x80 } else { 0 } | (opcode & 0x0f));
    let mbit = if mask { 0x80 } else { 0 };
    let n = payload.len();
    if n < 126 {
        head.push(mbit | n as u8);
    } else if n <= 0xffff {
        head.push(mbit | 126);
        head.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        head.push(mbit | 127);
        head.extend_from_slice(&(n as u64).to_be_bytes());
    }
    if mask {
        let key = (rand_u64() as u32).to_be_bytes();
        head.extend_from_slice(&key);
        let mut body = payload.to_vec();
        for (i, b) in body.iter_mut().enumerate() {
            *b ^= key[i & 3];
        }
        w.write_all(&head)?;
        w.write_all(&body)?;
    } else {
        w.write_all(&head)?;
        w.write_all(payload)?;
    }
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> std::io::Result<Frame> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h)?;
    let fin = h[0] & 0x80 != 0;
    let opcode = h[0] & 0x0f;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7f) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b)?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        len = u64::from_be_bytes(b);
    }
    if len > MAX_MESSAGE {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "websocket frame too large"));
    }
    let mut key = [0u8; 4];
    if masked {
        r.read_exact(&mut key)?;
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload)?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i & 3];
        }
    }
    Ok(Frame { fin, opcode, payload })
}

#[derive(Clone)]
pub struct WsWriter {
    inner: Arc<Mutex<TcpStream>>,
}

impl WsWriter {
    pub fn new(s: TcpStream) -> WsWriter {
        WsWriter { inner: Arc::new(Mutex::new(s)) }
    }
    fn send(&self, op: u8, data: &[u8]) -> Result<(), String> {
        let mut g = self.inner.lock().map_err(|_| "ws writer poisoned".to_string())?;
        write_frame(&mut *g, op, data, true, true).map_err(|e| format!("ws write: {}", e))
    }
    pub fn send_text(&self, s: &str) -> Result<(), String> {
        self.send(OP_TEXT, s.as_bytes())
    }
    pub fn send_binary(&self, b: &[u8]) -> Result<(), String> {
        self.send(OP_BIN, b)
    }
    pub fn send_ping(&self, b: &[u8]) -> Result<(), String> {
        self.send(OP_PING, b)
    }
    pub fn send_pong(&self, b: &[u8]) -> Result<(), String> {
        self.send(OP_PONG, b)
    }
    /// Send a fragmented text message (test helper / large payloads).
    pub fn send_text_fragmented(&self, s: &str, chunk: usize) -> Result<(), String> {
        let mut g = self.inner.lock().map_err(|_| "ws writer poisoned".to_string())?;
        let b = s.as_bytes();
        let chunk = chunk.max(1);
        let mut i = 0;
        let mut first = true;
        loop {
            let end = (i + chunk).min(b.len());
            let fin = end == b.len();
            write_frame(&mut *g, if first { OP_TEXT } else { OP_CONT }, &b[i..end], true, fin).map_err(|e| format!("ws write: {}", e))?;
            first = false;
            i = end;
            if fin {
                return Ok(());
            }
        }
    }
    pub fn send_close(&self, code: u16, reason: &str) -> Result<(), String> {
        let mut p = code.to_be_bytes().to_vec();
        p.extend_from_slice(reason.as_bytes());
        self.send(OP_CLOSE, &p)
    }
    /// Abruptly shut the TCP connection (unblocks a reader thread).
    pub fn shutdown(&self) {
        if let Ok(g) = self.inner.lock() {
            let _ = g.shutdown(std::net::Shutdown::Both);
        }
    }
}

pub struct WsReader {
    stream: TcpStream,
    writer: WsWriter,
    frag: Option<(u8, Vec<u8>)>,
}

impl WsReader {
    pub fn new(stream: TcpStream, writer: WsWriter) -> WsReader {
        WsReader { stream, writer, frag: None }
    }
    /// Blocks for the next complete message. Pings are answered automatically; pongs are skipped.
    /// Returns Err on I/O error / EOF / protocol error.
    pub fn read_message(&mut self) -> Result<Message, String> {
        loop {
            let f = read_frame(&mut self.stream).map_err(|e| format!("ws read: {}", e))?;
            match f.opcode {
                OP_PING => {
                    let _ = self.writer.send_pong(&f.payload);
                }
                OP_PONG => {}
                OP_CLOSE => {
                    let code = if f.payload.len() >= 2 { Some(u16::from_be_bytes([f.payload[0], f.payload[1]])) } else { None };
                    let reason = if f.payload.len() > 2 { String::from_utf8_lossy(&f.payload[2..]).into_owned() } else { String::new() };
                    // echo the close, per RFC 6455 5.5.1
                    let _ = self.writer.send_close(code.unwrap_or(1000), "");
                    return Ok(Message::Close(code, reason));
                }
                OP_TEXT | OP_BIN => {
                    if self.frag.is_some() {
                        return Err("ws: new data frame while fragmented message pending".into());
                    }
                    if f.fin {
                        return finish(f.opcode, f.payload);
                    }
                    self.frag = Some((f.opcode, f.payload));
                }
                OP_CONT => {
                    let (op, mut buf) = self.frag.take().ok_or("ws: unexpected continuation frame")?;
                    buf.extend_from_slice(&f.payload);
                    if buf.len() as u64 > MAX_MESSAGE {
                        return Err("ws: message too large".into());
                    }
                    if f.fin {
                        return finish(op, buf);
                    }
                    self.frag = Some((op, buf));
                }
                o => return Err(format!("ws: unknown opcode {}", o)),
            }
        }
    }
}

fn finish(op: u8, data: Vec<u8>) -> Result<Message, String> {
    if op == OP_TEXT {
        String::from_utf8(data).map(Message::Text).map_err(|_| "ws: invalid utf-8 in text message".to_string())
    } else {
        Ok(Message::Binary(data))
    }
}

/// Parse `ws://host:port/path` -> (host, port, path).
pub fn parse_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url.strip_prefix("ws://").or_else(|| url.strip_prefix("http://")).ok_or_else(|| format!("unsupported url scheme: {}", url))?;
    let (hp, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(stripped) = hp.strip_prefix('[') {
        let end = stripped.find(']').ok_or("bad ipv6 host")?;
        let h = &stripped[..end];
        let p = stripped[end + 1..].strip_prefix(':').map(|p| p.parse::<u16>().map_err(|_| "bad port"));
        (h.to_string(), p.transpose()?.unwrap_or(80))
    } else {
        match hp.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| format!("bad port in {}", url))?),
            None => (hp.to_string(), 80),
        }
    };
    Ok((host, port, path.to_string()))
}

fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addrs = (host, port).to_socket_addrs().map_err(|e| format!("resolve {}: {}", host, e))?;
    let mut last = String::from("no addresses");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = format!("connect {}: {}", a, e),
        }
    }
    Err(last)
}

fn read_http_head(s: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(p + 4);
            return Ok((String::from_utf8_lossy(&buf).into_owned(), rest));
        }
        if buf.len() > 64 * 1024 {
            return Err("http header too large".into());
        }
        let n = s.read(&mut tmp).map_err(|e| format!("http read: {}", e))?;
        if n == 0 {
            return Err("connection closed during http header".into());
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

pub fn handshake_accept(key: &str) -> String {
    base64::encode(&sha1(format!("{}{}", key, GUID).as_bytes()))
}

/// Connect + upgrade. `timeout` applies to the TCP connect and the handshake.
pub fn connect(url: &str, timeout: Duration) -> Result<(WsReader, WsWriter), String> {
    let (host, port, path) = parse_url(url)?;
    let mut s = connect_tcp(&host, port, timeout)?;
    s.set_read_timeout(Some(timeout)).ok();
    s.set_write_timeout(Some(timeout)).ok();
    let mut kb = [0u8; 16];
    for c in kb.chunks_mut(8) {
        c.copy_from_slice(&rand_u64().to_le_bytes());
    }
    let key = base64::encode(&kb);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        path, host, port, key
    );
    s.write_all(req.as_bytes()).map_err(|e| format!("ws handshake write: {}", e))?;
    let (head, rest) = read_http_head(&mut s)?;
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    if !status.contains(" 101") {
        return Err(format!("ws handshake rejected: {}", status));
    }
    let mut accept = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("sec-websocket-accept") {
                accept = Some(v.trim().to_string());
            }
        }
    }
    if accept.as_deref() != Some(handshake_accept(&key).as_str()) {
        return Err("ws handshake: bad Sec-WebSocket-Accept".into());
    }
    if !rest.is_empty() {
        return Err("ws handshake: unexpected data after upgrade response".into());
    }
    s.set_read_timeout(None).ok();
    s.set_write_timeout(None).ok();
    let w = WsWriter::new(s.try_clone().map_err(|e| e.to_string())?);
    Ok((WsReader::new(s, w.clone()), w))
}

/// Minimal blocking HTTP/1.1 GET (Connection: close). Returns (status, body).
pub fn http_get(host: &str, port: u16, path: &str, timeout: Duration) -> Result<(u16, Vec<u8>), String> {
    let mut s = connect_tcp(host, port, timeout)?;
    s.set_read_timeout(Some(timeout)).ok();
    s.set_write_timeout(Some(timeout)).ok();
    let req = format!("GET {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n", path, host, port);
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    s.read_to_end(&mut all).map_err(|e| format!("http read: {}", e))?;
    let p = all.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad http response")?;
    let head = String::from_utf8_lossy(&all[..p]).into_owned();
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or("bad http status")?;
    let body = all[p + 4..].to_vec();
    // not chunked in practice for the debug endpoints; decode if it is
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        return Ok((status, dechunk(&body)));
    }
    Ok((status, body))
}

fn dechunk(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(e) = b[i..].windows(2).position(|w| w == b"\r\n") else { break };
        let n = usize::from_str_radix(String::from_utf8_lossy(&b[i..i + e]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        i += e + 2;
        if n == 0 || i + n > b.len() {
            break;
        }
        out.extend_from_slice(&b[i..i + n]);
        i += n + 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn rfc6455_accept() {
        assert_eq!(handshake_accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn url_parse() {
        assert_eq!(parse_url("ws://127.0.0.1:9222/devtools/browser/x").unwrap(), ("127.0.0.1".into(), 9222, "/devtools/browser/x".into()));
        assert_eq!(parse_url("ws://localhost").unwrap(), ("localhost".into(), 80, "/".into()));
        assert!(parse_url("ftp://x").is_err());
    }

    #[test]
    fn frame_roundtrip_all_lengths() {
        for n in [0usize, 1, 125, 126, 127, 65535, 65536, 70000] {
            for mask in [false, true] {
                let data: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
                let mut buf = Vec::new();
                write_frame(&mut buf, OP_BIN, &data, mask, true).unwrap();
                let f = read_frame(&mut &buf[..]).unwrap();
                assert!(f.fin);
                assert_eq!(f.opcode, OP_BIN);
                assert_eq!(f.payload, data);
            }
        }
    }

    /// Tiny server: handshake, then echoes text/binary, replies to ping with pong, sends a
    /// fragmented message on "frag", a ping on "ping", and closes on a close frame.
    fn echo_server() -> (u16, std::thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let (head, _) = read_http_head(&mut s).unwrap();
            let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap().trim().to_string();
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                handshake_accept(&key)
            );
            s.write_all(resp.as_bytes()).unwrap();
            let mut partial: Vec<u8> = Vec::new();
            loop {
                let f = match read_frame(&mut s) {
                    Ok(f) => f,
                    Err(_) => return,
                };
                match f.opcode {
                    OP_TEXT if !f.fin => partial = f.payload,
                    OP_CONT => {
                        partial.extend_from_slice(&f.payload);
                        if f.fin {
                            write_frame(&mut s, OP_TEXT, &partial, false, true).unwrap();
                            partial.clear();
                        }
                    }
                    OP_TEXT if f.payload == b"frag" => {
                        write_frame(&mut s, OP_TEXT, b"he", false, false).unwrap();
                        write_frame(&mut s, OP_PING, b"mid", false, true).unwrap();
                        write_frame(&mut s, OP_CONT, b"ll", false, false).unwrap();
                        write_frame(&mut s, OP_CONT, "o \u{e9}".as_bytes(), false, true).unwrap();
                    }
                    OP_TEXT | OP_BIN => write_frame(&mut s, f.opcode, &f.payload, false, true).unwrap(),
                    OP_PING => write_frame(&mut s, OP_PONG, &f.payload, false, true).unwrap(),
                    OP_CLOSE => {
                        write_frame(&mut s, OP_CLOSE, &f.payload, false, true).unwrap();
                        return;
                    }
                    _ => {}
                }
            }
        });
        (port, h)
    }

    #[test]
    fn client_against_echo_server() {
        let (port, h) = echo_server();
        let (mut r, w) = connect(&format!("ws://127.0.0.1:{}/x", port), Duration::from_secs(5)).unwrap();
        w.send_text("hello").unwrap();
        assert_eq!(r.read_message().unwrap(), Message::Text("hello".into()));
        w.send_binary(&[1, 2, 3, 0xff]).unwrap();
        assert_eq!(r.read_message().unwrap(), Message::Binary(vec![1, 2, 3, 0xff]));
        let big = "x".repeat(200_000);
        w.send_text(&big).unwrap();
        assert_eq!(r.read_message().unwrap(), Message::Text(big));
        w.send_text_fragmented("fragmented \u{1f600} client text", 5).unwrap();
        // server echoes the reassembled message
        assert_eq!(r.read_message().unwrap(), Message::Text("fragmented \u{1f600} client text".into()));
        w.send_text("frag").unwrap();
        assert_eq!(r.read_message().unwrap(), Message::Text("hello \u{e9}".into()));
        w.send_close(1000, "bye").unwrap();
        match r.read_message().unwrap() {
            Message::Close(Some(1000), _) => {}
            m => panic!("unexpected {:?}", m),
        }
        h.join().unwrap();
    }

    #[test]
    fn bad_accept_rejected() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = read_http_head(&mut s).unwrap();
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: nope\r\n\r\n").unwrap();
        });
        assert!(connect(&format!("ws://127.0.0.1:{}/", port), Duration::from_secs(5)).is_err());
        h.join().unwrap();
    }
}
